//! Durable restricted-availability storage for atomic private settlement legs.
//!
//! The store persists encrypted sidecars as canonical Norito records addressed
//! by their committed payload digest. An independent inventory binds every
//! nonterminal certified digest and priced leg across restart. The store exposes separate views
//! to the exact four-validator committee and to governed auditors. No plaintext
//! audit material is accepted or persisted by this module.

mod admission;
mod inventory;
mod priced;

pub use admission::{
    admit_private_settlement_provisional_upload_v1,
    recheck_private_settlement_provisional_upload_v1,
};

#[cfg(test)]
mod fault_tests;
#[cfg(test)]
use fault_tests::{PrivateDirectory, durable_commit};
#[cfg(test)]
use inventory::SidecarInventorySlotV1;
use inventory::{INVENTORY_DIRECTORY, INVENTORY_SIZE, InventoryIndex};
#[cfg(test)]
pub(crate) use priced::tests::{
    priced_shared_record_admitted_v1, priced_shared_record_len_v1, priced_staged_record_len_v1,
};
use priced::{PRICED_DIRECTORY_V1, PricedCustodyIndexV1, load_priced_custody_v1};

#[cfg(test)]
use super::state::private_settlement_approvals_digest_v1;
use super::{
    protocol::{
        private_settlement_phase_body_v1, private_settlement_reserved_prepared_bundle_digest_v1,
        validate_authority_cryptography_v1, validate_private_settlement_prepare_barrier_v1,
        verify_private_settlement_phase_certificate_v1, verify_private_settlement_receipt_v1,
    },
    state::{
        PrivateSettlementDurableAvailabilityV1, PrivateSettlementStateErrorV1,
        ValidatedPrivateSettlementLegV1,
    },
};
#[cfg(test)]
use crate::private_settlement::state::PrivateSettlementPoolGovernanceExtV1 as _;
#[cfg(test)]
use iroha_data_model::nexus::PrivateSettlementPoolGovernanceProjectionV1;

fn validate_provisional_authority_cryptography_v1(
    authority: &PrivateSettlementCommitteeAuthorityV1,
) -> Result<(), PrivateSettlementSidecarStoreErrorV1> {
    validate_authority_cryptography_v1(authority)
        .map_err(|_| PrivateSettlementSidecarStoreErrorV1::InvalidSidecar)
}

fn phase_certificates_are_quorum_equivalent_v1(
    left: &PrivateSettlementPhaseCertificateV1,
    right: &PrivateSettlementPhaseCertificateV1,
) -> bool {
    left.body == right.body && left.authority_catalog_index == right.authority_catalog_index
}
use iroha_crypto::Hash;
use iroha_data_model::{
    account::AccountId,
    nexus::{
        AtomicPrivateSettlementV1, PRIVATE_SETTLEMENT_COMMITTEE_QUORUM_V1,
        PRIVATE_SETTLEMENT_ML_DSA_65_SIGNATURE_BYTES_V1, PrivateSettlementAbortReasonV1,
        PrivateSettlementAbortReceiptV1, PrivateSettlementAuditApprovalV1,
        PrivateSettlementAuditCapsuleV1, PrivateSettlementAuditPolicyV1,
        PrivateSettlementCommitteeAuthorityV1, PrivateSettlementCommitteeSuiteV1,
        PrivateSettlementDeltaV1, PrivateSettlementLegPayloadV1, PrivateSettlementPhaseBodyV1,
        PrivateSettlementPhaseCertificateV1, PrivateSettlementPhaseV1,
        PrivateSettlementPrepareBarrierV1, PrivateSettlementProofStatementV1,
        PrivateSettlementProvisionalLegMaterialV1, PrivateSettlementReceiptV1,
        PrivateSettlementRouteV1, PrivateSettlementSidecarAvailabilityV1,
        validate_private_settlement_audit_approval_v1,
        validate_private_settlement_audit_approvals_v1,
    },
    privacy::{PrivacyCommitmentV1, PrivacyNullifierV1, PrivacyPoolIdV1},
};
use iroha_fs::{FileIdentity, FileSnapshot, PublishMode};
#[cfg(not(test))]
use iroha_fs::{PrivateDirectory, durable_commit};
use iroha_model_base::peer::PeerId;
use norito::codec::{Decode, Encode};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    fs::File,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};
use thiserror::Error;

const SIDECAR_RECORD_MAGIC_V1: [u8; 4] = *b"APS1";
const SIDECAR_RECORD_VERSION_V1: u8 = 1;
const SIDECAR_RECORD_EXTENSION_V1: &str = ".aps1";
const PROVISIONAL_RECORD_MAGIC_V1: [u8; 4] = *b"APV1";
const PROVISIONAL_RECORD_VERSION_V1: u8 = 1;
const PROVISIONAL_RECORD_EXTENSION_V1: &str = ".apv1";
const SIDECAR_WRITER_LOCK_FILE_V1: &str = ".writer.lock";
const SIDECAR_STAGING_DIRECTORY_V1: &str = ".staging";
const FINALIZED_RECEIPT_DIGEST_DOMAIN_V1: &[u8] =
    b"iroha:nexus:private-settlement:finalized-receipt:v1\0";
const ABORT_RECEIPT_DIGEST_DOMAIN_V1: &[u8] = b"iroha:nexus:private-settlement:abort-receipt:v1\0";
const LOCAL_EXPIRY_DIGEST_DOMAIN_V1: &[u8] =
    b"iroha:nexus:private-settlement:authoritative-height-expiry:v1\0";

/// Maximum canonical bytes accepted for one encrypted settlement sidecar.
pub const PRIVATE_SETTLEMENT_SIDECAR_MAX_RECORD_BYTES_V1: u64 = 12 * 1024 * 1024;
/// Hard maximum retained sidecar count for one store.
pub const PRIVATE_SETTLEMENT_SIDECAR_HARD_MAX_RECORDS_V1: usize = 4_096;
/// Hard maximum canonical byte footprint for one store.
pub const PRIVATE_SETTLEMENT_SIDECAR_HARD_MAX_TOTAL_BYTES_V1: u64 =
    PRIVATE_SETTLEMENT_SIDECAR_MAX_RECORD_BYTES_V1
        * PRIVATE_SETTLEMENT_SIDECAR_HARD_MAX_RECORDS_V1 as u64;
/// Default retained sidecar count.
pub const PRIVATE_SETTLEMENT_SIDECAR_DEFAULT_MAX_RECORDS_V1: usize = 256;
/// Default canonical byte footprint for one store.
pub const PRIVATE_SETTLEMENT_SIDECAR_DEFAULT_MAX_TOTAL_BYTES_V1: u64 =
    PRIVATE_SETTLEMENT_SIDECAR_MAX_RECORD_BYTES_V1
        * PRIVATE_SETTLEMENT_SIDECAR_DEFAULT_MAX_RECORDS_V1 as u64;
/// Canonical bytes reserved at admission for the later growth of one live record.
///
/// Before taking a reservation or verifying the proof, admission bounds
/// promotion, all approvals under this policy, verified-leg staging, phase
/// certificates and terminal evidence. The record keeps its original roster
/// and delta through every transition.
pub const PRIVATE_SETTLEMENT_SIDECAR_GROWTH_RESERVE_BYTES_V1: u64 = 1024 * 1024;
/// Maximum canonical bytes of one newly admitted record.
///
/// The reserve keeps every later lifecycle record inside
/// [`PRIVATE_SETTLEMENT_SIDECAR_MAX_RECORD_BYTES_V1`].
pub const PRIVATE_SETTLEMENT_SIDECAR_MAX_ADMITTED_RECORD_BYTES_V1: u64 =
    PRIVATE_SETTLEMENT_SIDECAR_MAX_RECORD_BYTES_V1
        - PRIVATE_SETTLEMENT_SIDECAR_GROWTH_RESERVE_BYTES_V1;
/// Default number of records one sponsor may hold before a Prepare
/// certificate or committed finalization ends their charge.
pub const PRIVATE_SETTLEMENT_SIDECAR_DEFAULT_MAX_UNBOUND_RECORDS_PER_SPONSOR_V1: usize = 32;
/// Default canonical bytes one sponsor may hold before a Prepare
/// certificate or committed finalization ends their charge.
pub const PRIVATE_SETTLEMENT_SIDECAR_DEFAULT_MAX_UNBOUND_BYTES_PER_SPONSOR_V1: u64 =
    PRIVATE_SETTLEMENT_SIDECAR_MAX_RECORD_BYTES_V1
        * PRIVATE_SETTLEMENT_SIDECAR_DEFAULT_MAX_UNBOUND_RECORDS_PER_SPONSOR_V1 as u64;
// A sponsor's quota of largest admissible records fits its byte quota, so the
// record quota binds first.
const _: () = assert!(
    PRIVATE_SETTLEMENT_SIDECAR_MAX_ADMITTED_RECORD_BYTES_V1
        * PRIVATE_SETTLEMENT_SIDECAR_DEFAULT_MAX_UNBOUND_RECORDS_PER_SPONSOR_V1 as u64
        <= PRIVATE_SETTLEMENT_SIDECAR_DEFAULT_MAX_UNBOUND_BYTES_PER_SPONSOR_V1
);
// A full default store of largest admissible records, each with its reserve,
// fits the default byte total.
const _: () = assert!(
    (PRIVATE_SETTLEMENT_SIDECAR_MAX_ADMITTED_RECORD_BYTES_V1
        + PRIVATE_SETTLEMENT_SIDECAR_GROWTH_RESERVE_BYTES_V1)
        * PRIVATE_SETTLEMENT_SIDECAR_DEFAULT_MAX_RECORDS_V1 as u64
        <= PRIVATE_SETTLEMENT_SIDECAR_DEFAULT_MAX_TOTAL_BYTES_V1
);
/// Maximum records examined by one finality-reconciliation page.
pub const PRIVATE_SETTLEMENT_RECONCILIATION_MAX_PAGE_RECORDS_V1: usize = 256;

/// Exact staged-lock counts bound by the non-shipping private-settlement
/// sidecar commitment used in adversarial real-process tests.
#[cfg(any(test, feature = "test-network-private-settlement-evidence"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Decode, Encode, norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_core::private_settlement::sidecar_store::PrivateSettlementStagedLockCountsV1"
)]
pub struct PrivateSettlementStagedLockCountsV1 {
    /// Reserved nullifiers.
    pub nullifiers: u64,
    /// Reserved output commitments.
    pub output_commitments: u64,
    /// Sum of both reservation-map counts.
    pub total: u64,
}

/// Evidence-only commitment to every staged private-settlement reservation.
///
/// The digest and counts expose no reservation keys. They are compiled only
/// for the authenticated test-network diagnostic and are not a production
/// privacy API.
#[cfg(any(test, feature = "test-network-private-settlement-evidence"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrivateSettlementStagedLockEvidenceV1 {
    /// Domain-separated commitment to canonical reservation maps and counts.
    pub commitment: Hash,
    /// Exact staged-lock count vector committed by `commitment`.
    pub counts: PrivateSettlementStagedLockCountsV1,
}

#[cfg(any(test, feature = "test-network-private-settlement-evidence"))]
const PRIVATE_SETTLEMENT_STAGED_LOCK_EVIDENCE_DOMAIN_V1: &[u8] =
    b"iroha:test-network:private-settlement:staged-lock-evidence:v1\0";

#[cfg(any(test, feature = "test-network-private-settlement-evidence"))]
fn private_settlement_staged_lock_commitment_v1(
    sections: &[(&[u8], &[u8])],
    counts: PrivateSettlementStagedLockCountsV1,
) -> Result<Hash, PrivateSettlementSidecarStoreErrorV1> {
    let counts_bytes = norito::encode_canonical(&counts)
        .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Backend)?;
    let mut preimage = Vec::with_capacity(
        PRIVATE_SETTLEMENT_STAGED_LOCK_EVIDENCE_DOMAIN_V1.len()
            + counts_bytes.len()
            + sections
                .iter()
                .map(|(label, bytes)| label.len().saturating_add(bytes.len()).saturating_add(16))
                .sum::<usize>(),
    );
    preimage.extend_from_slice(PRIVATE_SETTLEMENT_STAGED_LOCK_EVIDENCE_DOMAIN_V1);
    for (label, bytes) in sections {
        let label_len = u64::try_from(label.len()).expect("static evidence label length fits u64");
        let bytes_len = u64::try_from(bytes.len()).expect("canonical map length fits u64");
        preimage.extend_from_slice(&label_len.to_le_bytes());
        preimage.extend_from_slice(label);
        preimage.extend_from_slice(&bytes_len.to_le_bytes());
        preimage.extend_from_slice(bytes);
    }
    let counts_len = u64::try_from(counts_bytes.len()).expect("canonical count vector fits u64");
    preimage.extend_from_slice(&counts_len.to_le_bytes());
    preimage.extend_from_slice(&counts_bytes);
    Ok(Hash::new(&preimage))
}

#[cfg(test)]
mod staged_lock_evidence_tests {
    use super::*;

    const LABELS: [&[u8]; 2] = [b"nullifiers", b"output_commitments"];

    fn counts() -> PrivateSettlementStagedLockCountsV1 {
        PrivateSettlementStagedLockCountsV1 {
            nullifiers: 2,
            output_commitments: 3,
            total: 5,
        }
    }

    fn commitment(sections: &[Vec<u8>], counts: PrivateSettlementStagedLockCountsV1) -> Hash {
        let borrowed: Vec<_> = LABELS
            .iter()
            .zip(sections)
            .map(|(label, bytes)| (*label, bytes.as_slice()))
            .collect();
        private_settlement_staged_lock_commitment_v1(&borrowed, counts)
            .expect("fixture evidence encodes")
    }

    #[test]
    fn commitment_changes_for_every_reservation_map() {
        let sections: Vec<_> = (0_u8..2).map(|index| vec![index, index + 1]).collect();
        let baseline = commitment(&sections, counts());
        for index in 0..sections.len() {
            let mut changed = sections.clone();
            changed[index].push(0x5a);
            assert_ne!(
                commitment(&changed, counts()),
                baseline,
                "reservation map {} was not bound",
                String::from_utf8_lossy(LABELS[index])
            );
        }
    }

    #[test]
    fn commitment_changes_for_every_staged_lock_count() {
        let sections: Vec<_> = (0_u8..2).map(|index| vec![index, index + 1]).collect();
        let baseline_counts = counts();
        let baseline = commitment(&sections, baseline_counts);
        for index in 0..3 {
            let mut changed = baseline_counts;
            match index {
                0 => changed.nullifiers += 1,
                1 => changed.output_commitments += 1,
                2 => changed.total += 1,
                _ => unreachable!("bounded count mutation index"),
            }
            assert_ne!(
                commitment(&sections, changed),
                baseline,
                "staged-lock count field {index} was not bound"
            );
        }
    }
}

/// Capacity policy for one durable restricted-sidecar store.
///
/// The totals bound every retained record. The sponsor quotas bound only
/// material whose sponsor charge has not ended: provisional records and
/// certified records with neither a persisted Prepare certificate nor a
/// committed finalization, including aborted or expired ones until their
/// signed retention passes. Both are checked when a new upload is admitted
/// and never afterwards, so a certificate-dependent transition is never
/// refused against a configured limit; it remains subject to the hard
/// per-record bound [`PRIVATE_SETTLEMENT_SIDECAR_MAX_RECORD_BYTES_V1`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrivateSettlementSidecarStoreConfigV1 {
    max_records: usize,
    max_total_bytes: u64,
    max_unbound_records_per_sponsor: usize,
    max_unbound_bytes_per_sponsor: u64,
}

impl PrivateSettlementSidecarStoreConfigV1 {
    /// Construct a bounded store configuration.
    ///
    /// The sponsor quotas start equal to the totals; narrow them with
    /// [`Self::with_sponsor_quota`].
    ///
    /// # Errors
    ///
    /// Rejects zero limits or limits above the hard protocol caps.
    pub fn new(
        max_records: usize,
        max_total_bytes: u64,
    ) -> Result<Self, PrivateSettlementSidecarStoreErrorV1> {
        if max_records == 0
            || max_records > PRIVATE_SETTLEMENT_SIDECAR_HARD_MAX_RECORDS_V1
            || max_total_bytes == 0
            || max_total_bytes > PRIVATE_SETTLEMENT_SIDECAR_HARD_MAX_TOTAL_BYTES_V1
        {
            return Err(PrivateSettlementSidecarStoreErrorV1::ConfigurationInvalid);
        }
        Ok(Self {
            max_records,
            max_total_bytes,
            max_unbound_records_per_sponsor: max_records,
            max_unbound_bytes_per_sponsor: max_total_bytes,
        })
    }

    /// Bound the material one sponsor may hold before a Prepare certificate
    /// or committed finalization ends its charge.
    ///
    /// A quota above the matching total never binds before the total does.
    ///
    /// # Errors
    ///
    /// Rejects a zero quota.
    pub fn with_sponsor_quota(
        self,
        max_unbound_records_per_sponsor: usize,
        max_unbound_bytes_per_sponsor: u64,
    ) -> Result<Self, PrivateSettlementSidecarStoreErrorV1> {
        if max_unbound_records_per_sponsor == 0 || max_unbound_bytes_per_sponsor == 0 {
            return Err(PrivateSettlementSidecarStoreErrorV1::ConfigurationInvalid);
        }
        Ok(Self {
            max_unbound_records_per_sponsor,
            max_unbound_bytes_per_sponsor,
            ..self
        })
    }

    /// Maximum retained record count.
    #[must_use]
    pub const fn max_records(self) -> usize {
        self.max_records
    }

    /// Maximum retained canonical bytes.
    #[must_use]
    pub const fn max_total_bytes(self) -> u64 {
        self.max_total_bytes
    }

    /// Maximum records one sponsor may hold before a Prepare certificate or
    /// committed finalization ends their charge.
    #[must_use]
    pub const fn max_unbound_records_per_sponsor(self) -> usize {
        self.max_unbound_records_per_sponsor
    }

    /// Maximum canonical bytes one sponsor may hold before a Prepare
    /// certificate or committed finalization ends their charge.
    #[must_use]
    pub const fn max_unbound_bytes_per_sponsor(self) -> u64 {
        self.max_unbound_bytes_per_sponsor
    }
}

impl Default for PrivateSettlementSidecarStoreConfigV1 {
    fn default() -> Self {
        Self {
            max_records: PRIVATE_SETTLEMENT_SIDECAR_DEFAULT_MAX_RECORDS_V1,
            max_total_bytes: PRIVATE_SETTLEMENT_SIDECAR_DEFAULT_MAX_TOTAL_BYTES_V1,
            max_unbound_records_per_sponsor:
                PRIVATE_SETTLEMENT_SIDECAR_DEFAULT_MAX_UNBOUND_RECORDS_PER_SPONSOR_V1,
            max_unbound_bytes_per_sponsor:
                PRIVATE_SETTLEMENT_SIDECAR_DEFAULT_MAX_UNBOUND_BYTES_PER_SPONSOR_V1,
        }
    }
}

/// Durable lifecycle of one encrypted restricted sidecar.
#[derive(norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_core::private_settlement::sidecar_store::PrivateSettlementSidecarLifecycleV1"
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Decode, Encode)]
pub enum PrivateSettlementSidecarLifecycleV1 {
    /// Authenticated bytes are durable while auditor approvals are collected.
    Collecting,
    /// A canonical threshold of governed auditor approvals is durable.
    Audited,
    /// The exact verified delta and replay reservations are durable.
    Prepared,
    /// The local Commit QC is durable and the global carrier may be submitted.
    CommitCertified,
    /// Global atomic application and receipt publication completed.
    Finalized,
    /// An authoritative abort released the staged lock.
    Aborted,
    /// Height expiry released the staged lock.
    Expired,
}

impl PrivateSettlementSidecarLifecycleV1 {
    fn is_terminal(self) -> bool {
        matches!(self, Self::Finalized | Self::Aborted | Self::Expired)
    }

    fn permits(self, next: Self) -> bool {
        self == next
            || matches!(
                (self, next),
                (
                    Self::Collecting | Self::Audited | Self::Prepared | Self::CommitCertified,
                    Self::Aborted | Self::Expired
                )
            )
    }
}

/// Complete encrypted upload admitted at the restricted DA boundary.
#[derive(Clone, PartialEq, Eq)]
pub struct PrivateSettlementRestrictedSidecarV1 {
    /// Exact public bundle manifest.
    pub manifest: AtomicPrivateSettlementV1,
    /// Governed local auditor policy active at the authority context.
    pub policy: PrivateSettlementAuditPolicyV1,
    /// Exact four-validator local committee and aligned proofs of possession.
    pub authority: PrivateSettlementCommitteeAuthorityV1,
    /// Proof, opaque fixed delta, encrypted audit capsule, and DA ticket.
    pub payload: PrivateSettlementLegPayloadV1,
    /// Authoritative global height at which this node accepted the upload.
    pub stored_at_height: u64,
}

impl fmt::Debug for PrivateSettlementRestrictedSidecarV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PrivateSettlementRestrictedSidecarV1")
            .field("bundle_id", &self.manifest.bundle_id)
            .field("leg_ordinal", &self.payload.statement.leg_ordinal)
            .field("route", &self.payload.statement.route)
            .field("stored_at_height", &self.stored_at_height)
            .finish_non_exhaustive()
    }
}

impl PrivateSettlementRestrictedSidecarV1 {
    /// Validate the original test sidecar at its fixture retention height.
    #[cfg(any(test, feature = "iroha-core-tests"))]
    pub(crate) fn from_test_parts(
        parts: crate::privacy_engines::atomic_private_settlement::test_fixtures::ApsSidecarPartsV1,
    ) -> Self {
        let sidecar = PrivateSettlementRestrictedSidecarV1 {
            manifest: parts.manifest,
            policy: parts.policy,
            authority: parts.authority,
            payload: parts.payload,
            stored_at_height: 11,
        };
        sidecar.validate().expect("complete fixture");
        sidecar
    }

    /// Validate every public, policy, committee, proof-sidecar, and height binding.
    ///
    /// # Errors
    ///
    /// Returns a redacted invalid-sidecar error for any mismatch.
    pub fn validate(&self) -> Result<(), PrivateSettlementSidecarStoreErrorV1> {
        self.payload
            .validate_against(&self.manifest, &self.policy)
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::InvalidSidecar)?;
        self.authority
            .validate()
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::InvalidSidecar)?;
        if self.authority.route != self.payload.statement.route
            || self
                .authority
                .digest()
                .ok()
                .is_none_or(|digest| digest != self.payload.availability.body.authority_digest)
            || self.payload.audit_capsule.aad.authority_digest
                != self.payload.availability.body.authority_digest
            || self.payload.audit_capsule.aad.authority_context_height
                != self.payload.availability.body.authority_context_height
            || self.stored_at_height < self.manifest.authority_context_height
            || self.stored_at_height > self.manifest.expiry_height
            || iroha_data_model::nexus::validate_private_settlement_authority_cryptography_v1(
                &self.authority,
            )
            .is_err()
            || !self.policy.signing_keys_are_disjoint_from(&self.authority)
        {
            return Err(PrivateSettlementSidecarStoreErrorV1::InvalidSidecar);
        }
        verify_private_settlement_availability_certificate_v1(
            &self.payload.availability,
            &self.authority,
        )?;
        Ok(())
    }

    /// Content address committed by the manifest and DA ticket.
    #[must_use]
    pub fn payload_digest(&self) -> Hash {
        self.payload.availability.body.payload_digest
    }
}

pub(super) fn verify_private_settlement_availability_certificate_v1(
    certificate: &PrivateSettlementSidecarAvailabilityV1,
    authority: &PrivateSettlementCommitteeAuthorityV1,
) -> Result<(), PrivateSettlementSidecarStoreErrorV1> {
    certificate
        .validate_shape()
        .map_err(|_| PrivateSettlementSidecarStoreErrorV1::InvalidSidecar)?;
    authority
        .validate()
        .map_err(|_| PrivateSettlementSidecarStoreErrorV1::InvalidSidecar)?;
    if authority.route != certificate.body.route
        || authority
            .digest()
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::InvalidSidecar)?
            != certificate.body.authority_digest
    {
        return Err(PrivateSettlementSidecarStoreErrorV1::InvalidSidecar);
    }
    let preimage = certificate
        .signature_preimage()
        .map_err(|_| PrivateSettlementSidecarStoreErrorV1::InvalidSidecar)?;
    authority
        .verify_quorum_signature(
            &certificate.quorum_signature,
            certificate.signers_bitmap,
            &preimage,
        )
        .map_err(|_| PrivateSettlementSidecarStoreErrorV1::InvalidSidecar)
}

/// Least-privilege sidecar view returned to a committee validator.
#[derive(Clone, PartialEq, Eq)]
pub struct PrivateSettlementCommitteeSidecarViewV1 {
    /// Exact bundle manifest.
    pub manifest: AtomicPrivateSettlementV1,
    /// Policy used to validate the approval roster and threshold.
    pub policy: PrivateSettlementAuditPolicyV1,
    /// Exact local committee authority.
    pub authority: PrivateSettlementCommitteeAuthorityV1,
    /// Restricted public proof statement.
    pub statement: PrivateSettlementProofStatementV1,
    /// Native zero-knowledge proof bytes.
    pub proof: Vec<u8>,
    /// Opaque fixed-shape private-state delta.
    pub delta: PrivateSettlementDeltaV1,
    /// Canonical governed auditor approvals verified before Prepare.
    pub audit_approvals: Vec<PrivateSettlementAuditApprovalV1>,
    /// Digest of the encrypted capsule, never capsule bytes or plaintext.
    pub audit_capsule_digest: Hash,
    /// Durable availability ticket.
    pub availability: PrivateSettlementSidecarAvailabilityV1,
    /// Current durable lifecycle.
    pub lifecycle: PrivateSettlementSidecarLifecycleV1,
}

impl fmt::Debug for PrivateSettlementCommitteeSidecarViewV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PrivateSettlementCommitteeSidecarViewV1")
            .field("bundle_id", &self.manifest.bundle_id)
            .field("leg_ordinal", &self.statement.leg_ordinal)
            .field("route", &self.statement.route)
            .field("lifecycle", &self.lifecycle)
            .finish_non_exhaustive()
    }
}

/// Complete immutable material consumed only inside the committee verifier.
///
/// Unlike the public committee view, this carries the encrypted capsule so
/// the payload digest and durable availability evidence can be revalidated as
/// one object. The committee service never returns this value to its caller.
pub(super) struct PrivateSettlementCommitteeValidationMaterialV1 {
    /// Exact public bundle manifest.
    pub(super) manifest: AtomicPrivateSettlementV1,
    /// Governed auditor roster and threshold.
    pub(super) policy: PrivateSettlementAuditPolicyV1,
    /// Exact four-validator participant authority.
    pub(super) authority: PrivateSettlementCommitteeAuthorityV1,
    /// Complete immutable encrypted payload used only during validation.
    pub(super) payload: PrivateSettlementLegPayloadV1,
    /// Canonical threshold approval set.
    pub(super) audit_approvals: Vec<PrivateSettlementAuditApprovalV1>,
    /// Fsync-backed evidence for the exact immutable payload.
    pub(super) availability: PrivateSettlementDurableAvailabilityV1,
}

/// Least-privilege encrypted capsule view returned to a governed auditor.
#[derive(Clone, PartialEq, Eq)]
pub struct PrivateSettlementAuditorSidecarViewV1 {
    /// Exact bundle manifest used when recomputing private bindings.
    pub manifest: AtomicPrivateSettlementV1,
    /// Exact governed local policy.
    pub policy: PrivateSettlementAuditPolicyV1,
    /// Exact consensus authority used to enforce purpose-separated keys.
    pub authority: PrivateSettlementCommitteeAuthorityV1,
    /// Restricted public proof statement.
    pub statement: PrivateSettlementProofStatementV1,
    /// Opaque fixed-shape private-state delta.
    pub delta: PrivateSettlementDeltaV1,
    /// Padded hybrid-encrypted auditor capsule.
    pub audit_capsule: PrivateSettlementAuditCapsuleV1,
    /// Durable availability ticket.
    pub availability: PrivateSettlementSidecarAvailabilityV1,
    /// Current durable lifecycle.
    pub lifecycle: PrivateSettlementSidecarLifecycleV1,
}

/// Auditor view paired with the governed identity authenticated by its signing key.
#[derive(Clone, PartialEq, Eq)]
pub struct PrivateSettlementAuthenticatedAuditorViewV1 {
    /// Governed account identity bound to the authenticated signing key.
    pub auditor_id: AccountId,
    /// Exact current policy that authorized access to this retained capsule.
    pub access_policy: PrivateSettlementAuditPolicyV1,
    /// Least-privilege encrypted capsule view.
    pub view: PrivateSettlementAuditorSidecarViewV1,
}

impl fmt::Debug for PrivateSettlementAuthenticatedAuditorViewV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PrivateSettlementAuthenticatedAuditorViewV1")
            .field("view", &self.view)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for PrivateSettlementAuditorSidecarViewV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PrivateSettlementAuditorSidecarViewV1")
            .field("bundle_id", &self.manifest.bundle_id)
            .field("leg_ordinal", &self.statement.leg_ordinal)
            .field("route", &self.statement.route)
            .field("lifecycle", &self.lifecycle)
            .finish_non_exhaustive()
    }
}

/// Who reads one retained leg (`PrivateSettlementFileSidecarStoreV1::retained_material_v1`).
#[derive(Clone, Copy, Debug)]
pub(super) enum PrivateSettlementRetainedReaderV1<'a> {
    /// A validator of the leg committee, refused from the index unless it is one.
    Committee(&'a PeerId),
    /// A governed auditor, whom core authorizes against committed pool governance after the
    /// read (`fetch_private_settlement_retained_auditor_view_v1`).
    Auditor,
}

/// The material one signed availability share covers, as this validator durably holds it.
///
/// It is the same whether the record was promoted or stayed provisional: the signed body,
/// the bytes behind its payload digest, and the committee authority and audit policy they
/// were uploaded under, with the final manifest and certificate the reader presented. It
/// carries no approvals and no lifecycle, because a share never covered them.
#[derive(Clone, PartialEq, Eq)]
pub struct PrivateSettlementRetainedLegMaterialV1 {
    /// The final manifest the reader presented; its projection equals the record's.
    pub manifest: AtomicPrivateSettlementV1,
    /// Governed audit policy the leg was uploaded under.
    pub audit_policy: PrivateSettlementAuditPolicyV1,
    /// Exact four-validator committee authority.
    pub committee_authority: PrivateSettlementCommitteeAuthorityV1,
    /// Restricted public proof statement.
    pub statement: PrivateSettlementProofStatementV1,
    /// Native zero-knowledge proof bytes.
    pub proof: Vec<u8>,
    /// Opaque fixed-shape private-state delta.
    pub delta: PrivateSettlementDeltaV1,
    /// Padded hybrid-encrypted auditor capsule.
    pub audit_capsule: PrivateSettlementAuditCapsuleV1,
    /// The certificate the manifest names, carrying this validator's signer bit.
    pub availability: PrivateSettlementSidecarAvailabilityV1,
}

impl fmt::Debug for PrivateSettlementRetainedLegMaterialV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PrivateSettlementRetainedLegMaterialV1")
            .field("bundle_id", &self.manifest.bundle_id)
            .field("leg_ordinal", &self.statement.leg_ordinal)
            .field("route", &self.statement.route)
            .finish_non_exhaustive()
    }
}

/// Retained-leg view returned to a committee validator: the proof view of the share-covered
/// material, with the capsule digest and never the capsule bytes.
#[derive(Clone, PartialEq, Eq)]
pub struct PrivateSettlementRetainedCommitteeViewV1 {
    /// Committed height the retention and access checks used.
    pub authoritative_height: u64,
    /// The final manifest the reader presented.
    pub manifest: AtomicPrivateSettlementV1,
    /// Governed audit policy the leg was uploaded under.
    pub audit_policy: PrivateSettlementAuditPolicyV1,
    /// Exact four-validator committee authority.
    pub committee_authority: PrivateSettlementCommitteeAuthorityV1,
    /// Restricted public proof statement.
    pub statement: PrivateSettlementProofStatementV1,
    /// Native zero-knowledge proof bytes.
    pub proof: Vec<u8>,
    /// Opaque fixed-shape private-state delta.
    pub delta: PrivateSettlementDeltaV1,
    /// Digest of the encrypted capsule, never capsule bytes or plaintext.
    pub audit_capsule_digest: Hash,
    /// The certificate the manifest names.
    pub availability: PrivateSettlementSidecarAvailabilityV1,
}

impl fmt::Debug for PrivateSettlementRetainedCommitteeViewV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PrivateSettlementRetainedCommitteeViewV1")
            .field("bundle_id", &self.manifest.bundle_id)
            .field("leg_ordinal", &self.statement.leg_ordinal)
            .field("route", &self.statement.route)
            .finish_non_exhaustive()
    }
}

/// Retained-leg material paired with the governed auditor its signing key authenticated.
#[derive(Clone, PartialEq, Eq)]
pub struct PrivateSettlementAuthenticatedRetainedAuditorViewV1 {
    /// Committed height the retention and access checks used.
    pub authoritative_height: u64,
    /// Governed account identity bound to the authenticated signing key.
    pub auditor_id: AccountId,
    /// Exact current policy that authorized access to this retained capsule.
    pub access_policy: PrivateSettlementAuditPolicyV1,
    /// The share-covered material, capsule included.
    pub material: PrivateSettlementRetainedLegMaterialV1,
}

impl fmt::Debug for PrivateSettlementAuthenticatedRetainedAuditorViewV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PrivateSettlementAuthenticatedRetainedAuditorViewV1")
            .field("material", &self.material)
            .finish_non_exhaustive()
    }
}

/// Outcome of an idempotent encrypted-sidecar upload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrivateSettlementSidecarStoreOutcomeV1 {
    /// New content was durably stored.
    Stored,
    /// The exact canonical content was already durable.
    AlreadyStored,
}

/// Durable result of collecting one governed auditor approval.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrivateSettlementAuditCollectionOutcomeV1 {
    /// Number of distinct canonical approvals now durable.
    pub collected: u8,
    /// Governed threshold copied from the immutable policy.
    pub required: u8,
    /// Whether this call inserted new durable approval material.
    pub newly_recorded: bool,
    /// Whether the exact leg has durably crossed into `Audited`.
    pub audited: bool,
}

/// Allowlisted lifecycle projection for one encrypted sidecar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrivateSettlementPublicSidecarStatusV1 {
    /// Public bundle identifier.
    pub bundle_id: Hash,
    /// Content address of the exact encrypted leg upload.
    pub payload_digest: Hash,
    /// Canonical leg ordinal.
    pub leg_ordinal: u8,
    /// Public dataspace/lane/incarnation route.
    pub route: PrivateSettlementRouteV1,
    /// Height at which the encrypted sidecar first became durable.
    pub stored_at_height: u64,
    /// Latest durable lifecycle height.
    pub lifecycle_height: u64,
    /// Final global height at which the in-flight leg remains valid.
    pub expiry_height: u64,
    /// Current durable lifecycle.
    pub lifecycle: PrivateSettlementSidecarLifecycleV1,
}

/// Sponsor-only recovery projection for exact durable phase certificates.
///
/// The certificates contain only protocol-public quorum material. The view
/// deliberately excludes proof bytes, capsules, approvals, and every audit
/// plaintext field.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrivateSettlementSponsorPhaseCertificatesV1 {
    /// Public bundle identifier.
    pub bundle_id: Hash,
    /// Content address of the exact encrypted leg.
    pub payload_digest: Hash,
    /// Canonical participant ordinal.
    pub leg_ordinal: u8,
    /// Current monotonic local lifecycle.
    pub lifecycle: PrivateSettlementSidecarLifecycleV1,
    /// Exact locally durable Prepare QC, when present.
    pub prepare_certificate: Option<PrivateSettlementPhaseCertificateV1>,
    /// Exact locally durable Commit QC, when present.
    pub commit_certificate: Option<PrivateSettlementPhaseCertificateV1>,
}

/// Allowlisted aggregate lifecycle projection for one public bundle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrivateSettlementPublicBundleStatusV1 {
    /// Exact public bundle manifest shared by every local leg.
    pub manifest: AtomicPrivateSettlementV1,
    /// Weakest durable all-participant phase, or a terminal state.
    pub lifecycle: PrivateSettlementSidecarLifecycleV1,
    /// Latest local height contributing to this projection.
    pub lifecycle_height: u64,
    /// Number of canonical participant legs currently durable locally.
    pub durable_legs: u8,
}

/// Allowlisted record selected for one bounded reconciliation pass: a
/// nonterminal certified record, or an unpromoted provisional record whose
/// sponsor charge is still open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrivateSettlementReconciliationCandidateV1 {
    /// Content address of the encrypted local leg.
    pub payload_digest: Hash,
    /// Opaque bundle identifier used for immutable WSV terminal lookups.
    pub bundle_id: Hash,
    /// Manifest expiry height used for marker-free authoritative expiry.
    pub expiry_height: u64,
    /// Current durable local lifecycle; `None` for a provisional record.
    pub lifecycle: Option<PrivateSettlementSidecarLifecycleV1>,
}

/// One deterministic bounded page of nonterminal local records.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrivateSettlementReconciliationPageV1 {
    /// No durable certified, provisional or priced records anywhere in the store
    /// at the page read. An empty candidate list alone cannot establish this.
    pub store_empty: bool,
    /// Allowlisted candidates encountered in this page.
    pub candidates: Vec<PrivateSettlementReconciliationCandidateV1>,
    /// Exclusive content-address cursor for the next page, if any records remain.
    pub next_cursor: Option<Hash>,
}

/// Redacted result of reconciling one local record against immutable global state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrivateSettlementReconciliationOutcomeV1 {
    /// No terminal marker exists and the manifest has not expired.
    Pending,
    /// An exact global atomic receipt is durable locally.
    Finalized,
    /// An exact non-expiry abort marker is durable locally.
    Aborted,
    /// An exact expiry marker or authoritative height expiry is durable locally.
    Expired,
    /// The committed observation predates the record's local lifecycle
    /// height: a writer advanced the record from a newer committed view after
    /// the observation was taken. The observation cannot decide expiry at the
    /// record's height, so nothing was written; reconcile again from a newer
    /// committed view. Only
    /// [`PrivateSettlementFileSidecarStoreV1::reconcile_committed_state_v1`]
    /// returns it.
    StaleObservation,
}

/// Redacted restricted-sidecar persistence or access failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum PrivateSettlementSidecarStoreErrorV1 {
    /// Configured capacity is zero or exceeds a hard bound.
    #[error("private-settlement sidecar store configuration is invalid")]
    ConfigurationInvalid,
    /// Upload content or one of its cross-object bindings is invalid.
    #[error("private-settlement restricted sidecar is invalid")]
    InvalidSidecar,
    /// The native proof verifier stopped on a local resource limit, such as
    /// a failed allocation, before judging the upload. Nothing was written or
    /// remembered; an identical retry may verify.
    #[error("private-settlement proof verification lacked local resources")]
    VerificationResourceExhausted,
    /// The native proof verifier stopped on a local invariant fault before
    /// judging the upload. Nothing was written or remembered.
    #[error("private-settlement proof verification failed locally")]
    VerificationFault,
    /// A record exceeds configured count or byte capacity.
    #[error("private-settlement sidecar store capacity is exhausted")]
    CapacityExceeded,
    /// The sponsor already holds its quota of material not bound to a Prepare.
    #[error("private-settlement sponsor upload quota is exhausted")]
    SponsorQuotaExceeded,
    /// Committed state does not entitle this upload to local custody.
    #[error("private-settlement upload is not admissible against committed state")]
    NotAdmissible,
    /// Same content address or bundle leg was presented with different material.
    #[error("private-settlement restricted sidecar conflicts with durable content")]
    Conflict,
    /// An upload of the same digest or bundle leg is already being admitted;
    /// retry once it is durable or refused.
    #[error("private-settlement upload for this leg is already being admitted")]
    AdmissionPending,
    /// Missing and unauthorized fetches intentionally share this response.
    #[error("private-settlement restricted sidecar is unavailable")]
    Unavailable,
    /// Requested lifecycle transition is not monotonic or height-valid.
    #[error("private-settlement sidecar lifecycle transition is invalid")]
    InvalidTransition,
    /// A second process or handle already owns this store directory.
    #[error("private-settlement sidecar store is already open")]
    StoreAlreadyOpen,
    /// Durable bytes, names, ownership, or filesystem identity are invalid.
    #[error("private-settlement sidecar store is corrupt")]
    Corrupt,
    /// A local persistence operation failed.
    #[error("private-settlement sidecar persistence failed")]
    Backend,
}

#[derive(Clone, PartialEq, Eq, Decode, Encode, norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_core::private_settlement::sidecar_store::DurablePrivateSettlementSidecarV1"
)]
struct DurablePrivateSettlementSidecarV1 {
    magic: [u8; 4],
    version: u8,
    sidecar: PrivateSettlementRestrictedSidecarWireV1,
    lifecycle: PrivateSettlementSidecarLifecycleV1,
    lifecycle_height: u64,
    audit_approvals: Vec<PrivateSettlementAuditApprovalV1>,
    audit_approval_validation_height: Option<u64>,
    verified_leg: Option<ValidatedPrivateSettlementLegV1>,
    prepare_certificate: Option<PrivateSettlementPhaseCertificateV1>,
    commit_certificate: Option<PrivateSettlementPhaseCertificateV1>,
    terminal_evidence_digest: Option<Hash>,
    lifecycle_evidence_digest: Option<Hash>,
    /// Digest of the committed receipt that finalized this leg's exact
    /// payload under this or another valid availability certificate. Like the
    /// provisional marker it continues, it is accounting-only and monotonic:
    /// it ends the sponsor charge, the record keeps its lifecycle, bytes and
    /// signed retention, and no later transition removes it.
    sponsor_charge_release: Option<Hash>,
}

#[derive(Clone, PartialEq, Eq, Decode, Encode, norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_core::private_settlement::sidecar_store::PrivateSettlementRestrictedSidecarWireV1"
)]
struct PrivateSettlementRestrictedSidecarWireV1 {
    manifest: AtomicPrivateSettlementV1,
    policy: PrivateSettlementAuditPolicyV1,
    authority: PrivateSettlementCommitteeAuthorityV1,
    payload: PrivateSettlementLegPayloadV1,
    stored_at_height: u64,
}

impl PrivateSettlementRestrictedSidecarWireV1 {
    /// Bind a request to this validated record, its exact leg and the
    /// committee member serving it. Both Prepare and QC handoff require it.
    fn phase_member_index_v1(
        &self,
        digest: Hash,
        validator: &PeerId,
        manifest: &AtomicPrivateSettlementV1,
    ) -> Result<u8, PrivateSettlementSidecarStoreErrorV1> {
        let ordinal = usize::from(self.payload.statement.leg_ordinal);
        let validator_index = self
            .authority
            .validators
            .iter()
            .position(|candidate| candidate == validator)
            .ok_or(PrivateSettlementSidecarStoreErrorV1::Unavailable)?;
        if &self.manifest != manifest
            || manifest
                .legs
                .get(ordinal)
                .is_none_or(|leg| leg.payload_digest != digest)
        {
            return Err(PrivateSettlementSidecarStoreErrorV1::Unavailable);
        }
        u8::try_from(validator_index).map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)
    }
}

#[derive(Clone, PartialEq, Eq, Decode, Encode, norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_core::private_settlement::sidecar_store::DurablePrivateSettlementProvisionalSidecarV1"
)]
struct DurablePrivateSettlementProvisionalSidecarV1 {
    magic: [u8; 4],
    version: u8,
    material: PrivateSettlementProvisionalLegMaterialV1,
    stored_at_height: u64,
    /// Digest of the committed receipt that finalized this exact material,
    /// written when this validator kept only the provisional record. It is
    /// an accounting-only marker: it ends the sponsor charge, and the record
    /// keeps its bytes and signed retention.
    sponsor_charge_release: Option<Hash>,
}

impl DurablePrivateSettlementProvisionalSidecarV1 {
    fn new(material: PrivateSettlementProvisionalLegMaterialV1, stored_at_height: u64) -> Self {
        Self {
            magic: PROVISIONAL_RECORD_MAGIC_V1,
            version: PROVISIONAL_RECORD_VERSION_V1,
            material,
            stored_at_height,
            sponsor_charge_release: None,
        }
    }

    fn validate(&self) -> Result<(), PrivateSettlementSidecarStoreErrorV1> {
        if self.magic != PROVISIONAL_RECORD_MAGIC_V1
            || self.version != PROVISIONAL_RECORD_VERSION_V1
            || self.stored_at_height < self.material.manifest.authority_context_height
            || self.stored_at_height > self.material.manifest.expiry_height
            || self.sponsor_charge_release == Some(Hash::prehashed([0; Hash::LENGTH]))
        {
            return Err(PrivateSettlementSidecarStoreErrorV1::Corrupt);
        }
        self.material
            .validate()
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
        validate_provisional_authority_cryptography_v1(&self.material.committee_authority)
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)
    }

    fn payload_digest(&self) -> Hash {
        self.material.availability_body.payload_digest
    }

    fn leg_key(&self) -> (Hash, u8) {
        (
            self.material.manifest.bundle_id,
            self.material.statement.leg_ordinal,
        )
    }
}

impl From<PrivateSettlementRestrictedSidecarV1> for PrivateSettlementRestrictedSidecarWireV1 {
    fn from(value: PrivateSettlementRestrictedSidecarV1) -> Self {
        Self {
            manifest: value.manifest,
            policy: value.policy,
            authority: value.authority,
            payload: value.payload,
            stored_at_height: value.stored_at_height,
        }
    }
}

impl From<PrivateSettlementRestrictedSidecarWireV1> for PrivateSettlementRestrictedSidecarV1 {
    fn from(value: PrivateSettlementRestrictedSidecarWireV1) -> Self {
        Self {
            manifest: value.manifest,
            policy: value.policy,
            authority: value.authority,
            payload: value.payload,
            stored_at_height: value.stored_at_height,
        }
    }
}

impl DurablePrivateSettlementSidecarV1 {
    fn new(sidecar: PrivateSettlementRestrictedSidecarV1) -> Self {
        let lifecycle_height = sidecar.stored_at_height;
        Self {
            magic: SIDECAR_RECORD_MAGIC_V1,
            version: SIDECAR_RECORD_VERSION_V1,
            sidecar: sidecar.into(),
            lifecycle: PrivateSettlementSidecarLifecycleV1::Collecting,
            lifecycle_height,
            audit_approvals: Vec::new(),
            audit_approval_validation_height: None,
            verified_leg: None,
            prepare_certificate: None,
            commit_certificate: None,
            terminal_evidence_digest: None,
            lifecycle_evidence_digest: None,
            sponsor_charge_release: None,
        }
    }

    fn validate(&self) -> Result<(), PrivateSettlementSidecarStoreErrorV1> {
        if self.magic != SIDECAR_RECORD_MAGIC_V1
            || self.version != SIDECAR_RECORD_VERSION_V1
            || self.lifecycle_height < self.sidecar.stored_at_height
            || self.sponsor_charge_release == Some(Hash::prehashed([0; Hash::LENGTH]))
            // A bundle has one committed receipt: a record finalized by it
            // and released by a receipt names the same one.
            || (self.lifecycle == PrivateSettlementSidecarLifecycleV1::Finalized
                && self
                    .sponsor_charge_release
                    .is_some_and(|released| Some(released) != self.terminal_evidence_digest))
        {
            return Err(PrivateSettlementSidecarStoreErrorV1::Corrupt);
        }
        let sidecar = PrivateSettlementRestrictedSidecarV1 {
            manifest: self.sidecar.manifest.clone(),
            policy: self.sidecar.policy.clone(),
            authority: self.sidecar.authority.clone(),
            payload: self.sidecar.payload.clone(),
            stored_at_height: self.sidecar.stored_at_height,
        };
        sidecar
            .validate()
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
        if self.lifecycle == PrivateSettlementSidecarLifecycleV1::Expired
            && self.lifecycle_height <= self.sidecar.manifest.expiry_height
        {
            return Err(PrivateSettlementSidecarStoreErrorV1::Corrupt);
        }

        let approval_count = self.audit_approvals.len();
        let required_approvals = usize::from(self.sidecar.policy.body.min_approvals);
        let threshold_met = approval_count >= required_approvals;
        let approval_validation_height =
            match (approval_count, self.audit_approval_validation_height) {
                (0, None) => self.sidecar.stored_at_height,
                (1.., Some(height)) => height,
                _ => return Err(PrivateSettlementSidecarStoreErrorV1::Corrupt),
            };
        if approval_validation_height < self.sidecar.stored_at_height
            || approval_validation_height > self.sidecar.manifest.expiry_height
            || approval_validation_height > self.lifecycle_height
        {
            return Err(PrivateSettlementSidecarStoreErrorV1::Corrupt);
        }
        let mut previous_auditor = None;
        for approval in &self.audit_approvals {
            validate_private_settlement_audit_approval_v1(
                approval,
                &self.sidecar.policy,
                &self.sidecar.payload,
                approval_validation_height,
            )
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
            if previous_auditor
                .as_ref()
                .is_some_and(|auditor| auditor >= &approval.body.auditor_id)
            {
                return Err(PrivateSettlementSidecarStoreErrorV1::Corrupt);
            }
            previous_auditor = Some(approval.body.auditor_id.clone());
        }
        if threshold_met {
            validate_private_settlement_audit_approvals_v1(
                &self.audit_approvals,
                &self.sidecar.policy,
                &self.sidecar.payload,
                approval_validation_height,
            )
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
        }

        if let Some(verified) = self.verified_leg.as_ref() {
            let availability = durable_availability_evidence_for_wire_v1(&self.sidecar)?;
            verified
                .validate_against_payload(
                    &self.sidecar.manifest,
                    &self.sidecar.payload,
                    availability.evidence_digest(),
                )
                .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
            verified
                .validate_against_approvals(&self.audit_approvals)
                .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
            if self.lifecycle_evidence_digest.is_none_or(|digest| {
                digest == Hash::prehashed([0; Hash::LENGTH])
                    || digest != verified.verification_digest()
            }) {
                return Err(PrivateSettlementSidecarStoreErrorV1::Corrupt);
            }
        } else if self.lifecycle_evidence_digest.is_some() {
            return Err(PrivateSettlementSidecarStoreErrorV1::Corrupt);
        }

        let validate_certificate = |certificate: &PrivateSettlementPhaseCertificateV1,
                                    phase: PrivateSettlementPhaseV1|
         -> Result<(), PrivateSettlementSidecarStoreErrorV1> {
            let expected = private_settlement_phase_body_v1(
                &self.sidecar.manifest,
                &self.sidecar.payload.delta,
                &self.sidecar.authority,
                phase,
                match phase {
                    PrivateSettlementPhaseV1::Prepare => {
                        private_settlement_reserved_prepared_bundle_digest_v1()
                    }
                    PrivateSettlementPhaseV1::Commit => certificate.body.prepared_bundle_digest,
                },
            )
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
            if certificate.body != expected {
                return Err(PrivateSettlementSidecarStoreErrorV1::Corrupt);
            }
            verify_private_settlement_phase_certificate_v1(
                certificate,
                self.sidecar.payload.statement.leg_ordinal,
                &self.sidecar.authority,
            )
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)
        };
        if let Some(prepare) = self.prepare_certificate.as_ref() {
            validate_certificate(prepare, PrivateSettlementPhaseV1::Prepare)?;
        }
        if let Some(commit) = self.commit_certificate.as_ref() {
            validate_certificate(commit, PrivateSettlementPhaseV1::Commit)?;
        }

        let prefix_is_consistent = self.verified_leg.as_ref().is_none_or(|_| threshold_met)
            && self
                .prepare_certificate
                .as_ref()
                .is_none_or(|_| self.verified_leg.is_some())
            && self
                .commit_certificate
                .as_ref()
                .is_none_or(|_| self.prepare_certificate.is_some());
        let exact_state_is_consistent = match self.lifecycle {
            PrivateSettlementSidecarLifecycleV1::Collecting => {
                !threshold_met
                    && self.verified_leg.is_none()
                    && self.prepare_certificate.is_none()
                    && self.commit_certificate.is_none()
                    && self.terminal_evidence_digest.is_none()
            }
            PrivateSettlementSidecarLifecycleV1::Audited => {
                threshold_met
                    && self.verified_leg.is_none()
                    && self.prepare_certificate.is_none()
                    && self.commit_certificate.is_none()
                    && self.terminal_evidence_digest.is_none()
            }
            PrivateSettlementSidecarLifecycleV1::Prepared => {
                threshold_met
                    && self.verified_leg.is_some()
                    && self.commit_certificate.is_none()
                    && self.terminal_evidence_digest.is_none()
            }
            PrivateSettlementSidecarLifecycleV1::CommitCertified => {
                threshold_met
                    && self.verified_leg.is_some()
                    && self.prepare_certificate.is_some()
                    && self.commit_certificate.is_some()
                    && self.terminal_evidence_digest.is_none()
            }
            PrivateSettlementSidecarLifecycleV1::Finalized => {
                prefix_is_consistent
                    && self
                        .terminal_evidence_digest
                        .is_some_and(|digest| digest != Hash::prehashed([0; Hash::LENGTH]))
            }
            PrivateSettlementSidecarLifecycleV1::Aborted
            | PrivateSettlementSidecarLifecycleV1::Expired => {
                prefix_is_consistent
                    && self
                        .terminal_evidence_digest
                        .is_some_and(|digest| digest != Hash::prehashed([0; Hash::LENGTH]))
            }
        };
        if !prefix_is_consistent || !exact_state_is_consistent {
            return Err(PrivateSettlementSidecarStoreErrorV1::Corrupt);
        }
        Ok(())
    }

    fn payload_digest(&self) -> Hash {
        self.sidecar.payload.availability.body.payload_digest
    }
}

/// What this validator's local custody still owes, at one authoritative height.
///
/// Admission and custody have separate lifetimes. Committed policy decides
/// whether new work may start; this count says whether work already
/// accepted here is outstanding. A closure of new admissions changes neither
/// count: they fall only as reconciliation resolves records and pruning
/// removes them after their signed retention.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PrivateSettlementSidecarObligationsV1 {
    /// Certified records not yet terminal (`Collecting` through
    /// `CommitCertified`). Reconciliation must still resolve each of them,
    /// and pruning never removes them.
    pub unresolved: usize,
    /// Terminal certified records and provisional records whose signed
    /// retention has not passed: custody this validator promised to serve.
    pub retained: usize,
    /// The highest signed retention height among the counted records.
    pub retained_until: Option<u64>,
}

impl PrivateSettlementSidecarObligationsV1 {
    /// Whether nothing is owed: no record needs reconciliation and no
    /// signed retention is still running.
    #[must_use]
    pub const fn is_drained(&self) -> bool {
        self.unresolved == 0 && self.retained == 0
    }

    /// Raise [`Self::retained_until`] to cover one counted record.
    fn note_retention(&mut self, retention_until_height: u64) {
        self.retained_until = Some(self.retained_until.map_or(retention_until_height, |until| {
            until.max(retention_until_height)
        }));
    }
}

#[derive(Clone, Debug)]
struct IndexedPrivateSettlementSidecarV1 {
    canonical_bytes: u64,
    bundle_id: Hash,
    leg_ordinal: u8,
    sponsor: AccountId,
    expiry_height: u64,
    retention_until_height: u64,
    stored_at_height: u64,
    lifecycle: PrivateSettlementSidecarLifecycleV1,
    lifecycle_height: u64,
    prepare_certified: bool,
    /// The leg committee's four validators, the only readers of the proof
    /// view; indexed so an outside key is refused without reading the record.
    committee: Vec<PeerId>,
    reservations: Option<PrivateSettlementReservationKeysV1>,
    /// Digest of the record's final manifest, against which reconciliation
    /// matches a committed receipt or abort without reading the record.
    manifest_digest: Hash,
    /// [`projected_manifest_digest_v1`] of that manifest. A committed
    /// receipt with the same projection finalized this leg's exact payload,
    /// possibly under another valid availability certificate.
    projected_manifest_digest: Hash,
    /// The record holds a durable finality release of its sponsor charge.
    charge_released: bool,
}

impl IndexedPrivateSettlementSidecarV1 {
    /// Material whose sponsor charge has not ended.
    ///
    /// The charge ends only on certified evidence: a verified Prepare
    /// certificate persisted here, or the committed global receipt that
    /// finalized the bundle, recorded as this record's lifecycle or as its
    /// release marker. A local Prepare vote is not such evidence.
    fn unbound(&self) -> bool {
        !self.prepare_certified
            && self.lifecycle != PrivateSettlementSidecarLifecycleV1::Finalized
            && !self.charge_released
    }

    /// A record that can still grow by a lifecycle transition.
    fn live(&self) -> bool {
        !self.lifecycle.is_terminal()
    }

    /// Whether `prune` at `authoritative_height` reclaims this record.
    ///
    /// Every certified record here was promoted from provisional material
    /// this validator signed, so it keeps the retention height of that
    /// signature: only a terminal record past it is reclaimed.
    fn reclaimable_at(&self, authoritative_height: u64) -> bool {
        self.lifecycle.is_terminal() && authoritative_height > self.retention_until_height
    }
}

#[derive(Clone, Debug)]
struct IndexedPrivateSettlementProvisionalSidecarV1 {
    canonical_bytes: u64,
    bundle_id: Hash,
    leg_ordinal: u8,
    sponsor: AccountId,
    expiry_height: u64,
    retention_until_height: u64,
    /// Digest of the committed receipt for this exact material that ended
    /// the sponsor charge, rebuilt from the record's durable marker.
    charge_release: Option<Hash>,
    /// [`projected_manifest_digest_v1`] of the provisional manifest. A
    /// committed receipt whose projection differs finalized other material
    /// for this bundle, which reconciliation knows without reading the record.
    manifest_digest: Hash,
    /// Digest of a verified committed receipt that finalized other material
    /// for this bundle. One committed receipt resolves a bundle for good, so
    /// reconciliation sets the record aside: the page skips it and a repeated
    /// observation of that receipt reads nothing. The record keeps its
    /// sponsor charge, bytes and signed retention. Held in memory only; after
    /// a restart the first observation of the receipt sets it again from the
    /// index, without reading the record.
    set_aside_by: Option<Hash>,
    /// The leg committee's four validators, the only proof-view readers of
    /// this retained leg; indexed so an outside key is refused without
    /// reading the record.
    committee: Vec<PeerId>,
}

impl IndexedPrivateSettlementProvisionalSidecarV1 {
    /// Whether reconciliation already recorded what a committed receipt
    /// established about this record, so the page need not offer it again.
    fn reconciled(&self) -> bool {
        self.charge_release.is_some() || self.set_aside_by.is_some()
    }

    /// The outcome already recorded for the receipt `receipt_digest`, if any.
    ///
    /// A bundle has at most one committed receipt, so a different receipt
    /// after one was recorded is a conflict.
    fn recorded_receipt_outcome(
        &self,
        receipt_digest: Hash,
    ) -> Option<
        Result<PrivateSettlementReconciliationOutcomeV1, PrivateSettlementSidecarStoreErrorV1>,
    > {
        let (recorded, outcome) = match (self.charge_release, self.set_aside_by) {
            (Some(released), _) => (
                released,
                PrivateSettlementReconciliationOutcomeV1::Finalized,
            ),
            (None, Some(examined)) => (examined, PrivateSettlementReconciliationOutcomeV1::Pending),
            (None, None) => return None,
        };
        Some(if recorded == receipt_digest {
            Ok(outcome)
        } else {
            Err(PrivateSettlementSidecarStoreErrorV1::Conflict)
        })
    }
}

/// One new upload holding quota and capacity while its proof verifies.
#[derive(Clone, Debug)]
struct PendingProvisionalAdmissionV1 {
    leg_key: (Hash, u8),
    sponsor: AccountId,
    canonical_bytes: u64,
    /// Identifies the admission that holds this entry, so a guard releases
    /// only its own reservation.
    ticket: u64,
}

/// Admission of one provisional upload, from the store precheck to the write.
///
/// A new upload holds its sponsor quota, record count, bytes and growth
/// reserve here while its proof verifies, so concurrent uploads cannot all
/// pass the last free slot. While it is held, another request for the same
/// digest or bundle leg is refused with
/// [`PrivateSettlementSidecarStoreErrorV1::AdmissionPending`]. The provisional
/// write takes the reservation over; dropping this value releases a
/// reservation the write did not take, exactly once.
#[must_use = "dropping the admission releases its reservation before the write"]
pub struct PrivateSettlementProvisionalAdmissionV1<'store> {
    store: &'store PrivateSettlementFileSidecarStoreV1,
    reservation: Option<(Hash, u64)>,
}

impl PrivateSettlementProvisionalAdmissionV1<'_> {
    /// Whether this exact upload was already durable here at the precheck.
    ///
    /// Such an upload holds no reservation. A durable record is evidence of
    /// bytes only, never of a verified proof, so admission still runs the
    /// native verifier on it. A retry cannot recreate a pruned record.
    #[must_use]
    pub fn already_durable(&self) -> bool {
        self.reservation.is_none()
    }
}

/// A provisional upload that passed admission, native proof verification included.
///
/// Only [`admit_private_settlement_provisional_upload_v1`] mints this value,
/// after the native verifier accepted the upload's proof at
/// [`Self::verified_at_height`]. An upload already durable here is verified
/// again: the record proves its bytes, not its proof. The value owns the exact
/// material and the admission's reservation and borrows the store that made
/// it, so publication can write only this material, into that store, under
/// that reservation. Dropping it releases the reservation without a write.
#[must_use = "dropping the verified upload releases its reservation without a write"]
pub struct PrivateSettlementVerifiedProvisionalUploadV1<'store> {
    admission: PrivateSettlementProvisionalAdmissionV1<'store>,
    material: PrivateSettlementProvisionalLegMaterialV1,
    verified_at_height: u64,
}

impl<'store> PrivateSettlementVerifiedProvisionalUploadV1<'store> {
    /// Exact material whose proof verified.
    #[must_use]
    pub fn material(&self) -> &PrivateSettlementProvisionalLegMaterialV1 {
        &self.material
    }

    /// Committed height of the view the proof verified against; the write
    /// stores it as the record's height.
    #[must_use]
    pub fn verified_at_height(&self) -> u64 {
        self.verified_at_height
    }

    /// Store that admitted this upload and will hold it.
    #[must_use]
    pub fn store(&self) -> &'store PrivateSettlementFileSidecarStoreV1 {
        self.admission.store
    }

    /// Durably write the verified material under this admission's reservation.
    ///
    /// # Errors
    ///
    /// As the store's `store_provisional_v1`: a redacted validation,
    /// conflict, pending, unavailable, capacity, corruption, or persistence error.
    pub(super) fn publish(
        self,
    ) -> Result<PrivateSettlementSidecarStoreOutcomeV1, PrivateSettlementSidecarStoreErrorV1> {
        let Self {
            admission,
            material,
            verified_at_height,
        } = self;
        admission
            .store
            .store_provisional_v1(&admission, material, verified_at_height)
    }

    /// Treat a precheck's admission as verified, for store tests whose fixture
    /// proofs are synthetic and cannot pass the native verifier.
    #[cfg(any(test, feature = "iroha-core-tests"))]
    pub(crate) fn assume_verified_for_store_tests(
        admission: PrivateSettlementProvisionalAdmissionV1<'store>,
        material: PrivateSettlementProvisionalLegMaterialV1,
        verified_at_height: u64,
    ) -> Self {
        Self {
            admission,
            material,
            verified_at_height,
        }
    }
}

impl fmt::Debug for PrivateSettlementVerifiedProvisionalUploadV1<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PrivateSettlementVerifiedProvisionalUploadV1")
            .field("admission", &self.admission)
            .field("verified_at_height", &self.verified_at_height)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for PrivateSettlementProvisionalAdmissionV1<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PrivateSettlementProvisionalAdmissionV1")
            .field("reservation", &self.reservation)
            .finish_non_exhaustive()
    }
}

impl Drop for PrivateSettlementProvisionalAdmissionV1<'_> {
    fn drop(&mut self) {
        let Some((digest, ticket)) = self.reservation.take() else {
            return;
        };
        let mut state = self
            .store
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state
            .pending
            .get(&digest)
            .is_some_and(|pending| pending.ticket == ticket)
        {
            state.pending.remove(&digest);
        }
    }
}

/// Records and canonical bytes charged to one sponsor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct SidecarUsageV1 {
    records: usize,
    bytes: u64,
}

impl SidecarUsageV1 {
    fn plus(self, other: Self) -> Option<Self> {
        Some(Self {
            records: self.records.checked_add(other.records)?,
            bytes: self.bytes.checked_add(other.bytes)?,
        })
    }
}

/// Admission accounting rebuilt exactly from the index on every open.
///
/// Every index insertion, update and removal adjusts it, so restart, prune
/// and lifecycle transitions keep it equal to a recomputation from the
/// retained records.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct SidecarAccountingV1 {
    /// Unbound records and bytes per manifest sponsor.
    unbound_by_sponsor: BTreeMap<AccountId, SidecarUsageV1>,
    /// Provisional and nonterminal certified records.
    live_records: usize,
}

impl SidecarAccountingV1 {
    fn unbound(&self, sponsor: &AccountId) -> SidecarUsageV1 {
        self.unbound_by_sponsor
            .get(sponsor)
            .copied()
            .unwrap_or_default()
    }

    fn charge(
        &mut self,
        sponsor: &AccountId,
        unbound: bool,
        live: bool,
        bytes: u64,
    ) -> Result<(), PrivateSettlementSidecarStoreErrorV1> {
        let live_records = if live {
            self.live_records
                .checked_add(1)
                .ok_or(PrivateSettlementSidecarStoreErrorV1::Corrupt)?
        } else {
            self.live_records
        };
        if unbound {
            let usage = self.unbound(sponsor);
            let usage = SidecarUsageV1 {
                records: usage
                    .records
                    .checked_add(1)
                    .ok_or(PrivateSettlementSidecarStoreErrorV1::Corrupt)?,
                bytes: usage
                    .bytes
                    .checked_add(bytes)
                    .ok_or(PrivateSettlementSidecarStoreErrorV1::Corrupt)?,
            };
            self.unbound_by_sponsor.insert(sponsor.clone(), usage);
        }
        self.live_records = live_records;
        Ok(())
    }

    fn release(
        &mut self,
        sponsor: &AccountId,
        unbound: bool,
        live: bool,
        bytes: u64,
    ) -> Result<(), PrivateSettlementSidecarStoreErrorV1> {
        let live_records = if live {
            self.live_records
                .checked_sub(1)
                .ok_or(PrivateSettlementSidecarStoreErrorV1::Corrupt)?
        } else {
            self.live_records
        };
        if unbound {
            let usage = self
                .unbound_by_sponsor
                .get(sponsor)
                .copied()
                .ok_or(PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
            let usage = SidecarUsageV1 {
                records: usage
                    .records
                    .checked_sub(1)
                    .ok_or(PrivateSettlementSidecarStoreErrorV1::Corrupt)?,
                bytes: usage
                    .bytes
                    .checked_sub(bytes)
                    .ok_or(PrivateSettlementSidecarStoreErrorV1::Corrupt)?,
            };
            if usage == SidecarUsageV1::default() {
                self.unbound_by_sponsor.remove(sponsor);
            } else if usage.records == 0 {
                return Err(PrivateSettlementSidecarStoreErrorV1::Corrupt);
            } else {
                self.unbound_by_sponsor.insert(sponsor.clone(), usage);
            }
        }
        self.live_records = live_records;
        Ok(())
    }

    fn charge_indexed(
        &mut self,
        metadata: &IndexedPrivateSettlementSidecarV1,
    ) -> Result<(), PrivateSettlementSidecarStoreErrorV1> {
        self.charge(
            &metadata.sponsor,
            metadata.unbound(),
            metadata.live(),
            metadata.canonical_bytes,
        )
    }

    fn release_indexed(
        &mut self,
        metadata: &IndexedPrivateSettlementSidecarV1,
    ) -> Result<(), PrivateSettlementSidecarStoreErrorV1> {
        self.release(
            &metadata.sponsor,
            metadata.unbound(),
            metadata.live(),
            metadata.canonical_bytes,
        )
    }
}

/// The local reservations one staged leg holds. A leg reserves its nullifiers
/// and output commitments only: legs anchored at the same or different retained
/// roots of one pool do not exclude each other, because finalization appends
/// their outputs to the head current at its block.
#[derive(Clone, Debug, PartialEq, Eq)]
struct PrivateSettlementReservationKeysV1 {
    nullifiers: Vec<(
        PrivateSettlementRouteV1,
        PrivacyPoolIdV1,
        PrivacyNullifierV1,
    )>,
    output_commitments: Vec<(
        PrivateSettlementRouteV1,
        PrivacyPoolIdV1,
        PrivacyCommitmentV1,
    )>,
}

#[derive(Debug)]
struct SidecarStoreStateV1 {
    inventory: InventoryIndex,
    index: BTreeMap<Hash, IndexedPrivateSettlementSidecarV1>,
    by_leg: BTreeMap<(Hash, u8), Hash>,
    provisional_index: BTreeMap<Hash, IndexedPrivateSettlementProvisionalSidecarV1>,
    provisional_by_leg: BTreeMap<(Hash, u8), Hash>,
    nullifier_reservations: BTreeMap<
        (
            PrivateSettlementRouteV1,
            PrivacyPoolIdV1,
            PrivacyNullifierV1,
        ),
        Hash,
    >,
    output_reservations: BTreeMap<
        (
            PrivateSettlementRouteV1,
            PrivacyPoolIdV1,
            PrivacyCommitmentV1,
        ),
        Hash,
    >,
    /// New uploads admitted for proof verification but not yet written.
    pending: BTreeMap<Hash, PendingProvisionalAdmissionV1>,
    next_pending_ticket: u64,
    canonical_bytes: u64,
    accounting: SidecarAccountingV1,
    /// Priced committee records under `.priced`, outside `canonical_bytes`.
    priced: PricedCustodyIndexV1,
    poisoned: bool,
}

impl SidecarStoreStateV1 {
    /// Both identities must be free before a request without a ticket can proceed.
    fn ensure_no_pending_upload_v1(
        &self,
        candidate: &DurablePrivateSettlementProvisionalSidecarV1,
    ) -> Result<(), PrivateSettlementSidecarStoreErrorV1> {
        let leg_key = candidate.leg_key();
        if self.pending.contains_key(&candidate.payload_digest())
            || self
                .pending
                .values()
                .any(|pending| pending.leg_key == leg_key)
        {
            return Err(PrivateSettlementSidecarStoreErrorV1::AdmissionPending);
        }
        Ok(())
    }
}

#[derive(Debug)]
struct SidecarStoreDirectoryLeaseV1 {
    canonical_root: PathBuf,
}

impl Drop for SidecarStoreDirectoryLeaseV1 {
    fn drop(&mut self) {
        if let Ok(mut open_roots) = open_sidecar_store_roots_v1().lock() {
            open_roots.remove(&self.canonical_root);
        }
    }
}

/// Atomic owner-only file store for encrypted restricted sidecars.
///
/// One process-local lease and one held native exclusive lock enforce a single
/// writer. The shared filesystem owner retains directory and ancestor custody
/// on Unix and Windows; open validates every record before exposing the handle.
pub struct PrivateSettlementFileSidecarStoreV1 {
    root: PrivateDirectory,
    staging: PrivateDirectory,
    inventory_directory: PrivateDirectory,
    config: PrivateSettlementSidecarStoreConfigV1,
    state: Mutex<SidecarStoreStateV1>,
    /// Native proof verifications of provisional uploads, in memory only and
    /// under their own lock so verification never holds the store lock.
    proof_verifications: Mutex<admission::ProvisionalProofVerificationsV1>,
    _lease: SidecarStoreDirectoryLeaseV1,
    writer_lock: File,
}

impl fmt::Debug for PrivateSettlementFileSidecarStoreV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PrivateSettlementFileSidecarStoreV1")
            .field("root", &self.root)
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl PrivateSettlementFileSidecarStoreV1 {
    /// Open or create an exclusively owned durable store.
    ///
    /// # Errors
    ///
    /// Rejects unsafe filesystems, concurrent openers, permissive ownership,
    /// unknown entries, missing custody obligations or their records,
    /// corrupt/non-canonical records, and capacity violations.
    pub fn open(
        root: impl AsRef<Path>,
        config: PrivateSettlementSidecarStoreConfigV1,
    ) -> Result<Self, PrivateSettlementSidecarStoreErrorV1> {
        let requested_root = root.as_ref();
        if requested_root.as_os_str().is_empty() {
            return Err(PrivateSettlementSidecarStoreErrorV1::ConfigurationInvalid);
        }
        let root = PrivateDirectory::open_or_create(requested_root)
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
        let lease = acquire_sidecar_store_lease_v1(root.path().to_owned())?;
        let staging = open_sidecar_staging_v1(&root)?;
        let writer_lock = acquire_sidecar_store_writer_lock_v1(&staging)?;
        let (inventory_directory, size) = inventory::open(&root, &staging)?;
        // Persist the namespace observed after an interrupted rename before any
        // repair can make that observation authoritative across a second crash.
        for directory in [&root, &staging, &inventory_directory] {
            directory
                .sync()
                .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Backend)?;
        }
        let state = load_file_store_v1(&root, &staging, &inventory_directory, size)?;
        validate_sidecar_writer_v1(&staging, &writer_lock)?;
        Ok(Self {
            root,
            staging,
            inventory_directory,
            config,
            state: Mutex::new(state),
            proof_verifications: Mutex::default(),
            _lease: lease,
            writer_lock,
        })
    }

    /// Retained owner-only store directory.
    #[must_use]
    pub fn root(&self) -> &Path {
        self.root.path()
    }

    /// Commit every staged reservation for a test-network atomicity
    /// observation without exposing any reservation key.
    ///
    /// # Errors
    ///
    /// Fails closed when the store is poisoned, its lock is unavailable, or
    /// canonical encoding fails. Shipping builds do not compile this method.
    #[cfg(any(test, feature = "test-network-private-settlement-evidence"))]
    pub fn staged_lock_evidence_v1(
        &self,
    ) -> Result<PrivateSettlementStagedLockEvidenceV1, PrivateSettlementSidecarStoreErrorV1> {
        let state = self
            .state
            .lock()
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Backend)?;
        ensure_healthy_v1(&state)?;
        let nullifiers = norito::encode_canonical(&state.nullifier_reservations)
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Backend)?;
        let output_commitments = norito::encode_canonical(&state.output_reservations)
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Backend)?;
        let nullifier_count = u64::try_from(state.nullifier_reservations.len())
            .expect("private-settlement nullifier reservation count fits u64");
        let output_count = u64::try_from(state.output_reservations.len())
            .expect("private-settlement output reservation count fits u64");
        let counts = PrivateSettlementStagedLockCountsV1 {
            nullifiers: nullifier_count,
            output_commitments: output_count,
            total: nullifier_count
                .checked_add(output_count)
                .expect("private-settlement staged-lock count fits u64"),
        };
        let commitment = private_settlement_staged_lock_commitment_v1(
            &[
                (b"nullifiers", &nullifiers),
                (b"output_commitments", &output_commitments),
            ],
            counts,
        )?;
        Ok(PrivateSettlementStagedLockEvidenceV1 { commitment, counts })
    }

    /// Resolve an exact retry under the same lock at precheck and publication.
    /// Promotion can change the stored representation between those two points.
    /// Only a vacant digest and bundle leg return `Ok(false)`.
    fn has_durable_material_v1(
        &self,
        state: &SidecarStoreStateV1,
        candidate: &DurablePrivateSettlementProvisionalSidecarV1,
    ) -> Result<bool, PrivateSettlementSidecarStoreErrorV1> {
        let digest = candidate.payload_digest();
        let leg_key = candidate.leg_key();
        let matches = if state.provisional_index.contains_key(&digest) {
            self.read_provisional_record_v1(digest)?.material == candidate.material
        } else if state.index.contains_key(&digest) {
            let durable = self.read_record_v1(digest)?;
            final_matches_provisional_v1(&durable.sidecar, candidate)
        } else if state.provisional_by_leg.contains_key(&leg_key)
            || state.by_leg.contains_key(&leg_key)
        {
            false
        } else {
            return Ok(false);
        };
        if !matches {
            return Err(PrivateSettlementSidecarStoreErrorV1::Conflict);
        }
        Ok(true)
    }

    /// Durably persist exact pre-certification material before issuing a share.
    ///
    /// Reached only through [`PrivateSettlementVerifiedProvisionalUploadV1::publish`],
    /// so the material passed native proof verification. Exact retries are
    /// idempotent. A new record must hold `admission`'s own reservation, by
    /// digest and ticket. A retry without a reservation can only reuse a
    /// matching durable record.
    /// The durable record is fsynced and its directory entry committed before
    /// this method returns success; callers must not sign the availability
    /// body before that point.
    ///
    /// # Errors
    ///
    /// Returns a redacted validation, conflict, pending, unavailable, capacity,
    /// corruption, or persistence error.
    fn store_provisional_v1(
        &self,
        admission: &PrivateSettlementProvisionalAdmissionV1<'_>,
        material: PrivateSettlementProvisionalLegMaterialV1,
        stored_at_height: u64,
    ) -> Result<PrivateSettlementSidecarStoreOutcomeV1, PrivateSettlementSidecarStoreErrorV1> {
        material
            .validate()
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::InvalidSidecar)?;
        validate_provisional_authority_cryptography_v1(&material.committee_authority)?;
        if stored_at_height < material.manifest.authority_context_height
            || stored_at_height > material.manifest.expiry_height
        {
            return Err(PrivateSettlementSidecarStoreErrorV1::InvalidSidecar);
        }
        let candidate =
            DurablePrivateSettlementProvisionalSidecarV1::new(material, stored_at_height);
        candidate
            .validate()
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::InvalidSidecar)?;
        let digest = candidate.payload_digest();
        let encoded = norito::encode_canonical(&candidate)
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::InvalidSidecar)?;
        let encoded_len = u64::try_from(encoded.len())
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::CapacityExceeded)?;
        // Only the readable bound applies before the identity checks, so an
        // exact retry of durable custody stays idempotent; the admitted bound
        // applies to new records below.
        if encoded_len == 0 || encoded_len > PRIVATE_SETTLEMENT_SIDECAR_MAX_RECORD_BYTES_V1 {
            return Err(PrivateSettlementSidecarStoreErrorV1::CapacityExceeded);
        }

        let mut state = self
            .state
            .lock()
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Backend)?;
        ensure_healthy_v1(&state)?;
        if self.has_durable_material_v1(&state, &candidate)? {
            return Ok(PrivateSettlementSidecarStoreOutcomeV1::AlreadyStored);
        }
        let Some((reserved_digest, ticket)) = admission.reservation else {
            // A retry can reuse durable bytes above today's admission bounds.
            // If pruning won the race, only a fresh admission may recreate them.
            state.ensure_no_pending_upload_v1(&candidate)?;
            return Err(PrivateSettlementSidecarStoreErrorV1::Unavailable);
        };
        if reserved_digest != digest
            || !state
                .pending
                .get(&digest)
                .is_some_and(|pending| pending.ticket == ticket)
        {
            return Err(PrivateSettlementSidecarStoreErrorV1::Backend);
        }
        state.inventory.ensure_slot_available()?;
        // Take over only this ticket so the bounds count the record once.
        state.pending.remove(&digest);
        admit_new_record_v1(
            &state,
            self.config,
            candidate.material.manifest.sponsor(),
            encoded_len,
        )?;
        let next_bytes = state
            .canonical_bytes
            .checked_add(encoded_len)
            .ok_or(PrivateSettlementSidecarStoreErrorV1::CapacityExceeded)?;
        match self.persist_provisional_record_v1(digest, &encoded) {
            Ok(()) => {}
            Err(failure) if failure.may_have_committed => {
                insert_provisional_index_v1(&mut state, &candidate, encoded_len)?;
                state.canonical_bytes = next_bytes;
                state.poisoned = true;
                return Err(PrivateSettlementSidecarStoreErrorV1::Backend);
            }
            Err(_) => return Err(PrivateSettlementSidecarStoreErrorV1::Backend),
        }
        insert_provisional_index_v1(&mut state, &candidate, encoded_len)?;
        state.canonical_bytes = next_bytes;
        Ok(PrivateSettlementSidecarStoreOutcomeV1::Stored)
    }

    /// Promote fsync-backed provisional material to a certified sidecar.
    ///
    /// The final manifest may differ only by replacing every reserved-zero
    /// availability digest with its exact certificate digest. This leg's
    /// certificate body and all restricted bytes must match the provisional
    /// record byte-for-byte.
    ///
    /// # Errors
    ///
    /// Returns unavailable when no provisional material exists, conflict for
    /// substitution, or a redacted persistence/capacity failure.
    pub fn promote(
        &self,
        mut sidecar: PrivateSettlementRestrictedSidecarV1,
    ) -> Result<PrivateSettlementSidecarStoreOutcomeV1, PrivateSettlementSidecarStoreErrorV1> {
        sidecar.validate()?;
        let digest = sidecar.payload_digest();
        let leg_key = (
            sidecar.manifest.bundle_id,
            sidecar.payload.statement.leg_ordinal,
        );
        let mut state = self
            .state
            .lock()
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Backend)?;
        ensure_healthy_v1(&state)?;
        if state.index.contains_key(&digest) {
            let durable = self.read_record_v1(digest)?;
            return if same_restricted_material_v1(
                &durable.sidecar,
                &PrivateSettlementRestrictedSidecarWireV1::from(sidecar),
            ) {
                Ok(PrivateSettlementSidecarStoreOutcomeV1::AlreadyStored)
            } else {
                Err(PrivateSettlementSidecarStoreErrorV1::Conflict)
            };
        }
        let provisional_metadata = state
            .provisional_index
            .get(&digest)
            .cloned()
            .ok_or(PrivateSettlementSidecarStoreErrorV1::Unavailable)?;
        if state.provisional_by_leg.get(&leg_key) != Some(&digest) {
            return Err(PrivateSettlementSidecarStoreErrorV1::Conflict);
        }
        let provisional = self.read_provisional_record_v1(digest)?;
        sidecar.stored_at_height = provisional.stored_at_height;
        let mut candidate = DurablePrivateSettlementSidecarV1::new(sidecar);
        // A finality release recorded on the provisional record carries over,
        // whichever valid certificate the promotion presents: promotion never
        // reinstates a charge that finality ended.
        candidate.sponsor_charge_release = provisional.sponsor_charge_release;
        candidate.validate()?;
        if !final_matches_provisional_v1(&candidate.sidecar, &provisional) {
            return Err(PrivateSettlementSidecarStoreErrorV1::Conflict);
        }
        let encoded = norito::encode_canonical(&candidate)
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::InvalidSidecar)?;
        let encoded_len = u64::try_from(encoded.len())
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::CapacityExceeded)?;
        // Promotion replaces an admitted record whose growth was reserved at
        // admission, so of the byte bounds only the readable per-record bound
        // applies; the certified record still needs an inventory slot.
        if encoded_len == 0 || encoded_len > PRIVATE_SETTLEMENT_SIDECAR_MAX_RECORD_BYTES_V1 {
            return Err(PrivateSettlementSidecarStoreErrorV1::CapacityExceeded);
        }
        let next_bytes = state
            .canonical_bytes
            .checked_sub(provisional_metadata.canonical_bytes)
            .and_then(|bytes| bytes.checked_add(encoded_len))
            .ok_or(PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
        self.create_inventoried_record_v1(&mut state, digest, &encoded)?;
        if self.remove_provisional_record_v1(digest).is_err() {
            state.poisoned = true;
            return Err(PrivateSettlementSidecarStoreErrorV1::Backend);
        }
        remove_provisional_index_v1(&mut state, digest, &provisional_metadata)?;
        insert_index_v1(&mut state, &candidate, encoded_len)?;
        state.canonical_bytes = next_bytes;
        #[cfg(any(test, feature = "test-network-private-settlement-evidence"))]
        super::process_cut::after(super::process_cut::Boundary::Sidecar, &leg_key.0);
        Ok(PrivateSettlementSidecarStoreOutcomeV1::Stored)
    }

    /// Durably store one fully validated encrypted sidecar.
    ///
    /// Exact retries are idempotent. Any same-digest or same-bundle-leg
    /// substitution is rejected before mutation.
    ///
    /// # Errors
    ///
    /// Returns a typed validation, conflict, capacity, corruption, or backend error.
    #[cfg(test)]
    pub(crate) fn store(
        &self,
        sidecar: PrivateSettlementRestrictedSidecarV1,
    ) -> Result<PrivateSettlementSidecarStoreOutcomeV1, PrivateSettlementSidecarStoreErrorV1> {
        sidecar.validate()?;
        let digest = sidecar.payload_digest();
        let leg_key = (
            sidecar.manifest.bundle_id,
            sidecar.payload.statement.leg_ordinal,
        );
        let candidate = DurablePrivateSettlementSidecarV1::new(sidecar);
        candidate.validate()?;
        let encoded = norito::encode_canonical(&candidate)
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::InvalidSidecar)?;
        let encoded_len = u64::try_from(encoded.len())
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::CapacityExceeded)?;
        if encoded_len == 0 || encoded_len > PRIVATE_SETTLEMENT_SIDECAR_MAX_ADMITTED_RECORD_BYTES_V1
        {
            return Err(PrivateSettlementSidecarStoreErrorV1::CapacityExceeded);
        }

        let mut state = self
            .state
            .lock()
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Backend)?;
        ensure_healthy_v1(&state)?;
        if state.index.contains_key(&digest) {
            let durable = self.read_record_v1(digest)?;
            return if same_restricted_material_v1(&durable.sidecar, &candidate.sidecar) {
                Ok(PrivateSettlementSidecarStoreOutcomeV1::AlreadyStored)
            } else {
                Err(PrivateSettlementSidecarStoreErrorV1::Conflict)
            };
        }
        if state.by_leg.contains_key(&leg_key) {
            return Err(PrivateSettlementSidecarStoreErrorV1::Conflict);
        }
        admit_new_record_v1(
            &state,
            self.config,
            candidate.sidecar.manifest.sponsor(),
            encoded_len,
        )?;
        let next_bytes = state
            .canonical_bytes
            .checked_add(encoded_len)
            .ok_or(PrivateSettlementSidecarStoreErrorV1::CapacityExceeded)?;
        self.create_inventoried_record_v1(&mut state, digest, &encoded)?;
        insert_index_v1(&mut state, &candidate, encoded_len)?;
        state.canonical_bytes = next_bytes;
        Ok(PrivateSettlementSidecarStoreOutcomeV1::Stored)
    }

    /// Refuse, before proof verification, an upload the write could not admit.
    ///
    /// The record is measured exactly as `store_provisional_v1` would encode
    /// it at `stored_at_height`. An upload whose full material is already
    /// durable here passes without a reservation, so idempotent share
    /// requests keep working at quota; admission still verifies its proof. A
    /// digest or bundle leg durable with different material is refused as a
    /// conflict, and one already being admitted as pending. A new upload then
    /// reserves its quota and capacity until the returned admission is dropped
    /// or the write takes it over. `store_provisional_v1` repeats the binding
    /// checks under the same lock as the write.
    fn precheck_provisional_admission_v1(
        &self,
        material: &PrivateSettlementProvisionalLegMaterialV1,
        stored_at_height: u64,
    ) -> Result<PrivateSettlementProvisionalAdmissionV1<'_>, PrivateSettlementSidecarStoreErrorV1>
    {
        let candidate =
            DurablePrivateSettlementProvisionalSidecarV1::new(material.clone(), stored_at_height);
        let digest = candidate.payload_digest();
        let leg_key = candidate.leg_key();
        let encoded_len = norito::canonical_frame_len(&candidate)
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::InvalidSidecar)
            .and_then(|len| {
                u64::try_from(len)
                    .map_err(|_| PrivateSettlementSidecarStoreErrorV1::CapacityExceeded)
            })?;
        // Account for the actual governed material outside the store lock.
        // Only a new admission spends capacity. An exact retry keeps its slot.
        let growth = lifecycle_growth_bound_v1(material)?;
        let mut state = self
            .state
            .lock()
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Backend)?;
        ensure_healthy_v1(&state)?;
        if self.has_durable_material_v1(&state, &candidate)? {
            return Ok(PrivateSettlementProvisionalAdmissionV1 {
                store: self,
                reservation: None,
            });
        }
        state.ensure_no_pending_upload_v1(&candidate)?;
        if growth > PRIVATE_SETTLEMENT_SIDECAR_GROWTH_RESERVE_BYTES_V1 {
            return Err(PrivateSettlementSidecarStoreErrorV1::CapacityExceeded);
        }
        admit_new_record_v1(
            &state,
            self.config,
            material.manifest.sponsor(),
            encoded_len,
        )?;
        let ticket = state.next_pending_ticket;
        state.next_pending_ticket = ticket
            .checked_add(1)
            .ok_or(PrivateSettlementSidecarStoreErrorV1::Backend)?;
        state.pending.insert(
            digest,
            PendingProvisionalAdmissionV1 {
                leg_key,
                sponsor: material.manifest.sponsor().clone(),
                canonical_bytes: encoded_len,
                ticket,
            },
        );
        Ok(PrivateSettlementProvisionalAdmissionV1 {
            store: self,
            reservation: Some((digest, ticket)),
        })
    }

    /// Run the precheck with its reservation and treat the upload as
    /// verified, for tests whose fixture proofs are synthetic. Production
    /// uploads come only from admission after native verification.
    #[cfg(any(test, feature = "iroha-core-tests"))]
    pub(crate) fn admit_provisional_unverified_for_tests(
        &self,
        material: PrivateSettlementProvisionalLegMaterialV1,
        stored_at_height: u64,
    ) -> Result<
        PrivateSettlementVerifiedProvisionalUploadV1<'_>,
        PrivateSettlementSidecarStoreErrorV1,
    > {
        let admission = self.precheck_provisional_admission_v1(&material, stored_at_height)?;
        Ok(
            PrivateSettlementVerifiedProvisionalUploadV1::assume_verified_for_store_tests(
                admission,
                material,
                stored_at_height,
            ),
        )
    }

    /// Write provisional material through the precheck and publication
    /// without proof verification, for store tests whose fixture proofs are
    /// synthetic, in this crate and in crates that enable `iroha-core-tests`.
    /// Production writes need a verified upload.
    ///
    /// # Errors
    ///
    /// Returns the precheck's or the publication's refusal.
    #[cfg(any(test, feature = "iroha-core-tests"))]
    pub fn store_provisional_unverified_for_tests(
        &self,
        material: PrivateSettlementProvisionalLegMaterialV1,
        stored_at_height: u64,
    ) -> Result<PrivateSettlementSidecarStoreOutcomeV1, PrivateSettlementSidecarStoreErrorV1> {
        self.admit_provisional_unverified_for_tests(material, stored_at_height)?
            .publish()
    }

    /// Count the sponsor's pending registration charges after a journal reopen.
    #[cfg(test)]
    pub(crate) fn unbound_leg_count_v1(&self, sponsor: &AccountId) -> usize {
        self.accounting_v1().unbound(sponsor).records
    }

    #[cfg(test)]
    fn accounting_v1(&self) -> SidecarAccountingV1 {
        self.state
            .lock()
            .expect("sidecar store lock")
            .accounting
            .clone()
    }

    /// Test-only direct access to fsync-backed Prepare evidence.
    ///
    /// This capability is crate-private: callers cannot manufacture it from a
    /// digest, byte count, or claimed filesystem write.  The full persisted
    /// immutable record is decoded and validated before evidence is returned.
    #[cfg(test)]
    pub(crate) fn durable_availability_evidence(
        &self,
        digest: Hash,
    ) -> Result<PrivateSettlementDurableAvailabilityV1, PrivateSettlementSidecarStoreErrorV1> {
        let state = self
            .state
            .lock()
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Backend)?;
        ensure_healthy_v1(&state)?;
        if !state.index.contains_key(&digest) {
            return Err(PrivateSettlementSidecarStoreErrorV1::Unavailable);
        }
        let durable = self.read_record_v1(digest)?;
        durable.validate()?;
        durable_availability_evidence_for_wire_v1(&durable.sidecar)
    }

    /// Read the allowlisted public lifecycle projection for one encrypted leg.
    ///
    /// Missing and retention-expired records deliberately share the same
    /// unavailable result.  This projection never contains proof bytes,
    /// capsule bytes, approvals, accounts other than the already-public bundle
    /// sponsor, assets, amounts, memos, or note openings.
    ///
    /// # Errors
    ///
    /// Returns unavailable or a local corruption/backend error.
    pub fn public_status(
        &self,
        digest: Hash,
        authoritative_height: u64,
    ) -> Result<PrivateSettlementPublicSidecarStatusV1, PrivateSettlementSidecarStoreErrorV1> {
        let state = self
            .state
            .lock()
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Backend)?;
        ensure_healthy_v1(&state)?;
        let metadata = state
            .index
            .get(&digest)
            .ok_or(PrivateSettlementSidecarStoreErrorV1::Unavailable)?;
        if authoritative_height > metadata.retention_until_height {
            return Err(PrivateSettlementSidecarStoreErrorV1::Unavailable);
        }
        let durable = self.read_record_v1(digest)?;
        Ok(PrivateSettlementPublicSidecarStatusV1 {
            bundle_id: durable.sidecar.manifest.bundle_id,
            payload_digest: digest,
            leg_ordinal: durable.sidecar.payload.statement.leg_ordinal,
            route: durable.sidecar.payload.statement.route,
            stored_at_height: durable.sidecar.stored_at_height,
            lifecycle_height: durable.lifecycle_height,
            expiry_height: durable.sidecar.manifest.expiry_height,
            lifecycle: durable.lifecycle,
        })
    }

    /// Recover exact durable phase certificates as the immutable bundle sponsor.
    ///
    /// Unknown, wrong-sponsor, and retention-expired records deliberately share
    /// the same unavailable result. A caller who is not the indexed sponsor is
    /// refused from the index, with retention, before the record is read. For
    /// the sponsor, the full owner-only record is decoded and validated, and
    /// its durable sponsor checked again, before any quorum material is
    /// returned.
    ///
    /// # Errors
    ///
    /// Returns unavailable or a local corruption/backend error.
    pub fn sponsor_phase_certificates(
        &self,
        digest: Hash,
        sponsor: &AccountId,
        authoritative_height: u64,
    ) -> Result<PrivateSettlementSponsorPhaseCertificatesV1, PrivateSettlementSidecarStoreErrorV1>
    {
        let state = self
            .state
            .lock()
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Backend)?;
        ensure_healthy_v1(&state)?;
        let metadata = state
            .index
            .get(&digest)
            .ok_or(PrivateSettlementSidecarStoreErrorV1::Unavailable)?;
        if authoritative_height > metadata.retention_until_height || &metadata.sponsor != sponsor {
            return Err(PrivateSettlementSidecarStoreErrorV1::Unavailable);
        }
        let durable = self.read_record_v1(digest)?;
        if durable.sidecar.manifest.sponsor() != sponsor {
            return Err(PrivateSettlementSidecarStoreErrorV1::Unavailable);
        }
        Ok(PrivateSettlementSponsorPhaseCertificatesV1 {
            bundle_id: durable.sidecar.manifest.bundle_id,
            payload_digest: digest,
            leg_ordinal: durable.sidecar.payload.statement.leg_ordinal,
            lifecycle: durable.lifecycle,
            prepare_certificate: durable.prepare_certificate,
            commit_certificate: durable.commit_certificate,
        })
    }

    /// Read a public lifecycle projection of this node's retained bundle legs.
    ///
    /// The result contains only the already-public manifest and aggregate phase
    /// counters. It never contains proof bytes, capsules, approvals, or audit
    /// plaintext. Missing and internally inconsistent bundles fail closed.
    ///
    /// # Errors
    ///
    /// Returns unavailable for an unknown bundle and corruption for conflicting
    /// local manifests or index keys that do not bind the exact durable manifest leg.
    /// Sparse local ordinal subsets are valid; all-leg states require every leg.
    pub fn public_bundle_status(
        &self,
        bundle_id: Hash,
        authoritative_height: u64,
    ) -> Result<PrivateSettlementPublicBundleStatusV1, PrivateSettlementSidecarStoreErrorV1> {
        let state = self
            .state
            .lock()
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Backend)?;
        ensure_healthy_v1(&state)?;
        // Only this bundle's legs: a range of the leg index, not a store scan.
        let mut digests = state
            .by_leg
            .range((bundle_id, 0)..=(bundle_id, u8::MAX))
            .map(|((_, ordinal), digest)| (*ordinal, *digest))
            .collect::<Vec<_>>();
        if digests.is_empty() {
            return Err(PrivateSettlementSidecarStoreErrorV1::Unavailable);
        }
        digests.sort_unstable_by_key(|(ordinal, _)| *ordinal);

        let mut manifest = None;
        let mut lifecycles = Vec::with_capacity(digests.len());
        let mut lifecycle_height = 0_u64;
        for (ordinal, digest) in digests {
            let metadata = state
                .index
                .get(&digest)
                .ok_or(PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
            let durable = self.read_record_v1(digest)?;
            durable.validate()?;
            let leg = durable
                .sidecar
                .manifest
                .legs
                .get(usize::from(ordinal))
                .ok_or(PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
            if metadata.bundle_id != bundle_id
                || metadata.leg_ordinal != ordinal
                || durable.sidecar.manifest.bundle_id != bundle_id
                || durable.sidecar.payload.statement.leg_ordinal != ordinal
                || leg.ordinal != ordinal
                || leg.payload_digest != digest
            {
                return Err(PrivateSettlementSidecarStoreErrorV1::Corrupt);
            }
            match &manifest {
                None => manifest = Some(durable.sidecar.manifest.clone()),
                Some(expected) if expected == &durable.sidecar.manifest => {}
                Some(_) => return Err(PrivateSettlementSidecarStoreErrorV1::Corrupt),
            }
            lifecycle_height = lifecycle_height.max(metadata.lifecycle_height);
            lifecycles.push(metadata.lifecycle);
        }
        let manifest = manifest.ok_or(PrivateSettlementSidecarStoreErrorV1::Unavailable)?;
        let complete = lifecycles.len() == manifest.legs.len();
        let lifecycle = if authoritative_height > manifest.expiry_height
            || lifecycles.contains(&PrivateSettlementSidecarLifecycleV1::Expired)
        {
            PrivateSettlementSidecarLifecycleV1::Expired
        } else if lifecycles.contains(&PrivateSettlementSidecarLifecycleV1::Aborted) {
            PrivateSettlementSidecarLifecycleV1::Aborted
        } else if complete
            && lifecycles
                .iter()
                .all(|state| *state == PrivateSettlementSidecarLifecycleV1::Finalized)
        {
            PrivateSettlementSidecarLifecycleV1::Finalized
        } else if complete
            && lifecycles.iter().all(|state| {
                matches!(
                    state,
                    PrivateSettlementSidecarLifecycleV1::CommitCertified
                        | PrivateSettlementSidecarLifecycleV1::Finalized
                )
            })
        {
            PrivateSettlementSidecarLifecycleV1::CommitCertified
        } else if complete
            && lifecycles.iter().all(|state| {
                matches!(
                    state,
                    PrivateSettlementSidecarLifecycleV1::Prepared
                        | PrivateSettlementSidecarLifecycleV1::CommitCertified
                        | PrivateSettlementSidecarLifecycleV1::Finalized
                )
            })
        {
            PrivateSettlementSidecarLifecycleV1::Prepared
        } else if complete
            && lifecycles
                .iter()
                .all(|state| !matches!(state, PrivateSettlementSidecarLifecycleV1::Collecting))
        {
            PrivateSettlementSidecarLifecycleV1::Audited
        } else {
            PrivateSettlementSidecarLifecycleV1::Collecting
        };
        let durable_legs = u8::try_from(lifecycles.len())
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
        Ok(PrivateSettlementPublicBundleStatusV1 {
            manifest,
            lifecycle,
            lifecycle_height,
            durable_legs,
        })
    }

    /// Enumerate one deterministic bounded page of nonterminal local records.
    ///
    /// Certified and provisional records are visited in one digest order; a
    /// candidate is a nonterminal certified record or a provisional record
    /// that no committed receipt has yet released or set aside. The
    /// projection contains only opaque public identifiers and
    /// lifecycle metadata. It never decodes or returns proof, capsule, policy,
    /// or account material. The cursor advances across terminal and released
    /// records as well, ensuring a bounded full-store pass even when most
    /// records are already complete.
    ///
    /// # Errors
    ///
    /// Rejects zero or oversized pages and returns a redacted store-health error.
    pub fn reconciliation_page(
        &self,
        after: Option<Hash>,
        limit: usize,
    ) -> Result<PrivateSettlementReconciliationPageV1, PrivateSettlementSidecarStoreErrorV1> {
        if limit == 0 || limit > PRIVATE_SETTLEMENT_RECONCILIATION_MAX_PAGE_RECORDS_V1 {
            return Err(PrivateSettlementSidecarStoreErrorV1::ConfigurationInvalid);
        }
        let state = self
            .state
            .lock()
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Backend)?;
        ensure_healthy_v1(&state)?;
        // Only a store-wide observation can rule out work for both the priced
        // registration cursor and retention pruning. In particular, include
        // shared priced evidence even when its final local leg was removed.
        if state.index.is_empty()
            && state.provisional_index.is_empty()
            && state.priced.usage().records == 0
        {
            return Ok(PrivateSettlementReconciliationPageV1 {
                store_empty: true,
                candidates: Vec::new(),
                next_cursor: None,
            });
        }
        let lower = after.map_or(std::ops::Bound::Unbounded, std::ops::Bound::Excluded);
        let mut certified = state
            .index
            .range((lower, std::ops::Bound::Unbounded))
            .peekable();
        let mut provisional = state
            .provisional_index
            .range((lower, std::ops::Bound::Unbounded))
            .peekable();
        let mut candidates = Vec::with_capacity(limit);
        let mut last_visited = None;
        for _ in 0..limit {
            // A digest names a certified or a provisional record, never both.
            let take_certified = match (certified.peek(), provisional.peek()) {
                (Some((certified_digest, _)), Some((provisional_digest, _))) => {
                    certified_digest < provisional_digest
                }
                (Some(_), None) => true,
                (None, Some(_)) => false,
                (None, None) => break,
            };
            if take_certified {
                let Some((payload_digest, metadata)) = certified.next() else {
                    break;
                };
                last_visited = Some(*payload_digest);
                if !metadata.lifecycle.is_terminal() {
                    candidates.push(PrivateSettlementReconciliationCandidateV1 {
                        payload_digest: *payload_digest,
                        bundle_id: metadata.bundle_id,
                        expiry_height: metadata.expiry_height,
                        lifecycle: Some(metadata.lifecycle),
                    });
                }
            } else {
                let Some((payload_digest, metadata)) = provisional.next() else {
                    break;
                };
                last_visited = Some(*payload_digest);
                if !metadata.reconciled() {
                    candidates.push(PrivateSettlementReconciliationCandidateV1 {
                        payload_digest: *payload_digest,
                        bundle_id: metadata.bundle_id,
                        expiry_height: metadata.expiry_height,
                        lifecycle: None,
                    });
                }
            }
        }
        let next_cursor = if certified.peek().is_some() || provisional.peek().is_some() {
            last_visited
        } else {
            None
        };
        Ok(PrivateSettlementReconciliationPageV1 {
            store_empty: false,
            candidates,
            next_cursor,
        })
    }

    /// Fetch proof material for one exact participant validator.
    ///
    /// Missing, expired-retention, and unauthorized requests all return
    /// [`PrivateSettlementSidecarStoreErrorV1::Unavailable`]. The encrypted
    /// capsule itself is deliberately absent from this view.
    ///
    /// # Errors
    ///
    /// Returns unavailable or a local corruption/backend error.
    pub fn fetch_for_committee(
        &self,
        digest: Hash,
        validator: &PeerId,
        authoritative_height: u64,
    ) -> Result<PrivateSettlementCommitteeSidecarViewV1, PrivateSettlementSidecarStoreErrorV1> {
        let state = self
            .state
            .lock()
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Backend)?;
        ensure_healthy_v1(&state)?;
        let metadata = state
            .index
            .get(&digest)
            .ok_or(PrivateSettlementSidecarStoreErrorV1::Unavailable)?;
        // Refuse a key outside the leg committee from the index, before the
        // record is read under the store mutex.
        if authoritative_height > metadata.retention_until_height
            || !metadata.committee.contains(validator)
        {
            return Err(PrivateSettlementSidecarStoreErrorV1::Unavailable);
        }
        let durable = self.read_record_v1(digest)?;
        if !durable.sidecar.authority.validators.contains(validator) {
            return Err(PrivateSettlementSidecarStoreErrorV1::Unavailable);
        }
        let capsule_digest = durable
            .sidecar
            .payload
            .audit_capsule
            .digest()
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
        Ok(PrivateSettlementCommitteeSidecarViewV1 {
            manifest: durable.sidecar.manifest,
            policy: durable.sidecar.policy,
            authority: durable.sidecar.authority,
            statement: durable.sidecar.payload.statement,
            proof: durable.sidecar.payload.proof,
            delta: durable.sidecar.payload.delta,
            audit_approvals: durable.audit_approvals,
            audit_capsule_digest: capsule_digest,
            availability: durable.sidecar.payload.availability,
            lifecycle: durable.lifecycle,
        })
    }

    /// Fetch one threshold-audited immutable record for complete committee validation.
    ///
    /// This access is restricted to the private-settlement runtime. It returns
    /// the encrypted capsule only so the exact payload and fsync evidence can
    /// be revalidated internally; the committee service returns only a Prepare
    /// body to its caller.
    pub(super) fn fetch_for_committee_validation(
        &self,
        digest: Hash,
        validator: &PeerId,
        manifest: &AtomicPrivateSettlementV1,
        authoritative_height: u64,
    ) -> Result<PrivateSettlementCommitteeValidationMaterialV1, PrivateSettlementSidecarStoreErrorV1>
    {
        let state = self
            .state
            .lock()
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Backend)?;
        ensure_healthy_v1(&state)?;
        let metadata = state
            .index
            .get(&digest)
            .ok_or(PrivateSettlementSidecarStoreErrorV1::Unavailable)?;
        if authoritative_height < metadata.lifecycle_height
            || authoritative_height > metadata.expiry_height
            || authoritative_height > metadata.retention_until_height
            || !matches!(
                metadata.lifecycle,
                PrivateSettlementSidecarLifecycleV1::Audited
                    | PrivateSettlementSidecarLifecycleV1::Prepared
                    | PrivateSettlementSidecarLifecycleV1::CommitCertified
            )
        {
            return Err(PrivateSettlementSidecarStoreErrorV1::Unavailable);
        }
        let durable = self.read_record_v1(digest)?;
        durable
            .sidecar
            .phase_member_index_v1(digest, validator, manifest)?;
        let availability = durable_availability_evidence_for_wire_v1(&durable.sidecar)?;
        Ok(PrivateSettlementCommitteeValidationMaterialV1 {
            manifest: durable.sidecar.manifest,
            policy: durable.sidecar.policy,
            authority: durable.sidecar.authority,
            payload: durable.sidecar.payload,
            audit_approvals: durable.audit_approvals,
            availability,
        })
    }

    /// Fetch the padded encrypted capsule for one exact governed auditor.
    ///
    /// Missing, expired-retention, and unauthorized requests intentionally
    /// share one unavailable response. This method never decrypts the capsule.
    ///
    /// # Errors
    ///
    /// Returns unavailable or a local corruption/backend error.
    #[cfg(test)]
    pub(crate) fn fetch_for_auditor(
        &self,
        digest: Hash,
        auditor: &AccountId,
        authoritative_height: u64,
    ) -> Result<PrivateSettlementAuditorSidecarViewV1, PrivateSettlementSidecarStoreErrorV1> {
        let view = self.auditor_material_v1(digest, authoritative_height)?;
        if !view
            .policy
            .body
            .auditors
            .iter()
            .any(|entry| &entry.auditor_id == auditor)
        {
            return Err(PrivateSettlementSidecarStoreErrorV1::Unavailable);
        }
        Ok(view)
    }

    /// Read the exact immutable auditor material for core authorization.
    ///
    /// This least-privilege primitive is module-private: callers outside core
    /// cannot turn knowledge of a payload digest into capsule access. The
    /// public core operation validates the returned route, pool, network,
    /// historical governance revision, current governance revision, and
    /// authenticated signing key against one exact state snapshot before the
    /// view crosses the crate boundary.
    pub(super) fn auditor_material_v1(
        &self,
        digest: Hash,
        authoritative_height: u64,
    ) -> Result<PrivateSettlementAuditorSidecarViewV1, PrivateSettlementSidecarStoreErrorV1> {
        let state = self
            .state
            .lock()
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Backend)?;
        ensure_healthy_v1(&state)?;
        let metadata = state
            .index
            .get(&digest)
            .ok_or(PrivateSettlementSidecarStoreErrorV1::Unavailable)?;
        if authoritative_height < metadata.stored_at_height
            || authoritative_height < metadata.lifecycle_height
            || authoritative_height > metadata.retention_until_height
        {
            return Err(PrivateSettlementSidecarStoreErrorV1::Unavailable);
        }
        let durable = self.read_record_v1(digest)?;
        Ok(PrivateSettlementAuditorSidecarViewV1 {
            manifest: durable.sidecar.manifest,
            policy: durable.sidecar.policy,
            authority: durable.sidecar.authority,
            statement: durable.sidecar.payload.statement,
            delta: durable.sidecar.payload.delta,
            audit_capsule: durable.sidecar.payload.audit_capsule,
            availability: durable.sidecar.payload.availability,
            lifecycle: durable.lifecycle,
        })
    }

    /// Fetch the retained proof view of one leg for one exact committee validator.
    ///
    /// The record may be certified or still provisional: the read serves what
    /// this validator's availability share covers, keyed by the final manifest
    /// and the certificate that manifest names (see
    /// [`Self::retained_material_v1`]). Every refusal is
    /// [`PrivateSettlementSidecarStoreErrorV1::Unavailable`]; the capsule bytes
    /// are never returned.
    ///
    /// # Errors
    ///
    /// Returns unavailable or a local corruption/backend error.
    pub(super) fn fetch_retained_for_committee(
        &self,
        digest: Hash,
        responder: &PeerId,
        validator: &PeerId,
        manifest: &AtomicPrivateSettlementV1,
        availability: &PrivateSettlementSidecarAvailabilityV1,
        authoritative_height: u64,
    ) -> Result<PrivateSettlementRetainedCommitteeViewV1, PrivateSettlementSidecarStoreErrorV1>
    {
        let material = self.retained_material_v1(
            digest,
            responder,
            PrivateSettlementRetainedReaderV1::Committee(validator),
            manifest,
            availability,
            authoritative_height,
        )?;
        let audit_capsule_digest = material
            .audit_capsule
            .digest()
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
        Ok(PrivateSettlementRetainedCommitteeViewV1 {
            authoritative_height,
            manifest: material.manifest,
            audit_policy: material.audit_policy,
            committee_authority: material.committee_authority,
            statement: material.statement,
            proof: material.proof,
            delta: material.delta,
            audit_capsule_digest,
            availability: material.availability,
        })
    }

    /// Read the material one availability share of `responder` covers.
    ///
    /// The reader presents the final `manifest` and the `availability`
    /// certificate whose digest that manifest names for this leg. From the
    /// index, before any record is read, the read refuses an unknown digest, a
    /// provisional record reconciliation set aside, a record past its signed
    /// retention, another bundle or leg certificate, and a committee reader
    /// outside the leg committee. It then reads the certified record or, if
    /// none, the provisional one, and requires the record's signed body to
    /// equal the certificate's byte for byte, the record's manifest projection
    /// to equal the presented manifest's, and the certificate to verify under
    /// the record's committee authority with `responder`'s signer bit set. So
    /// it serves only bytes this validator durably wrote and signed, which a
    /// reader can name only by holding a certificate over them. It writes
    /// nothing and charges no quota.
    pub(super) fn retained_material_v1(
        &self,
        digest: Hash,
        responder: &PeerId,
        reader: PrivateSettlementRetainedReaderV1<'_>,
        manifest: &AtomicPrivateSettlementV1,
        availability: &PrivateSettlementSidecarAvailabilityV1,
        authoritative_height: u64,
    ) -> Result<PrivateSettlementRetainedLegMaterialV1, PrivateSettlementSidecarStoreErrorV1> {
        let unavailable = || PrivateSettlementSidecarStoreErrorV1::Unavailable;
        let certificate_digest = availability.digest().map_err(|_| unavailable())?;
        if availability.body.payload_digest != digest {
            return Err(unavailable());
        }
        let state = self
            .state
            .lock()
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Backend)?;
        ensure_healthy_v1(&state)?;
        let (certified, bundle_id, leg_ordinal, retention_until_height, committee) =
            if let Some(metadata) = state.index.get(&digest) {
                (
                    true,
                    metadata.bundle_id,
                    metadata.leg_ordinal,
                    metadata.retention_until_height,
                    &metadata.committee,
                )
            } else {
                let metadata = state
                    .provisional_index
                    .get(&digest)
                    .ok_or_else(unavailable)?;
                if metadata.set_aside_by.is_some() {
                    return Err(unavailable());
                }
                (
                    false,
                    metadata.bundle_id,
                    metadata.leg_ordinal,
                    metadata.retention_until_height,
                    &metadata.committee,
                )
            };
        if authoritative_height > retention_until_height
            || manifest.bundle_id != bundle_id
            || manifest
                .legs
                .get(usize::from(leg_ordinal))
                .map(|leg| leg.availability_certificate_digest)
                != Some(certificate_digest)
            || matches!(
                reader,
                PrivateSettlementRetainedReaderV1::Committee(validator)
                    if !committee.contains(validator)
            )
        {
            return Err(unavailable());
        }
        let (stored_at_height, record_manifest, body, material) = if certified {
            let durable = self.read_record_v1(digest)?;
            let sidecar = durable.sidecar;
            (
                sidecar.stored_at_height,
                sidecar.manifest,
                sidecar.payload.availability.body,
                PrivateSettlementRetainedLegMaterialV1 {
                    manifest: manifest.clone(),
                    audit_policy: sidecar.policy,
                    committee_authority: sidecar.authority,
                    statement: sidecar.payload.statement,
                    proof: sidecar.payload.proof,
                    delta: sidecar.payload.delta,
                    audit_capsule: sidecar.payload.audit_capsule,
                    availability: availability.clone(),
                },
            )
        } else {
            let provisional = self.read_provisional_record_v1(digest)?;
            let leg = provisional.material;
            (
                provisional.stored_at_height,
                leg.manifest,
                leg.availability_body,
                PrivateSettlementRetainedLegMaterialV1 {
                    manifest: manifest.clone(),
                    audit_policy: leg.audit_policy,
                    committee_authority: leg.committee_authority,
                    statement: leg.statement,
                    proof: leg.proof,
                    delta: leg.delta,
                    audit_capsule: leg.audit_capsule,
                    availability: availability.clone(),
                },
            )
        };
        let authority = &material.committee_authority;
        if authoritative_height < stored_at_height
            || body != availability.body
            || projected_manifest_digest_v1(&record_manifest).map_err(|_| unavailable())?
                != projected_manifest_digest_v1(manifest).map_err(|_| unavailable())?
            || matches!(
                reader,
                PrivateSettlementRetainedReaderV1::Committee(validator)
                    if !authority.validators.contains(validator)
            )
        {
            return Err(unavailable());
        }
        verify_private_settlement_availability_certificate_v1(availability, authority)
            .map_err(|_| unavailable())?;
        let signer = authority
            .validators
            .iter()
            .position(|validator| validator == responder)
            .ok_or_else(unavailable)?;
        if availability.signers_bitmap & (1_u8 << signer) == 0 {
            return Err(unavailable());
        }
        Ok(material)
    }

    /// Durably collect one purpose-separated governed auditor approval.
    ///
    /// Approvals are stored in canonical auditor-id order.  Exact retries are
    /// idempotent, a second distinct approval from the same auditor conflicts,
    /// and the record enters `Audited` only when the immutable policy threshold
    /// is durably present.  This permits `M-of-N` policies to survive process
    /// restarts without weakening the Prepare threshold.
    ///
    /// # Errors
    ///
    /// Returns a redacted unavailable, invalid-transition, conflict,
    /// corruption, capacity, or backend error.
    pub fn record_audit_approval(
        &self,
        digest: Hash,
        approval: PrivateSettlementAuditApprovalV1,
        authoritative_height: u64,
    ) -> Result<PrivateSettlementAuditCollectionOutcomeV1, PrivateSettlementSidecarStoreErrorV1>
    {
        let mut state = self
            .state
            .lock()
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Backend)?;
        ensure_healthy_v1(&state)?;
        let metadata = state
            .index
            .get(&digest)
            .ok_or(PrivateSettlementSidecarStoreErrorV1::Unavailable)?
            .clone();
        if authoritative_height < metadata.lifecycle_height
            || authoritative_height > metadata.expiry_height
            || !matches!(
                metadata.lifecycle,
                PrivateSettlementSidecarLifecycleV1::Collecting
                    | PrivateSettlementSidecarLifecycleV1::Audited
            )
        {
            return Err(PrivateSettlementSidecarStoreErrorV1::InvalidTransition);
        }
        let mut durable = self.read_record_v1(digest)?;
        validate_private_settlement_audit_approval_v1(
            &approval,
            &durable.sidecar.policy,
            &durable.sidecar.payload,
            authoritative_height,
        )
        .map_err(|_| PrivateSettlementSidecarStoreErrorV1::InvalidTransition)?;
        let required = durable.sidecar.policy.body.min_approvals;
        match durable
            .audit_approvals
            .binary_search_by(|candidate| candidate.body.auditor_id.cmp(&approval.body.auditor_id))
        {
            Ok(index) => {
                // External providers may produce different valid encodings for
                // the same purpose-separated approval body.
                // Identity and every settlement binding live in the body, so
                // a body-equivalent retry is idempotent after the new
                // signature has already passed validation above.
                if durable.audit_approvals[index].body != approval.body {
                    return Err(PrivateSettlementSidecarStoreErrorV1::Conflict);
                }
                let collected = u8::try_from(durable.audit_approvals.len())
                    .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
                return Ok(PrivateSettlementAuditCollectionOutcomeV1 {
                    collected,
                    required,
                    newly_recorded: false,
                    audited: durable.lifecycle != PrivateSettlementSidecarLifecycleV1::Collecting,
                });
            }
            Err(_) if durable.lifecycle == PrivateSettlementSidecarLifecycleV1::Audited => {
                return Err(PrivateSettlementSidecarStoreErrorV1::InvalidTransition);
            }
            Err(index) => durable.audit_approvals.insert(index, approval),
        }
        let collected = u8::try_from(durable.audit_approvals.len())
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
        durable.lifecycle_height = authoritative_height;
        durable.audit_approval_validation_height = Some(authoritative_height);
        if collected >= required {
            validate_private_settlement_audit_approvals_v1(
                &durable.audit_approvals,
                &durable.sidecar.policy,
                &durable.sidecar.payload,
                authoritative_height,
            )
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::InvalidTransition)?;
            durable.lifecycle = PrivateSettlementSidecarLifecycleV1::Audited;
        }
        durable.validate()?;
        self.persist_lifecycle_record_v1(&mut state, digest, &metadata, &durable)?;
        Ok(PrivateSettlementAuditCollectionOutcomeV1 {
            collected,
            required,
            newly_recorded: true,
            audited: durable.lifecycle == PrivateSettlementSidecarLifecycleV1::Audited,
        })
    }

    /// Test-only bulk persistence of the exact canonical auditor threshold.
    ///
    /// The approvals are signature-verified against the stored policy and
    /// immutable sidecar. Exact retries are idempotent; substitutions fail.
    #[cfg(test)]
    pub(crate) fn record_audited(
        &self,
        digest: Hash,
        approvals: Vec<PrivateSettlementAuditApprovalV1>,
        authoritative_height: u64,
    ) -> Result<(), PrivateSettlementSidecarStoreErrorV1> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Backend)?;
        ensure_healthy_v1(&state)?;
        let metadata = state
            .index
            .get(&digest)
            .ok_or(PrivateSettlementSidecarStoreErrorV1::Unavailable)?
            .clone();
        if authoritative_height < metadata.lifecycle_height
            || authoritative_height > metadata.expiry_height
            || !matches!(
                metadata.lifecycle,
                PrivateSettlementSidecarLifecycleV1::Collecting
                    | PrivateSettlementSidecarLifecycleV1::Audited
            )
        {
            return Err(PrivateSettlementSidecarStoreErrorV1::InvalidTransition);
        }
        let mut durable = self.read_record_v1(digest)?;
        validate_private_settlement_audit_approvals_v1(
            &approvals,
            &durable.sidecar.policy,
            &durable.sidecar.payload,
            authoritative_height,
        )
        .map_err(|_| PrivateSettlementSidecarStoreErrorV1::InvalidTransition)?;
        private_settlement_approvals_digest_v1(&approvals).map_err(map_state_evidence_error_v1)?;
        if durable.lifecycle == PrivateSettlementSidecarLifecycleV1::Audited {
            return if durable.audit_approvals == approvals {
                Ok(())
            } else {
                Err(PrivateSettlementSidecarStoreErrorV1::Conflict)
            };
        }
        durable.lifecycle = PrivateSettlementSidecarLifecycleV1::Audited;
        durable.lifecycle_height = authoritative_height;
        durable.audit_approvals = approvals;
        durable.audit_approval_validation_height = Some(authoritative_height);
        durable.validate()?;
        self.persist_lifecycle_record_v1(&mut state, digest, &metadata, &durable)
    }

    /// Durably stage one leg using a validator-minted complete-verification token.
    ///
    /// The operation atomically installs pool-head, nullifier, and output
    /// reservations in the durable record index before a Prepare vote may be
    /// issued. A raw lifecycle enum can never enter `Prepared`. It returns
    /// [`PrivateSettlementSidecarStoreErrorV1::Conflict`] while another
    /// staged ordinary leg, or a staged priced leg whose Prepare body has not
    /// expired at `authoritative_height`, holds one of those keys.
    pub(crate) fn stage_verified(
        &self,
        digest: Hash,
        verified: ValidatedPrivateSettlementLegV1,
        authoritative_height: u64,
    ) -> Result<(), PrivateSettlementSidecarStoreErrorV1> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Backend)?;
        ensure_healthy_v1(&state)?;
        let metadata = state
            .index
            .get(&digest)
            .ok_or(PrivateSettlementSidecarStoreErrorV1::Unavailable)?
            .clone();
        if !matches!(
            metadata.lifecycle,
            PrivateSettlementSidecarLifecycleV1::Audited
                | PrivateSettlementSidecarLifecycleV1::Prepared
                | PrivateSettlementSidecarLifecycleV1::CommitCertified
        ) || authoritative_height < metadata.lifecycle_height
            || authoritative_height > metadata.expiry_height
            || verified.verified_at_height() > authoritative_height
        {
            return Err(PrivateSettlementSidecarStoreErrorV1::InvalidTransition);
        }
        let mut durable = self.read_record_v1(digest)?;
        let availability = durable_availability_evidence_for_wire_v1(&durable.sidecar)?;
        verified
            .validate_against_payload(
                &durable.sidecar.manifest,
                &durable.sidecar.payload,
                availability.evidence_digest(),
            )
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::InvalidTransition)?;
        verified
            .validate_against_approvals(&durable.audit_approvals)
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::InvalidTransition)?;
        if matches!(
            metadata.lifecycle,
            PrivateSettlementSidecarLifecycleV1::Prepared
                | PrivateSettlementSidecarLifecycleV1::CommitCertified
        ) {
            let existing = durable
                .verified_leg
                .as_ref()
                .ok_or(PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
            return if existing
                .same_transition_as(&verified)
                .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)?
            {
                Ok(())
            } else {
                Err(PrivateSettlementSidecarStoreErrorV1::Conflict)
            };
        }
        // Both families reserve the same nullifiers and output commitments.
        // Sharing a retained anchor never conflicts. A store without staged
        // priced legs answers at once.
        if state
            .priced
            .holds_any_live_v1(&verified, authoritative_height)
        {
            return Err(PrivateSettlementSidecarStoreErrorV1::Conflict);
        }
        durable.lifecycle = PrivateSettlementSidecarLifecycleV1::Prepared;
        durable.lifecycle_height = authoritative_height;
        durable.lifecycle_evidence_digest = Some(verified.verification_digest());
        durable.verified_leg = Some(verified);
        durable.validate()?;
        self.persist_lifecycle_record_v1(&mut state, digest, &metadata, &durable)?;
        #[cfg(any(test, feature = "test-network-private-settlement-evidence"))]
        super::process_cut::after(
            super::process_cut::Boundary::StagedDelta,
            &durable.sidecar.manifest.bundle_id,
        );
        Ok(())
    }

    /// Confirm that a phase request names the exact locally retained manifest
    /// and return its validator index and retained authority record.
    pub(super) fn validate_phase_manifest(
        &self,
        digest: Hash,
        validator: &PeerId,
        manifest: &AtomicPrivateSettlementV1,
        authoritative_height: u64,
    ) -> Result<(u8, PrivateSettlementCommitteeAuthorityV1), PrivateSettlementSidecarStoreErrorV1>
    {
        let state = self
            .state
            .lock()
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Backend)?;
        ensure_healthy_v1(&state)?;
        let metadata = state
            .index
            .get(&digest)
            .ok_or(PrivateSettlementSidecarStoreErrorV1::Unavailable)?;
        if authoritative_height < metadata.lifecycle_height
            || authoritative_height > metadata.expiry_height
        {
            return Err(PrivateSettlementSidecarStoreErrorV1::Unavailable);
        }
        let durable = self.read_record_v1(digest)?;
        let validator_index = durable
            .sidecar
            .phase_member_index_v1(digest, validator, manifest)?;
        Ok((validator_index, durable.sidecar.authority))
    }

    /// Build the sole Commit body admissible for one locally prepared leg.
    ///
    /// This is a read-only operation. It requires the exact complete all-Prepare
    /// barrier, the exact local staged transition, and a quorum-equivalent
    /// locally durable Prepare QC before returning a body that the node
    /// capability may sign.
    pub(super) fn commit_phase_body(
        &self,
        digest: Hash,
        validator: &PeerId,
        barrier: &PrivateSettlementPrepareBarrierV1,
        authoritative_height: u64,
    ) -> Result<PrivateSettlementPhaseBodyV1, PrivateSettlementSidecarStoreErrorV1> {
        validate_private_settlement_prepare_barrier_v1(barrier)
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::InvalidTransition)?;
        let state = self
            .state
            .lock()
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Backend)?;
        ensure_healthy_v1(&state)?;
        let metadata = state
            .index
            .get(&digest)
            .ok_or(PrivateSettlementSidecarStoreErrorV1::Unavailable)?;
        if !matches!(
            metadata.lifecycle,
            PrivateSettlementSidecarLifecycleV1::Prepared
                | PrivateSettlementSidecarLifecycleV1::CommitCertified
        ) || authoritative_height < metadata.lifecycle_height
            || authoritative_height > metadata.expiry_height
        {
            return Err(PrivateSettlementSidecarStoreErrorV1::InvalidTransition);
        }
        let durable = self.read_record_v1(digest)?;
        if !durable.sidecar.authority.validators.contains(validator)
            || durable.sidecar.manifest != barrier.manifest
        {
            return Err(PrivateSettlementSidecarStoreErrorV1::Unavailable);
        }
        let ordinal = usize::from(durable.sidecar.payload.statement.leg_ordinal);
        let manifest_leg = barrier
            .manifest
            .legs
            .get(ordinal)
            .ok_or(PrivateSettlementSidecarStoreErrorV1::InvalidTransition)?;
        let authority = barrier
            .authority_catalog
            .authority_for_leg(&barrier.manifest, ordinal)
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::InvalidTransition)?;
        let delta = barrier
            .deltas
            .get(ordinal)
            .ok_or(PrivateSettlementSidecarStoreErrorV1::InvalidTransition)?;
        let prepare = barrier
            .prepare_certificates
            .get(ordinal)
            .ok_or(PrivateSettlementSidecarStoreErrorV1::InvalidTransition)?;
        let staged = durable
            .verified_leg
            .as_ref()
            .ok_or(PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
        let durable_prepare_is_equivalent = durable
            .prepare_certificate
            .as_ref()
            .is_some_and(|existing| phase_certificates_are_quorum_equivalent_v1(existing, prepare));
        if manifest_leg.payload_digest != digest
            || authority != durable.sidecar.authority
            || delta != &durable.sidecar.payload.delta
            || staged.delta() != delta
            || !durable_prepare_is_equivalent
        {
            return Err(PrivateSettlementSidecarStoreErrorV1::InvalidTransition);
        }
        private_settlement_phase_body_v1(
            &barrier.manifest,
            delta,
            &authority,
            PrivateSettlementPhaseV1::Commit,
            barrier.prepared_bundle_digest,
        )
        .map_err(|_| PrivateSettlementSidecarStoreErrorV1::InvalidTransition)
    }

    /// Persist the local Prepare QC after the verified delta is already locked.
    ///
    /// A quorum-equivalent retry remains idempotent after the same record
    /// advances to `CommitCertified`; it never rewinds the lifecycle or
    /// rewrites the journal. Different signer subsets over the exact same body
    /// are equivalent because the prepared-bundle digest normalizes their
    /// aggregate encoding.
    pub(crate) fn record_prepare_certificate(
        &self,
        digest: Hash,
        certificate: PrivateSettlementPhaseCertificateV1,
        authoritative_height: u64,
    ) -> Result<(), PrivateSettlementSidecarStoreErrorV1> {
        self.record_phase_certificate_v1(
            digest,
            certificate,
            PrivateSettlementPhaseV1::Prepare,
            private_settlement_reserved_prepared_bundle_digest_v1(),
            authoritative_height,
        )
    }

    /// Persist the local Commit QC and enter `CommitCertified`.
    pub(crate) fn record_commit_certificate(
        &self,
        digest: Hash,
        certificate: PrivateSettlementPhaseCertificateV1,
        prepared_bundle_digest: Hash,
        authoritative_height: u64,
    ) -> Result<(), PrivateSettlementSidecarStoreErrorV1> {
        self.record_phase_certificate_v1(
            digest,
            certificate,
            PrivateSettlementPhaseV1::Commit,
            prepared_bundle_digest,
            authoritative_height,
        )
    }

    fn record_phase_certificate_v1(
        &self,
        digest: Hash,
        certificate: PrivateSettlementPhaseCertificateV1,
        phase: PrivateSettlementPhaseV1,
        prepared_bundle_digest: Hash,
        authoritative_height: u64,
    ) -> Result<(), PrivateSettlementSidecarStoreErrorV1> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Backend)?;
        ensure_healthy_v1(&state)?;
        let metadata = state
            .index
            .get(&digest)
            .ok_or(PrivateSettlementSidecarStoreErrorV1::Unavailable)?
            .clone();
        let lifecycle_accepts_phase = match phase {
            PrivateSettlementPhaseV1::Prepare => matches!(
                metadata.lifecycle,
                PrivateSettlementSidecarLifecycleV1::Prepared
                    | PrivateSettlementSidecarLifecycleV1::CommitCertified
            ),
            PrivateSettlementPhaseV1::Commit => matches!(
                metadata.lifecycle,
                PrivateSettlementSidecarLifecycleV1::Prepared
                    | PrivateSettlementSidecarLifecycleV1::CommitCertified
            ),
        };
        if !lifecycle_accepts_phase
            || authoritative_height < metadata.lifecycle_height
            || authoritative_height > metadata.expiry_height
        {
            return Err(PrivateSettlementSidecarStoreErrorV1::InvalidTransition);
        }
        let mut durable = self.read_record_v1(digest)?;
        if phase == PrivateSettlementPhaseV1::Commit && durable.prepare_certificate.is_none() {
            return Err(PrivateSettlementSidecarStoreErrorV1::InvalidTransition);
        }
        let expected = private_settlement_phase_body_v1(
            &durable.sidecar.manifest,
            &durable.sidecar.payload.delta,
            &durable.sidecar.authority,
            phase,
            prepared_bundle_digest,
        )
        .map_err(|_| PrivateSettlementSidecarStoreErrorV1::InvalidTransition)?;
        if certificate.body != expected {
            return Err(PrivateSettlementSidecarStoreErrorV1::InvalidTransition);
        }
        verify_private_settlement_phase_certificate_v1(
            &certificate,
            durable.sidecar.payload.statement.leg_ordinal,
            &durable.sidecar.authority,
        )
        .map_err(|_| PrivateSettlementSidecarStoreErrorV1::InvalidTransition)?;

        let slot = match phase {
            PrivateSettlementPhaseV1::Prepare => &mut durable.prepare_certificate,
            PrivateSettlementPhaseV1::Commit => &mut durable.commit_certificate,
        };
        if let Some(existing) = slot.as_ref() {
            return if phase_certificates_are_quorum_equivalent_v1(existing, &certificate) {
                Ok(())
            } else {
                Err(PrivateSettlementSidecarStoreErrorV1::Conflict)
            };
        }
        *slot = Some(certificate);
        durable.lifecycle_height = authoritative_height;
        if phase == PrivateSettlementPhaseV1::Commit {
            durable.lifecycle = PrivateSettlementSidecarLifecycleV1::CommitCertified;
        }
        durable.validate()?;
        self.persist_lifecycle_record_v1(&mut state, digest, &metadata, &durable)?;
        #[cfg(any(test, feature = "test-network-private-settlement-evidence"))]
        super::process_cut::after(
            match phase {
                PrivateSettlementPhaseV1::Prepare => super::process_cut::Boundary::PrepareQc,
                PrivateSettlementPhaseV1::Commit => super::process_cut::Boundary::CommitQc,
            },
            &durable.sidecar.manifest.bundle_id,
        );
        Ok(())
    }

    /// Reconcile one local record against an immutable global terminal snapshot.
    ///
    /// An exact receipt has precedence over height expiry. Conflicting receipt
    /// and abort rows fail closed. With neither row present, expiry is admitted
    /// only after the manifest height has passed. Every terminal transition is
    /// persisted and fsynced before its inventory slot is vacated and the
    /// in-memory reservations are released.
    ///
    /// # Errors
    ///
    /// Returns a redacted substitution, transition, corruption, or backend
    /// error. With neither row present, a height below the record's local
    /// lifecycle height is an invalid transition.
    pub fn reconcile_terminal_state(
        &self,
        digest: Hash,
        receipt: Option<&PrivateSettlementReceiptV1>,
        abort: Option<&PrivateSettlementAbortReceiptV1>,
        authoritative_height: u64,
    ) -> Result<PrivateSettlementReconciliationOutcomeV1, PrivateSettlementSidecarStoreErrorV1>
    {
        match self.reconcile_terminal_observation_v1(
            digest,
            receipt,
            abort,
            authoritative_height,
        )? {
            PrivateSettlementReconciliationOutcomeV1::StaleObservation => {
                Err(PrivateSettlementSidecarStoreErrorV1::InvalidTransition)
            }
            outcome => Ok(outcome),
        }
    }

    /// [`Self::reconcile_terminal_state`], except that an observation below
    /// the record's local lifecycle height with neither row present is
    /// reported as [`PrivateSettlementReconciliationOutcomeV1::StaleObservation`].
    fn reconcile_terminal_observation_v1(
        &self,
        digest: Hash,
        receipt: Option<&PrivateSettlementReceiptV1>,
        abort: Option<&PrivateSettlementAbortReceiptV1>,
        authoritative_height: u64,
    ) -> Result<PrivateSettlementReconciliationOutcomeV1, PrivateSettlementSidecarStoreErrorV1>
    {
        match (receipt, abort) {
            (Some(_), Some(_)) => Err(PrivateSettlementSidecarStoreErrorV1::Conflict),
            (Some(receipt), None) => {
                if receipt.finalized_height > authoritative_height {
                    return Err(PrivateSettlementSidecarStoreErrorV1::InvalidTransition);
                }
                self.finalize_with_receipt(digest, receipt)?;
                Ok(PrivateSettlementReconciliationOutcomeV1::Finalized)
            }
            (None, Some(abort)) => {
                if abort.finalized_height > authoritative_height {
                    return Err(PrivateSettlementSidecarStoreErrorV1::InvalidTransition);
                }
                self.abort_with_receipt(digest, abort)?;
                Ok(match abort.reason {
                    PrivateSettlementAbortReasonV1::Expired => {
                        PrivateSettlementReconciliationOutcomeV1::Expired
                    }
                    PrivateSettlementAbortReasonV1::ParticipantRejected
                    | PrivateSettlementAbortReasonV1::AuditUnavailable
                    | PrivateSettlementAbortReasonV1::SidecarUnavailable => {
                        PrivateSettlementReconciliationOutcomeV1::Aborted
                    }
                })
            }
            (None, None) => self.expire_at_authoritative_height(digest, authoritative_height),
        }
    }

    /// Reconcile one record against the committed terminal rows of its bundle.
    ///
    /// Committed rows are found by bundle identifier, which does not bind the
    /// final manifest: this validator can hold another valid final manifest of
    /// the same intent (for example one carrying a different availability
    /// certificate for some leg) while the network finalizes or aborts the
    /// selected one. A row naming another manifest is no evidence about this
    /// record, so it is set aside and the record keeps its own custody rules:
    /// local expiry after its manifest height, then its signed retention. A
    /// row naming this record's exact manifest goes to
    /// [`Self::reconcile_terminal_state`], which still fails closed on every
    /// other inconsistency. A receipt and an abort for the same bundle are
    /// refused before either is set aside: committed state never holds both,
    /// whichever manifests they name.
    ///
    /// An observation taken before a writer advanced the record (an audit
    /// approval or certificate recorded from a newer committed view) returns
    /// [`PrivateSettlementReconciliationOutcomeV1::StaleObservation`] and
    /// writes nothing, so an ordinary block between the caller's snapshot and
    /// this call does not fail reconciliation.
    ///
    /// # Errors
    ///
    /// As [`Self::reconcile_terminal_state`], plus conflict for a receipt and
    /// an abort together, unavailable for an unknown record and corruption for
    /// an unreadable one. For a provisional record, a receipt of another
    /// bundle or one that does not verify is an invalid transition and
    /// records nothing.
    pub fn reconcile_committed_state_v1(
        &self,
        digest: Hash,
        receipt: Option<&PrivateSettlementReceiptV1>,
        abort: Option<&PrivateSettlementAbortReceiptV1>,
        authoritative_height: u64,
    ) -> Result<PrivateSettlementReconciliationOutcomeV1, PrivateSettlementSidecarStoreErrorV1>
    {
        if receipt.is_some() && abort.is_some() {
            return Err(PrivateSettlementSidecarStoreErrorV1::Conflict);
        }
        if let Some(outcome) =
            self.reconcile_provisional_receipt_v1(digest, receipt, authoritative_height)?
        {
            return Ok(outcome);
        }
        let (receipt, abort) = if receipt.is_none() && abort.is_none() {
            (None, None)
        } else {
            // The index holds the manifest digests, so a row naming another
            // manifest is set aside without reading the record.
            let metadata = self.indexed_record_v1(digest)?;
            let receipt = match receipt {
                None => None,
                Some(receipt) => {
                    let named = receipt
                        .manifest
                        .manifest_digest()
                        .map_err(|_| PrivateSettlementSidecarStoreErrorV1::InvalidTransition)?;
                    if named == metadata.manifest_digest {
                        Some(receipt)
                    } else {
                        // Another valid final manifest can still have
                        // finalized this leg's exact payload under another
                        // availability certificate; that ends the charge.
                        self.release_certified_charge_v1(
                            digest,
                            &metadata,
                            receipt,
                            authoritative_height,
                        )?;
                        None
                    }
                }
            };
            (
                receipt,
                abort.filter(|abort| abort.manifest_digest == metadata.manifest_digest),
            )
        };
        self.reconcile_terminal_observation_v1(digest, receipt, abort, authoritative_height)
    }

    /// Reconcile an unpromoted provisional record against its bundle's
    /// committed receipt.
    ///
    /// A validator that signed an availability share but missed promotion
    /// keeps only the provisional record. A receipt that binds its exact
    /// material shows that the bundle settled with this leg, so the record is
    /// no failed attempt: the receipt's digest is written into the record as
    /// an accounting-only marker that ends the sponsor charge. The record
    /// keeps its bytes and its signed retention, and reopening rebuilds the
    /// release from the marker.
    ///
    /// A verified receipt that finalized other material for the bundle sets
    /// the record aside: one committed receipt resolves a bundle for good, so
    /// later pages skip the record and a repeated observation of that receipt
    /// reads nothing. When the receipt's projected manifest differs from the
    /// indexed one, which includes every receipt naming another payload on
    /// any leg, this is decided without reading the record. A set-aside
    /// record keeps its charge, bytes and retention, as do records with an
    /// abort, an expiry or no row.
    ///
    /// Returns `None` when `digest` names no provisional record here, so the
    /// caller reconciles a certified record instead.
    fn reconcile_provisional_receipt_v1(
        &self,
        digest: Hash,
        receipt: Option<&PrivateSettlementReceiptV1>,
        authoritative_height: u64,
    ) -> Result<
        Option<PrivateSettlementReconciliationOutcomeV1>,
        PrivateSettlementSidecarStoreErrorV1,
    > {
        let metadata = {
            let state = self
                .state
                .lock()
                .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Backend)?;
            ensure_healthy_v1(&state)?;
            let Some(metadata) = state.provisional_index.get(&digest).cloned() else {
                return Ok(None);
            };
            metadata
        };
        let Some(receipt) = receipt else {
            return Ok(Some(PrivateSettlementReconciliationOutcomeV1::Pending));
        };
        if receipt.finalized_height > authoritative_height
            || receipt.manifest.bundle_id != metadata.bundle_id
        {
            return Err(PrivateSettlementSidecarStoreErrorV1::InvalidTransition);
        }
        let receipt_digest = private_settlement_receipt_digest_v1(receipt)?;
        if let Some(outcome) = metadata.recorded_receipt_outcome(receipt_digest) {
            return outcome.map(Some);
        }
        let may_bind = projected_manifest_digest_v1(&receipt.manifest)
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::InvalidTransition)?
            == metadata.manifest_digest;
        // Verified outside the store lock; the classification below is
        // recorded only for a receipt that verifies.
        verify_private_settlement_receipt_v1(receipt)
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::InvalidTransition)?;
        let mut state = self
            .state
            .lock()
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Backend)?;
        ensure_healthy_v1(&state)?;
        // Promotion may have replaced the record, or another pass recorded
        // this receipt, while it verified.
        let Some(metadata) = state.provisional_index.get(&digest).cloned() else {
            return Ok(None);
        };
        if let Some(outcome) = metadata.recorded_receipt_outcome(receipt_digest) {
            return outcome.map(Some);
        }
        // Only a receipt whose projection matches can bind this material; the
        // record is read for the remaining checks and the marker write.
        let binding = if may_bind {
            let durable = self.read_provisional_record_v1(digest)?;
            receipt_binds_provisional_v1(receipt, &durable).then_some(durable)
        } else {
            None
        };
        let Some(mut durable) = binding else {
            state
                .provisional_index
                .get_mut(&digest)
                .ok_or(PrivateSettlementSidecarStoreErrorV1::Corrupt)?
                .set_aside_by = Some(receipt_digest);
            return Ok(Some(PrivateSettlementReconciliationOutcomeV1::Pending));
        };
        durable.sponsor_charge_release = Some(receipt_digest);
        durable.validate()?;
        let encoded = norito::encode_canonical(&durable)
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
        let encoded_len = u64::try_from(encoded.len())
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::CapacityExceeded)?;
        // The marker grows the record by one digest, within the growth
        // reserve the live record already holds.
        if encoded_len > PRIVATE_SETTLEMENT_SIDECAR_MAX_RECORD_BYTES_V1 {
            return Err(PrivateSettlementSidecarStoreErrorV1::CapacityExceeded);
        }
        let next_total = state
            .canonical_bytes
            .checked_sub(metadata.canonical_bytes)
            .and_then(|bytes| bytes.checked_add(encoded_len))
            .ok_or(PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
        if let Err(failure) =
            self.persist_named_record_v1(&provisional_file_name_v1(digest), &encoded, true)
        {
            state.poisoned = failure.may_have_committed;
            return Err(PrivateSettlementSidecarStoreErrorV1::Backend);
        }
        // Rebuild this record's accounting exactly as reopening would.
        if remove_provisional_index_v1(&mut state, digest, &metadata)
            .and_then(|()| insert_provisional_index_v1(&mut state, &durable, encoded_len))
            .is_err()
        {
            state.poisoned = true;
            return Err(PrivateSettlementSidecarStoreErrorV1::Corrupt);
        }
        state.canonical_bytes = next_total;
        Ok(Some(PrivateSettlementReconciliationOutcomeV1::Finalized))
    }

    /// End a certified record's sponsor charge on a committed receipt that
    /// finalized its exact leg under another valid final manifest.
    ///
    /// Final manifests of one bundle can differ in which valid quorum
    /// certified a leg's availability body. A verified receipt with this
    /// record's projected manifest, leg delta and committee authority
    /// finalized this leg's exact payload, so the record is no failed attempt
    /// even though the receipt names another certificate: the receipt's
    /// digest is written into the record as its release marker. The marker
    /// is accounting-only: the lifecycle is unchanged, so the record still
    /// expires after its manifest height, and it keeps its bytes and signed
    /// retention. The match is by payload, which the projected manifest
    /// commits; the receipt does not carry the winning availability body, so
    /// its retention height is not compared, and the record keeps its own.
    ///
    /// A record that is already released, Prepare-certified or finalized has
    /// no charge to end, and a receipt with another projection finalized
    /// other material; neither reads the record. A projection that matches
    /// while the delta or authority does not leaves the charge in place.
    fn release_certified_charge_v1(
        &self,
        digest: Hash,
        metadata: &IndexedPrivateSettlementSidecarV1,
        receipt: &PrivateSettlementReceiptV1,
        authoritative_height: u64,
    ) -> Result<(), PrivateSettlementSidecarStoreErrorV1> {
        if !metadata.unbound()
            || projected_manifest_digest_v1(&receipt.manifest)
                .map_err(|_| PrivateSettlementSidecarStoreErrorV1::InvalidTransition)?
                != metadata.projected_manifest_digest
        {
            return Ok(());
        }
        if receipt.finalized_height > authoritative_height {
            return Err(PrivateSettlementSidecarStoreErrorV1::InvalidTransition);
        }
        verify_private_settlement_receipt_v1(receipt)
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::InvalidTransition)?;
        let receipt_digest = private_settlement_receipt_digest_v1(receipt)?;
        let mut state = self
            .state
            .lock()
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Backend)?;
        ensure_healthy_v1(&state)?;
        // Another writer may have advanced the record while the receipt
        // verified.
        let metadata = state
            .index
            .get(&digest)
            .cloned()
            .ok_or(PrivateSettlementSidecarStoreErrorV1::Unavailable)?;
        if !metadata.unbound() {
            return Ok(());
        }
        let mut durable = self.read_record_v1(digest)?;
        let ordinal = usize::from(durable.sidecar.payload.statement.leg_ordinal);
        let binds = receipt
            .legs
            .get(ordinal)
            .is_some_and(|leg| leg.delta == durable.sidecar.payload.delta)
            && receipt
                .authority_catalog
                .authority_for_leg(&receipt.manifest, ordinal)
                .is_ok_and(|authority| authority == durable.sidecar.authority);
        if !binds {
            return Ok(());
        }
        durable.sponsor_charge_release = Some(receipt_digest);
        durable.validate()?;
        self.persist_lifecycle_record_v1(&mut state, digest, &metadata, &durable)
    }

    /// Index metadata of one certified record, read without touching its file.
    fn indexed_record_v1(
        &self,
        digest: Hash,
    ) -> Result<IndexedPrivateSettlementSidecarV1, PrivateSettlementSidecarStoreErrorV1> {
        let state = self
            .state
            .lock()
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Backend)?;
        ensure_healthy_v1(&state)?;
        state
            .index
            .get(&digest)
            .cloned()
            .ok_or(PrivateSettlementSidecarStoreErrorV1::Unavailable)
    }

    /// Persist a cryptographically complete global receipt and release locks.
    pub(crate) fn finalize_with_receipt(
        &self,
        digest: Hash,
        receipt: &PrivateSettlementReceiptV1,
    ) -> Result<(), PrivateSettlementSidecarStoreErrorV1> {
        verify_private_settlement_receipt_v1(receipt)
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::InvalidTransition)?;
        let receipt_digest = private_settlement_receipt_digest_v1(receipt)?;
        let mut state = self
            .state
            .lock()
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Backend)?;
        ensure_healthy_v1(&state)?;
        let metadata = state
            .index
            .get(&digest)
            .ok_or(PrivateSettlementSidecarStoreErrorV1::Unavailable)?
            .clone();
        if metadata.lifecycle == PrivateSettlementSidecarLifecycleV1::Finalized {
            let durable = self.read_record_v1(digest)?;
            return if durable.terminal_evidence_digest == Some(receipt_digest) {
                Ok(())
            } else {
                Err(PrivateSettlementSidecarStoreErrorV1::Conflict)
            };
        }
        if metadata.lifecycle.is_terminal() || receipt.finalized_height > metadata.expiry_height {
            return Err(PrivateSettlementSidecarStoreErrorV1::InvalidTransition);
        }
        let mut durable = self.read_record_v1(digest)?;
        let ordinal = usize::from(durable.sidecar.payload.statement.leg_ordinal);
        let receipt_leg = receipt
            .legs
            .get(ordinal)
            .ok_or(PrivateSettlementSidecarStoreErrorV1::InvalidTransition)?;
        let receipt_authority = receipt
            .authority_catalog
            .authority_for_leg(&receipt.manifest, ordinal)
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::InvalidTransition)?;
        if receipt.manifest != durable.sidecar.manifest
            || receipt_authority != durable.sidecar.authority
            || receipt_leg.delta != durable.sidecar.payload.delta
            || durable.prepare_certificate.as_ref().is_some_and(|prepare| {
                !phase_certificates_are_quorum_equivalent_v1(prepare, &receipt_leg.prepare)
            })
            || durable.commit_certificate.as_ref().is_some_and(|commit| {
                !phase_certificates_are_quorum_equivalent_v1(commit, &receipt_leg.commit)
            })
        {
            return Err(PrivateSettlementSidecarStoreErrorV1::InvalidTransition);
        }
        // A recorded release names the bundle's one committed receipt.
        if durable
            .sponsor_charge_release
            .is_some_and(|released| released != receipt_digest)
        {
            return Err(PrivateSettlementSidecarStoreErrorV1::Conflict);
        }
        durable.lifecycle = PrivateSettlementSidecarLifecycleV1::Finalized;
        durable.lifecycle_height = metadata.lifecycle_height.max(receipt.finalized_height);
        durable.terminal_evidence_digest = Some(receipt_digest);
        durable.validate()?;
        self.persist_lifecycle_record_v1(&mut state, digest, &metadata, &durable)?;
        #[cfg(any(test, feature = "test-network-private-settlement-evidence"))]
        super::process_cut::after(
            super::process_cut::Boundary::Receipt,
            &durable.sidecar.manifest.bundle_id,
        );
        Ok(())
    }

    fn abort_with_receipt(
        &self,
        digest: Hash,
        abort: &PrivateSettlementAbortReceiptV1,
    ) -> Result<(), PrivateSettlementSidecarStoreErrorV1> {
        abort
            .validate()
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::InvalidTransition)?;
        let abort_digest = private_settlement_abort_receipt_digest_v1(abort)?;
        let mut state = self
            .state
            .lock()
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Backend)?;
        ensure_healthy_v1(&state)?;
        let metadata = state
            .index
            .get(&digest)
            .ok_or(PrivateSettlementSidecarStoreErrorV1::Unavailable)?
            .clone();
        let mut durable = self.read_record_v1(digest)?;
        let manifest = &durable.sidecar.manifest;
        let expected_manifest_digest = manifest
            .manifest_digest()
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
        let expired = abort.finalized_height > manifest.expiry_height;
        let target = if expired {
            PrivateSettlementSidecarLifecycleV1::Expired
        } else {
            PrivateSettlementSidecarLifecycleV1::Aborted
        };
        if abort.network_id != manifest.network_id
            || abort.bundle_id != manifest.bundle_id
            || abort.manifest_digest != expected_manifest_digest
            || abort.finalized_height < manifest.authority_context_height
            || expired != (abort.reason == PrivateSettlementAbortReasonV1::Expired)
        {
            return Err(PrivateSettlementSidecarStoreErrorV1::InvalidTransition);
        }
        if metadata.lifecycle.is_terminal() {
            if metadata.lifecycle == target
                && durable.terminal_evidence_digest == Some(abort_digest)
            {
                return Ok(());
            }
            if metadata.lifecycle == PrivateSettlementSidecarLifecycleV1::Expired
                && target == PrivateSettlementSidecarLifecycleV1::Expired
            {
                let local_expiry_digest = private_settlement_local_expiry_digest_v1(
                    digest,
                    manifest,
                    metadata.lifecycle_height,
                )?;
                if durable.terminal_evidence_digest == Some(local_expiry_digest) {
                    durable.lifecycle_height =
                        metadata.lifecycle_height.max(abort.finalized_height);
                    durable.terminal_evidence_digest = Some(abort_digest);
                    durable.validate()?;
                    return self
                        .persist_lifecycle_record_v1(&mut state, digest, &metadata, &durable);
                }
            }
            return Err(PrivateSettlementSidecarStoreErrorV1::Conflict);
        }
        if !metadata.lifecycle.permits(target) {
            return Err(PrivateSettlementSidecarStoreErrorV1::InvalidTransition);
        }
        durable.lifecycle = target;
        durable.lifecycle_height = metadata.lifecycle_height.max(abort.finalized_height);
        durable.terminal_evidence_digest = Some(abort_digest);
        durable.validate()?;
        self.persist_lifecycle_record_v1(&mut state, digest, &metadata, &durable)
    }

    /// Expire a record locally once `authoritative_height` passes its manifest
    /// expiry: `Expired`, `Pending` before that, or `StaleObservation` for a
    /// height below the record's local lifecycle height, writing nothing.
    fn expire_at_authoritative_height(
        &self,
        digest: Hash,
        authoritative_height: u64,
    ) -> Result<PrivateSettlementReconciliationOutcomeV1, PrivateSettlementSidecarStoreErrorV1>
    {
        let mut state = self
            .state
            .lock()
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Backend)?;
        ensure_healthy_v1(&state)?;
        let metadata = state
            .index
            .get(&digest)
            .ok_or(PrivateSettlementSidecarStoreErrorV1::Unavailable)?
            .clone();
        if authoritative_height < metadata.lifecycle_height {
            return Ok(PrivateSettlementReconciliationOutcomeV1::StaleObservation);
        }
        if authoritative_height <= metadata.expiry_height {
            return Ok(PrivateSettlementReconciliationOutcomeV1::Pending);
        }
        let mut durable = self.read_record_v1(digest)?;
        if metadata.lifecycle == PrivateSettlementSidecarLifecycleV1::Expired {
            let evidence = private_settlement_local_expiry_digest_v1(
                digest,
                &durable.sidecar.manifest,
                metadata.lifecycle_height,
            )?;
            return if durable.terminal_evidence_digest == Some(evidence) {
                Ok(PrivateSettlementReconciliationOutcomeV1::Expired)
            } else {
                Err(PrivateSettlementSidecarStoreErrorV1::Conflict)
            };
        }
        if metadata.lifecycle.is_terminal()
            || !metadata
                .lifecycle
                .permits(PrivateSettlementSidecarLifecycleV1::Expired)
        {
            return Err(PrivateSettlementSidecarStoreErrorV1::InvalidTransition);
        }
        let evidence = private_settlement_local_expiry_digest_v1(
            digest,
            &durable.sidecar.manifest,
            authoritative_height,
        )?;
        durable.lifecycle = PrivateSettlementSidecarLifecycleV1::Expired;
        durable.lifecycle_height = authoritative_height;
        durable.terminal_evidence_digest = Some(evidence);
        durable.validate()?;
        self.persist_lifecycle_record_v1(&mut state, digest, &metadata, &durable)?;
        Ok(PrivateSettlementReconciliationOutcomeV1::Expired)
    }

    /// Run one transition of the locked store as a single durable commit.
    ///
    /// A transition writes its inventory intent, its record and its acknowledgement in that
    /// order, so a power failure leaves a prefix of them, which reopening recovers. Nothing is
    /// signed or acknowledged before this returns, so only its end has to wait for the disk.
    /// If that last flush fails the durability of the whole transition is unknown and the
    /// store stays poisoned until it is reopened.
    fn commit_transition_v1<T>(
        state: &mut SidecarStoreStateV1,
        transition: impl FnOnce(
            &mut SidecarStoreStateV1,
        ) -> Result<T, PrivateSettlementSidecarStoreErrorV1>,
    ) -> Result<T, PrivateSettlementSidecarStoreErrorV1> {
        let mut flushed = true;
        let result = durable_commit(
            || transition(state),
            |_| {
                flushed = false;
                PrivateSettlementSidecarStoreErrorV1::Backend
            },
        );
        state.poisoned |= !flushed;
        result
    }

    fn persist_lifecycle_record_v1(
        &self,
        state: &mut SidecarStoreStateV1,
        digest: Hash,
        metadata: &IndexedPrivateSettlementSidecarV1,
        durable: &DurablePrivateSettlementSidecarV1,
    ) -> Result<(), PrivateSettlementSidecarStoreErrorV1> {
        Self::commit_transition_v1(state, |state| {
            self.write_lifecycle_record_v1(state, digest, metadata, durable)
        })
    }

    fn write_lifecycle_record_v1(
        &self,
        state: &mut SidecarStoreStateV1,
        digest: Hash,
        metadata: &IndexedPrivateSettlementSidecarV1,
        durable: &DurablePrivateSettlementSidecarV1,
    ) -> Result<(), PrivateSettlementSidecarStoreErrorV1> {
        let candidate_metadata = indexed_metadata_v1(durable, metadata.canonical_bytes)?;
        ensure_reservations_available_v1(state, digest, candidate_metadata.reservations.as_ref())?;
        let encoded = norito::encode_canonical(durable)
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
        let encoded_len = u64::try_from(encoded.len())
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::CapacityExceeded)?;
        // Admission reserved this record's lifecycle growth, so a certified
        // transition is never refused for store capacity. The record must
        // still be readable by `read_record_v1`.
        if encoded_len > PRIVATE_SETTLEMENT_SIDECAR_MAX_RECORD_BYTES_V1 {
            return Err(PrivateSettlementSidecarStoreErrorV1::CapacityExceeded);
        }
        let next_total = state
            .canonical_bytes
            .checked_sub(metadata.canonical_bytes)
            .and_then(|bytes| bytes.checked_add(encoded_len))
            .ok_or(PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
        if let Err(failure) = self.persist_record_v1(digest, &encoded, true) {
            state.poisoned = failure.may_have_committed;
            return Err(PrivateSettlementSidecarStoreErrorV1::Backend);
        }
        if !metadata.lifecycle.is_terminal() && durable.lifecycle.is_terminal() {
            // Both the terminal record and the slot release must survive before
            // the in-memory reservations can be used for another Prepare.
            state.poisoned = true;
            state
                .inventory
                .release(&self.inventory_directory, &self.staging, digest)?;
            validate_sidecar_writer_v1(&self.staging, &self.writer_lock)?;
            state.poisoned = false;
        }
        if update_index_v1(state, durable, encoded_len).is_err() {
            state.poisoned = true;
            return Err(PrivateSettlementSidecarStoreErrorV1::Corrupt);
        }
        state.canonical_bytes = next_total;
        Ok(())
    }

    /// Reclaim records whose signed retention height has passed.
    ///
    /// This validator signs an availability share only after the material is
    /// durable here, and the store does not record whether a share left the
    /// node, so every record is treated as covered by a retention commitment
    /// this validator signed. Certified collecting, audited, prepared, and
    /// commit-certified records are never pruned. Terminal certified records
    /// and unpromoted provisional records are removed only once the
    /// `retention_until_height` of their signed availability body passes,
    /// whatever their lifecycle or the manifest expiry. Priced legs are
    /// counted once each, including the staged record if present. Their
    /// common evidence is removed after the last retention promise ends.
    ///
    /// # Errors
    ///
    /// Returns a local corruption or backend error without silently dropping
    /// an in-flight record.
    pub fn prune(
        &self,
        authoritative_height: u64,
    ) -> Result<usize, PrivateSettlementSidecarStoreErrorV1> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Backend)?;
        ensure_healthy_v1(&state)?;
        Self::commit_transition_v1(&mut state, |state| {
            self.prune_locked_v1(state, authoritative_height)
        })
    }

    fn prune_locked_v1(
        &self,
        state: &mut SidecarStoreStateV1,
        authoritative_height: u64,
    ) -> Result<usize, PrivateSettlementSidecarStoreErrorV1> {
        let candidates = state
            .index
            .iter()
            .filter_map(|(digest, metadata)| {
                metadata
                    .reclaimable_at(authoritative_height)
                    .then_some(*digest)
            })
            .collect::<Vec<_>>();
        let mut removed = 0_usize;
        for digest in candidates {
            let metadata = state
                .index
                .get(&digest)
                .ok_or(PrivateSettlementSidecarStoreErrorV1::Corrupt)?
                .clone();
            match self.remove_record_v1(digest) {
                Ok(()) => {}
                Err(failure) if failure.may_have_committed => {
                    remove_index_v1(state, digest, &metadata)?;
                    state.poisoned = true;
                    return Err(PrivateSettlementSidecarStoreErrorV1::Backend);
                }
                Err(_) => return Err(PrivateSettlementSidecarStoreErrorV1::Backend),
            }
            remove_index_v1(state, digest, &metadata)?;
            removed = removed
                .checked_add(1)
                .ok_or(PrivateSettlementSidecarStoreErrorV1::Backend)?;
        }
        let provisional_candidates = state
            .provisional_index
            .iter()
            .filter_map(|(digest, metadata)| {
                (authoritative_height > metadata.retention_until_height).then_some(*digest)
            })
            .collect::<Vec<_>>();
        for digest in provisional_candidates {
            let metadata = state
                .provisional_index
                .get(&digest)
                .ok_or(PrivateSettlementSidecarStoreErrorV1::Corrupt)?
                .clone();
            match self.remove_provisional_record_v1(digest) {
                Ok(()) => {}
                Err(failure) if failure.may_have_committed => {
                    remove_provisional_index_v1(state, digest, &metadata)?;
                    state.poisoned = true;
                    return Err(PrivateSettlementSidecarStoreErrorV1::Backend);
                }
                Err(_) => return Err(PrivateSettlementSidecarStoreErrorV1::Backend),
            }
            remove_provisional_index_v1(state, digest, &metadata)?;
            removed = removed
                .checked_add(1)
                .ok_or(PrivateSettlementSidecarStoreErrorV1::Backend)?;
        }
        removed
            .checked_add(self.prune_priced_v1(state, authoritative_height)?)
            .ok_or(PrivateSettlementSidecarStoreErrorV1::Backend)
    }

    /// Count the obligations this store still holds at `authoritative_height`.
    ///
    /// A nonterminal certified record is unresolved whatever the height. A
    /// terminal certified record or a provisional record is retained until
    /// the height passes its signed retention; past it, the record is owed
    /// nothing and waits only for [`Self::prune`]. The count reads the index
    /// under the store lock and never opens a record. It does not consult
    /// whether committed policy admits new work.
    ///
    /// # Errors
    ///
    /// Returns a backend error for a poisoned lock or an unhealthy store.
    pub fn obligations_v1(
        &self,
        authoritative_height: u64,
    ) -> Result<PrivateSettlementSidecarObligationsV1, PrivateSettlementSidecarStoreErrorV1> {
        let state = self
            .state
            .lock()
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Backend)?;
        ensure_healthy_v1(&state)?;
        let mut obligations = PrivateSettlementSidecarObligationsV1::default();
        for metadata in state.index.values() {
            if metadata.live() {
                obligations.unresolved += 1;
            } else if authoritative_height <= metadata.retention_until_height {
                obligations.retained += 1;
            } else {
                continue;
            }
            obligations.note_retention(metadata.retention_until_height);
        }
        for metadata in state.provisional_index.values() {
            if authoritative_height <= metadata.retention_until_height {
                obligations.retained += 1;
                obligations.note_retention(metadata.retention_until_height);
            }
        }
        Ok(obligations)
    }

    fn read_record_v1(
        &self,
        digest: Hash,
    ) -> Result<DurablePrivateSettlementSidecarV1, PrivateSettlementSidecarStoreErrorV1> {
        validate_sidecar_writer_v1(&self.staging, &self.writer_lock)?;
        let bytes = read_private_journal_bytes_v1(
            &self.root,
            &sidecar_file_name_v1(digest),
            PRIVATE_SETTLEMENT_SIDECAR_MAX_RECORD_BYTES_V1,
        )?;
        let record = norito::decode_canonical::<DurablePrivateSettlementSidecarV1>(&bytes)
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
        record.validate()?;
        if record.payload_digest() != digest {
            return Err(PrivateSettlementSidecarStoreErrorV1::Corrupt);
        }
        validate_sidecar_writer_v1(&self.staging, &self.writer_lock)?;
        Ok(record)
    }

    fn read_provisional_record_v1(
        &self,
        digest: Hash,
    ) -> Result<DurablePrivateSettlementProvisionalSidecarV1, PrivateSettlementSidecarStoreErrorV1>
    {
        validate_sidecar_writer_v1(&self.staging, &self.writer_lock)?;
        let bytes = read_private_journal_bytes_v1(
            &self.root,
            &provisional_file_name_v1(digest),
            PRIVATE_SETTLEMENT_SIDECAR_MAX_RECORD_BYTES_V1,
        )?;
        let record =
            norito::decode_canonical::<DurablePrivateSettlementProvisionalSidecarV1>(&bytes)
                .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
        record.validate()?;
        if record.payload_digest() != digest {
            return Err(PrivateSettlementSidecarStoreErrorV1::Corrupt);
        }
        validate_sidecar_writer_v1(&self.staging, &self.writer_lock)?;
        Ok(record)
    }

    fn create_inventoried_record_v1(
        &self,
        state: &mut SidecarStoreStateV1,
        digest: Hash,
        bytes: &[u8],
    ) -> Result<(), PrivateSettlementSidecarStoreErrorV1> {
        Self::commit_transition_v1(state, |state| {
            validate_sidecar_writer_v1(&self.staging, &self.writer_lock)?;
            state.inventory.ensure_slot_available()?;
            // Any error after beginning an intent requires a fresh inventory scan.
            state.poisoned = true;
            let slot = state.inventory.begin_create(
                &self.root,
                &self.inventory_directory,
                &self.staging,
                digest,
            )?;
            self.persist_record_v1(digest, bytes, false)
                .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Backend)?;
            state
                .inventory
                .acknowledge(&self.inventory_directory, &self.staging, slot, digest)?;
            validate_sidecar_writer_v1(&self.staging, &self.writer_lock)?;
            state.poisoned = false;
            Ok(())
        })
    }

    fn persist_record_v1(
        &self,
        digest: Hash,
        bytes: &[u8],
        replacing: bool,
    ) -> Result<(), DurableSidecarMutationFailureV1> {
        let file_name = sidecar_file_name_v1(digest);
        self.persist_named_record_v1(&file_name, bytes, replacing)
    }

    fn persist_provisional_record_v1(
        &self,
        digest: Hash,
        bytes: &[u8],
    ) -> Result<(), DurableSidecarMutationFailureV1> {
        let file_name = provisional_file_name_v1(digest);
        self.persist_named_record_v1(&file_name, bytes, false)
    }

    fn persist_named_record_v1(
        &self,
        file_name: &str,
        bytes: &[u8],
        replacing: bool,
    ) -> Result<(), DurableSidecarMutationFailureV1> {
        validate_sidecar_writer_v1(&self.staging, &self.writer_lock)
            .map_err(|_| DurableSidecarMutationFailureV1::before())?;
        validate_sidecar_target_v1(&self.root, file_name, replacing)
            .map_err(|_| DurableSidecarMutationFailureV1::before())?;
        // The shared writer can fail after publication. Conservatively poison the
        // in-memory index on every writer error; restart admits only actual durable bytes.
        self.root
            .write_atomic_from_staging(
                &self.staging,
                file_name,
                bytes,
                if replacing {
                    PublishMode::Replace
                } else {
                    PublishMode::CreateNew
                },
            )
            .map_err(|_| DurableSidecarMutationFailureV1::after())?;
        validate_sidecar_writer_v1(&self.staging, &self.writer_lock)
            .map_err(|_| DurableSidecarMutationFailureV1::after())
    }

    fn remove_record_v1(&self, digest: Hash) -> Result<(), DurableSidecarMutationFailureV1> {
        self.remove_named_record_v1(&sidecar_file_name_v1(digest))
    }

    fn remove_provisional_record_v1(
        &self,
        digest: Hash,
    ) -> Result<(), DurableSidecarMutationFailureV1> {
        self.remove_named_record_v1(&provisional_file_name_v1(digest))
    }

    fn remove_named_record_v1(&self, name: &str) -> Result<(), DurableSidecarMutationFailureV1> {
        validate_sidecar_writer_v1(&self.staging, &self.writer_lock)
            .map_err(|_| DurableSidecarMutationFailureV1::before())?;
        validate_sidecar_target_v1(&self.root, name, true)
            .map_err(|_| DurableSidecarMutationFailureV1::before())?;
        if !self
            .root
            .remove_private(name)
            .map_err(|_| DurableSidecarMutationFailureV1::after())?
        {
            return Err(DurableSidecarMutationFailureV1::after());
        }
        validate_sidecar_writer_v1(&self.staging, &self.writer_lock)
            .map_err(|_| DurableSidecarMutationFailureV1::after())
    }
}

fn map_state_evidence_error_v1(
    _error: PrivateSettlementStateErrorV1,
) -> PrivateSettlementSidecarStoreErrorV1 {
    PrivateSettlementSidecarStoreErrorV1::Corrupt
}

fn private_settlement_receipt_digest_v1(
    receipt: &PrivateSettlementReceiptV1,
) -> Result<Hash, PrivateSettlementSidecarStoreErrorV1> {
    let encoded = norito::encode_canonical(receipt)
        .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
    let encoded_len =
        u64::try_from(encoded.len()).map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
    Ok(Hash::new_from_chunks(&[
        FINALIZED_RECEIPT_DIGEST_DOMAIN_V1,
        &encoded_len.to_le_bytes(),
        &encoded,
    ]))
}

fn private_settlement_abort_receipt_digest_v1(
    receipt: &PrivateSettlementAbortReceiptV1,
) -> Result<Hash, PrivateSettlementSidecarStoreErrorV1> {
    let encoded = norito::encode_canonical(receipt)
        .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
    let encoded_len =
        u64::try_from(encoded.len()).map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
    Ok(Hash::new_from_chunks(&[
        ABORT_RECEIPT_DIGEST_DOMAIN_V1,
        &encoded_len.to_le_bytes(),
        &encoded,
    ]))
}

fn private_settlement_local_expiry_digest_v1(
    payload_digest: Hash,
    manifest: &AtomicPrivateSettlementV1,
    observed_height: u64,
) -> Result<Hash, PrivateSettlementSidecarStoreErrorV1> {
    let manifest_digest = manifest
        .manifest_digest()
        .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
    Ok(Hash::new_from_chunks(&[
        LOCAL_EXPIRY_DIGEST_DOMAIN_V1,
        payload_digest.as_ref(),
        manifest.bundle_id.as_ref(),
        manifest_digest.as_ref(),
        &manifest.expiry_height.to_le_bytes(),
        &observed_height.to_le_bytes(),
    ]))
}

fn durable_availability_evidence_for_wire_v1(
    sidecar: &PrivateSettlementRestrictedSidecarWireV1,
) -> Result<PrivateSettlementDurableAvailabilityV1, PrivateSettlementSidecarStoreErrorV1> {
    let immutable = norito::encode_canonical(sidecar)
        .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
    let immutable_len = u64::try_from(immutable.len())
        .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
    let record_digest = Hash::new_from_chunks(&[
        b"iroha:nexus:private-settlement:persisted-sidecar:v1\0",
        &immutable_len.to_le_bytes(),
        &immutable,
    ]);
    let payload_bytes = u64::try_from(
        sidecar
            .payload
            .canonical_bytes_len()
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)?,
    )
    .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
    PrivateSettlementDurableAvailabilityV1::new(
        sidecar.payload.availability.body.payload_digest,
        record_digest,
        payload_bytes,
        sidecar.stored_at_height,
    )
    .map_err(map_state_evidence_error_v1)
}

#[derive(Clone, Copy, Debug)]
struct DurableSidecarMutationFailureV1 {
    may_have_committed: bool,
}

impl DurableSidecarMutationFailureV1 {
    const fn before() -> Self {
        Self {
            may_have_committed: false,
        }
    }

    const fn after() -> Self {
        Self {
            may_have_committed: true,
        }
    }
}

/// The `max_total_bytes` an empty store needs to admit `material` stored at
/// `stored_at_height`: the record's canonical frame, measured as the
/// provisional precheck measures it, plus the one growth reserve
/// [`admit_new_record_v1`] charges for it. Route tests use it to place a
/// store exactly one byte short of an upload's need.
///
/// # Panics
/// If the material has no canonical frame.
#[cfg(any(test, feature = "iroha-core-tests"))]
#[doc(hidden)]
pub fn private_settlement_empty_store_admission_bytes_for_tests_v1(
    material: &PrivateSettlementProvisionalLegMaterialV1,
    stored_at_height: u64,
) -> u64 {
    let candidate =
        DurablePrivateSettlementProvisionalSidecarV1::new(material.clone(), stored_at_height);
    u64::try_from(norito::canonical_frame_len(&candidate).expect("canonical provisional frame"))
        .expect("frame length fits u64")
        + PRIVATE_SETTLEMENT_SIDECAR_GROWTH_RESERVE_BYTES_V1
}

/// Upper bound on the canonical bytes added to a provisional record.
///
/// Promotion preserves the whole manifest, policy, committee, statement,
/// proof, delta and capsule. Certificate digests replace fixed-size digests.
/// The verified leg adds one copy of the delta. Every approval repeats a
/// fixed-width account commitment and one algorithm-specific signature.
/// Count the full framed sizes of those fields, even though the
/// nested encodings omit their headers. Each auditor can contribute once.
///
/// The remaining fixed geometry uses at most 2 KiB per approval (fewer
/// than 32 fixed fields including the route, each at most a digest plus
/// length framing). The other 64 KiB covers three compressed BLS signatures,
/// the phase bodies, evidence, outer framing and the verified leg including
/// its frontier (at most one 32-byte sibling per bit of a u64 tree size).
/// An ML-DSA-65 committee's certificates each carry three 3,309-byte
/// signatures instead of one 96-byte aggregate; four certificate slots of that
/// width are added for such a committee.
fn lifecycle_growth_bound_v1(
    material: &PrivateSettlementProvisionalLegMaterialV1,
) -> Result<u64, PrivateSettlementSidecarStoreErrorV1> {
    use PrivateSettlementSidecarStoreErrorV1::{CapacityExceeded, InvalidSidecar};

    let delta = norito::canonical_frame_len(&material.delta).map_err(|_| InvalidSidecar)?;
    let certificates = match material
        .committee_authority
        .suite()
        .map_err(|_| InvalidSidecar)?
    {
        PrivateSettlementCommitteeSuiteV1::BlsNormal => 0,
        PrivateSettlementCommitteeSuiteV1::MlDsa65 => {
            4 * usize::from(PRIVATE_SETTLEMENT_COMMITTEE_QUORUM_V1)
                * PRIVATE_SETTLEMENT_ML_DSA_65_SIGNATURE_BYTES_V1
        }
    };
    let mut growth = delta
        .checked_add(64 * 1024)
        .and_then(|size| size.checked_add(certificates))
        .ok_or(CapacityExceeded)?;
    for auditor in &material.audit_policy.body.auditors {
        let identity =
            norito::canonical_frame_len(&auditor.auditor_id).map_err(|_| InvalidSidecar)?;
        let algorithm = auditor
            .signing_key
            .try_algorithm()
            .map_err(|_| InvalidSidecar)?;
        // Measure the actual signature encoding. No approval is constructed
        // and no signature bytes from this calculation leave the store.
        let signature =
            iroha_crypto::Signature::from_bytes(&vec![0; algorithm.signature_payload_len()]);
        let signature = norito::canonical_frame_len(&signature).map_err(|_| InvalidSidecar)?;
        growth = growth
            .checked_add(2 * 1024)
            .and_then(|size| size.checked_add(identity))
            .and_then(|size| size.checked_add(signature))
            .ok_or(CapacityExceeded)?;
    }
    u64::try_from(growth).map_err(|_| CapacityExceeded)
}

/// Decide whether one new record of `encoded_len` bytes may enter the store.
///
/// This is the ordinary capacity gate; priced staging applies the same store
/// total through [`ensure_store_capacity_v1`]. It runs before a new record is
/// written and never on promotion or a lifecycle transition, so material that
/// a certificate depends on is never evicted or refused for capacity. It
/// charges the sponsor's unbound quota first, then the store's record count
/// and bytes.
fn admit_new_record_v1(
    state: &SidecarStoreStateV1,
    config: PrivateSettlementSidecarStoreConfigV1,
    sponsor: &AccountId,
    encoded_len: u64,
) -> Result<(), PrivateSettlementSidecarStoreErrorV1> {
    if encoded_len == 0 || encoded_len > PRIVATE_SETTLEMENT_SIDECAR_MAX_ADMITTED_RECORD_BYTES_V1 {
        return Err(PrivateSettlementSidecarStoreErrorV1::CapacityExceeded);
    }
    let this = SidecarUsageV1 {
        records: 1,
        bytes: encoded_len,
    };
    let pending_total = check_sponsor_capacity_v1(state, config, sponsor, this)?;
    // A new ordinary record is live until it is terminal, so it takes a
    // growth reserve of its own.
    ensure_store_capacity_v1(state, config, pending_total, this, 1)
}

/// Both priced and ordinary uploads spend the same unbound sponsor quota.
fn check_sponsor_capacity_v1(
    state: &SidecarStoreStateV1,
    config: PrivateSettlementSidecarStoreConfigV1,
    sponsor: &AccountId,
    this: SidecarUsageV1,
) -> Result<SidecarUsageV1, PrivateSettlementSidecarStoreErrorV1> {
    // Uploads admitted for proof verification but not yet written hold their
    // share of every bound, as if already stored.
    let mut pending_sponsor = state.priced.pending_for(sponsor)?;
    let mut pending_total = SidecarUsageV1::default();
    for pending in state.pending.values() {
        let usage = SidecarUsageV1 {
            records: 1,
            bytes: pending.canonical_bytes,
        };
        pending_total = pending_total
            .plus(usage)
            .ok_or(PrivateSettlementSidecarStoreErrorV1::CapacityExceeded)?;
        if pending.sponsor == *sponsor {
            pending_sponsor = pending_sponsor
                .plus(usage)
                .ok_or(PrivateSettlementSidecarStoreErrorV1::CapacityExceeded)?;
        }
    }
    let within_quota = state
        .accounting
        .unbound(sponsor)
        .plus(pending_sponsor)
        .and_then(|usage| usage.plus(this))
        .is_some_and(|usage| {
            usage.records <= config.max_unbound_records_per_sponsor
                && usage.bytes <= config.max_unbound_bytes_per_sponsor
        });
    if !within_quota {
        return Err(PrivateSettlementSidecarStoreErrorV1::SponsorQuotaExceeded);
    }
    Ok(pending_total)
}

/// The one store-wide capacity check of both custody paths: whether `added`
/// fits beside everything the store holds or has promised.
///
/// The store holds its ordinary records (provisional and indexed), the
/// uploads admitted for proof verification but not yet written
/// (`pending_total`, as if already stored) and every priced record under
/// `.priced`. Its bytes also carry one growth reserve for each live ordinary
/// record, each pending upload and each of the `added_live` new ordinary
/// records, so a certified lifecycle transition is never refused for
/// capacity. Priced admissions include their staged-record reserve in
/// `reserved_usage`. Callers run this under the store lock, before writing.
fn ensure_store_capacity_v1(
    state: &SidecarStoreStateV1,
    config: PrivateSettlementSidecarStoreConfigV1,
    pending_total: SidecarUsageV1,
    added: SidecarUsageV1,
    added_live: usize,
) -> Result<(), PrivateSettlementSidecarStoreErrorV1> {
    let priced = state.priced.reserved_usage()?;
    state
        .index
        .len()
        .checked_add(state.provisional_index.len())
        .and_then(|count| count.checked_add(pending_total.records))
        .and_then(|count| count.checked_add(priced.records))
        .and_then(|count| count.checked_add(added.records))
        .filter(|count| *count <= config.max_records)
        .ok_or(PrivateSettlementSidecarStoreErrorV1::CapacityExceeded)?;
    let reserve = state
        .accounting
        .live_records
        .checked_add(pending_total.records)
        .and_then(|live| live.checked_add(added_live))
        .and_then(|live| u64::try_from(live).ok())
        .and_then(|live| live.checked_mul(PRIVATE_SETTLEMENT_SIDECAR_GROWTH_RESERVE_BYTES_V1))
        .ok_or(PrivateSettlementSidecarStoreErrorV1::CapacityExceeded)?;
    state
        .canonical_bytes
        .checked_add(pending_total.bytes)
        .and_then(|bytes| bytes.checked_add(priced.bytes))
        .and_then(|bytes| bytes.checked_add(added.bytes))
        .and_then(|bytes| bytes.checked_add(reserve))
        .filter(|bytes| *bytes <= config.max_total_bytes)
        .ok_or(PrivateSettlementSidecarStoreErrorV1::CapacityExceeded)?;
    Ok(())
}

fn ensure_healthy_v1(
    state: &SidecarStoreStateV1,
) -> Result<(), PrivateSettlementSidecarStoreErrorV1> {
    if state.poisoned {
        Err(PrivateSettlementSidecarStoreErrorV1::Backend)
    } else {
        Ok(())
    }
}

fn same_restricted_material_v1(
    left: &PrivateSettlementRestrictedSidecarWireV1,
    right: &PrivateSettlementRestrictedSidecarWireV1,
) -> bool {
    left.manifest == right.manifest
        && left.policy == right.policy
        && left.authority == right.authority
        && left.payload == right.payload
}

fn final_matches_provisional_v1(
    final_sidecar: &PrivateSettlementRestrictedSidecarWireV1,
    provisional: &DurablePrivateSettlementProvisionalSidecarV1,
) -> bool {
    let material = &provisional.material;
    let mut projected_manifest = final_sidecar.manifest.clone();
    for leg in &mut projected_manifest.legs {
        leg.availability_certificate_digest = Hash::prehashed([0; Hash::LENGTH]);
    }
    projected_manifest == material.manifest
        && final_sidecar.policy == material.audit_policy
        && final_sidecar.authority == material.committee_authority
        && final_sidecar.payload.statement == material.statement
        && final_sidecar.payload.proof == material.proof
        && final_sidecar.payload.delta == material.delta
        && final_sidecar.payload.audit_capsule == material.audit_capsule
        && final_sidecar.payload.availability.body == material.availability_body
}

/// Digest of a manifest with every availability-certificate digest cleared.
///
/// Final manifests that differ only in which valid quorum certified each
/// leg's availability body share it, and it equals the digest of the
/// provisional manifest their legs were uploaded under. A committed receipt
/// with another projection finalized other material for the bundle.
fn projected_manifest_digest_v1(
    manifest: &AtomicPrivateSettlementV1,
) -> Result<Hash, norito::Error> {
    let mut projected = manifest.clone();
    for leg in &mut projected.legs {
        leg.availability_certificate_digest = Hash::prehashed([0; Hash::LENGTH]);
    }
    projected.manifest_digest()
}

/// Whether a committed receipt finalized this provisional record's exact material.
///
/// The final manifest with its availability-certificate digests cleared must
/// equal the provisional manifest; each manifest leg commits the payload
/// digest of its complete restricted sidecar. The receipt's leg delta and
/// committee authority must also match.
fn receipt_binds_provisional_v1(
    receipt: &PrivateSettlementReceiptV1,
    provisional: &DurablePrivateSettlementProvisionalSidecarV1,
) -> bool {
    let material = &provisional.material;
    let ordinal = usize::from(material.statement.leg_ordinal);
    let mut projected_manifest = receipt.manifest.clone();
    for leg in &mut projected_manifest.legs {
        leg.availability_certificate_digest = Hash::prehashed([0; Hash::LENGTH]);
    }
    projected_manifest == material.manifest
        && receipt
            .legs
            .get(ordinal)
            .is_some_and(|leg| leg.delta == material.delta)
        && receipt
            .authority_catalog
            .authority_for_leg(&receipt.manifest, ordinal)
            .is_ok_and(|authority| authority == material.committee_authority)
}

fn insert_provisional_index_v1(
    state: &mut SidecarStoreStateV1,
    record: &DurablePrivateSettlementProvisionalSidecarV1,
    canonical_bytes: u64,
) -> Result<(), PrivateSettlementSidecarStoreErrorV1> {
    let digest = record.payload_digest();
    let leg_key = record.leg_key();
    if state.provisional_index.contains_key(&digest)
        || state.provisional_by_leg.contains_key(&leg_key)
        || state.index.contains_key(&digest)
        || state.by_leg.contains_key(&leg_key)
    {
        return Err(PrivateSettlementSidecarStoreErrorV1::Corrupt);
    }
    let sponsor = record.material.manifest.sponsor();
    let manifest_digest = projected_manifest_digest_v1(&record.material.manifest)
        .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
    // Provisional material is live, and unbound until a committed receipt
    // for its exact material is recorded in it.
    let charge_release = record.sponsor_charge_release;
    state
        .accounting
        .charge(sponsor, charge_release.is_none(), true, canonical_bytes)?;
    state.provisional_index.insert(
        digest,
        IndexedPrivateSettlementProvisionalSidecarV1 {
            canonical_bytes,
            bundle_id: leg_key.0,
            leg_ordinal: leg_key.1,
            sponsor: sponsor.clone(),
            expiry_height: record.material.manifest.expiry_height,
            retention_until_height: record.material.availability_body.retention_until_height,
            charge_release,
            manifest_digest,
            set_aside_by: None,
            committee: record.material.committee_authority.validators.clone(),
        },
    );
    state.provisional_by_leg.insert(leg_key, digest);
    Ok(())
}

fn remove_provisional_index_v1(
    state: &mut SidecarStoreStateV1,
    digest: Hash,
    metadata: &IndexedPrivateSettlementProvisionalSidecarV1,
) -> Result<(), PrivateSettlementSidecarStoreErrorV1> {
    state
        .provisional_index
        .remove(&digest)
        .ok_or(PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
    if state
        .provisional_by_leg
        .remove(&(metadata.bundle_id, metadata.leg_ordinal))
        != Some(digest)
    {
        return Err(PrivateSettlementSidecarStoreErrorV1::Corrupt);
    }
    state.accounting.release(
        &metadata.sponsor,
        metadata.charge_release.is_none(),
        true,
        metadata.canonical_bytes,
    )?;
    state.canonical_bytes = state
        .canonical_bytes
        .checked_sub(metadata.canonical_bytes)
        .ok_or(PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
    Ok(())
}

fn insert_index_v1(
    state: &mut SidecarStoreStateV1,
    record: &DurablePrivateSettlementSidecarV1,
    canonical_bytes: u64,
) -> Result<(), PrivateSettlementSidecarStoreErrorV1> {
    let digest = record.payload_digest();
    let metadata = indexed_metadata_v1(record, canonical_bytes)?;
    let leg_key = (metadata.bundle_id, metadata.leg_ordinal);
    if state.index.contains_key(&digest) || state.by_leg.contains_key(&leg_key) {
        return Err(PrivateSettlementSidecarStoreErrorV1::Corrupt);
    }
    ensure_reservations_available_v1(state, digest, metadata.reservations.as_ref())?;
    state.accounting.charge_indexed(&metadata)?;
    insert_reservations_v1(state, digest, metadata.reservations.as_ref())?;
    state.index.insert(digest, metadata);
    state.by_leg.insert(leg_key, digest);
    Ok(())
}

fn update_index_v1(
    state: &mut SidecarStoreStateV1,
    record: &DurablePrivateSettlementSidecarV1,
    canonical_bytes: u64,
) -> Result<(), PrivateSettlementSidecarStoreErrorV1> {
    let digest = record.payload_digest();
    let metadata = indexed_metadata_v1(record, canonical_bytes)?;
    let existing = state
        .index
        .get(&digest)
        .cloned()
        .ok_or(PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
    ensure_reservations_available_v1(state, digest, metadata.reservations.as_ref())?;
    state.accounting.release_indexed(&existing)?;
    state.accounting.charge_indexed(&metadata)?;
    remove_reservations_v1(state, digest, existing.reservations.as_ref())?;
    insert_reservations_v1(state, digest, metadata.reservations.as_ref())?;
    state.index.insert(digest, metadata);
    Ok(())
}

fn remove_index_v1(
    state: &mut SidecarStoreStateV1,
    digest: Hash,
    metadata: &IndexedPrivateSettlementSidecarV1,
) -> Result<(), PrivateSettlementSidecarStoreErrorV1> {
    remove_reservations_v1(state, digest, metadata.reservations.as_ref())?;
    state
        .index
        .remove(&digest)
        .ok_or(PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
    let removed = state
        .by_leg
        .remove(&(metadata.bundle_id, metadata.leg_ordinal));
    if removed != Some(digest) {
        return Err(PrivateSettlementSidecarStoreErrorV1::Corrupt);
    }
    state.accounting.release_indexed(metadata)?;
    state.canonical_bytes = state
        .canonical_bytes
        .checked_sub(metadata.canonical_bytes)
        .ok_or(PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
    Ok(())
}

fn ensure_reservations_available_v1(
    state: &SidecarStoreStateV1,
    owner: Hash,
    reservations: Option<&PrivateSettlementReservationKeysV1>,
) -> Result<(), PrivateSettlementSidecarStoreErrorV1> {
    let Some(reservations) = reservations else {
        return Ok(());
    };
    let conflicts = reservations.nullifiers.iter().any(|key| {
        state
            .nullifier_reservations
            .get(key)
            .is_some_and(|existing| *existing != owner)
    }) || reservations.output_commitments.iter().any(|key| {
        state
            .output_reservations
            .get(key)
            .is_some_and(|existing| *existing != owner)
    });
    if conflicts {
        Err(PrivateSettlementSidecarStoreErrorV1::Conflict)
    } else {
        Ok(())
    }
}

fn insert_reservations_v1(
    state: &mut SidecarStoreStateV1,
    owner: Hash,
    reservations: Option<&PrivateSettlementReservationKeysV1>,
) -> Result<(), PrivateSettlementSidecarStoreErrorV1> {
    let Some(reservations) = reservations else {
        return Ok(());
    };
    for key in &reservations.nullifiers {
        if state
            .nullifier_reservations
            .insert(*key, owner)
            .is_some_and(|existing| existing != owner)
        {
            return Err(PrivateSettlementSidecarStoreErrorV1::Corrupt);
        }
    }
    for key in &reservations.output_commitments {
        if state
            .output_reservations
            .insert(*key, owner)
            .is_some_and(|existing| existing != owner)
        {
            return Err(PrivateSettlementSidecarStoreErrorV1::Corrupt);
        }
    }
    Ok(())
}

fn remove_reservations_v1(
    state: &mut SidecarStoreStateV1,
    owner: Hash,
    reservations: Option<&PrivateSettlementReservationKeysV1>,
) -> Result<(), PrivateSettlementSidecarStoreErrorV1> {
    let Some(reservations) = reservations else {
        return Ok(());
    };
    for key in &reservations.nullifiers {
        if state.nullifier_reservations.remove(key) != Some(owner) {
            return Err(PrivateSettlementSidecarStoreErrorV1::Corrupt);
        }
    }
    for key in &reservations.output_commitments {
        if state.output_reservations.remove(key) != Some(owner) {
            return Err(PrivateSettlementSidecarStoreErrorV1::Corrupt);
        }
    }
    Ok(())
}

fn indexed_metadata_v1(
    record: &DurablePrivateSettlementSidecarV1,
    canonical_bytes: u64,
) -> Result<IndexedPrivateSettlementSidecarV1, PrivateSettlementSidecarStoreErrorV1> {
    let manifest_digest = record
        .sidecar
        .manifest
        .manifest_digest()
        .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
    let projected_manifest_digest = projected_manifest_digest_v1(&record.sidecar.manifest)
        .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
    let reservations = matches!(
        record.lifecycle,
        PrivateSettlementSidecarLifecycleV1::Prepared
            | PrivateSettlementSidecarLifecycleV1::CommitCertified
    )
    .then(|| {
        let verified = record
            .verified_leg
            .as_ref()
            .expect("validated staged record carries verified-leg evidence");
        let pool_id = verified.pool_id();
        let route = verified.delta().route;
        PrivateSettlementReservationKeysV1 {
            nullifiers: verified
                .nullifiers()
                .iter()
                .copied()
                .map(|nullifier| (route, pool_id, nullifier))
                .collect(),
            output_commitments: verified
                .output_commitments()
                .iter()
                .copied()
                .map(|commitment| (route, pool_id, commitment))
                .collect(),
        }
    });
    Ok(IndexedPrivateSettlementSidecarV1 {
        canonical_bytes,
        bundle_id: record.sidecar.manifest.bundle_id,
        leg_ordinal: record.sidecar.payload.statement.leg_ordinal,
        sponsor: record.sidecar.manifest.sponsor().clone(),
        expiry_height: record.sidecar.manifest.expiry_height,
        retention_until_height: record
            .sidecar
            .payload
            .availability
            .body
            .retention_until_height,
        stored_at_height: record.sidecar.stored_at_height,
        lifecycle: record.lifecycle,
        lifecycle_height: record.lifecycle_height,
        prepare_certified: record.prepare_certificate.is_some(),
        committee: record.sidecar.authority.validators.clone(),
        reservations,
        manifest_digest,
        projected_manifest_digest,
        charge_released: record.sponsor_charge_release.is_some(),
    })
}

// A promotion publishes one certified record before deleting its provisional
// counterpart. A crash may leave one extra record alongside staging, inventory,
// its size and the priced directory.
const SIDECAR_MAX_COMMITTED_NAMES_V1: usize = PRIVATE_SETTLEMENT_SIDECAR_HARD_MAX_RECORDS_V1 + 5;
// The operation mutex and persistent exclusive lock serialize atomic writers;
// open cleans a prior interrupted publication before admitting another operation.
const SIDECAR_MAX_STAGED_FILES_V1: usize = 1;

fn acquire_sidecar_store_writer_lock_v1(
    root: &PrivateDirectory,
) -> Result<File, PrivateSettlementSidecarStoreErrorV1> {
    let file = root
        .open_ownership_lock(SIDECAR_WRITER_LOCK_FILE_V1)
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::WouldBlock {
                PrivateSettlementSidecarStoreErrorV1::StoreAlreadyOpen
            } else {
                PrivateSettlementSidecarStoreErrorV1::Corrupt
            }
        })?;
    file.try_lock().map_err(|error| match error {
        std::fs::TryLockError::WouldBlock => PrivateSettlementSidecarStoreErrorV1::StoreAlreadyOpen,
        std::fs::TryLockError::Error(_) => PrivateSettlementSidecarStoreErrorV1::Backend,
    })?;
    validate_sidecar_writer_v1(root, &file)?;
    Ok(file)
}

fn validate_sidecar_writer_v1(
    root: &PrivateDirectory,
    original: &File,
) -> Result<(), PrivateSettlementSidecarStoreErrorV1> {
    let validate = || -> std::io::Result<bool> {
        root.revalidate()?;
        FileSnapshot::private_journal(original)?;
        let named = root.open_read(SIDECAR_WRITER_LOCK_FILE_V1)?;
        FileSnapshot::private_journal(&named)?;
        let same = original.metadata()?.len() == 0
            && named.metadata()?.len() == 0
            && FileIdentity::of(original)? == FileIdentity::of(&named)?;
        root.revalidate()?;
        Ok(same)
    };
    if validate().map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)? {
        Ok(())
    } else {
        Err(PrivateSettlementSidecarStoreErrorV1::Corrupt)
    }
}

fn validate_sidecar_target_v1(
    root: &PrivateDirectory,
    name: &str,
    must_exist: bool,
) -> Result<(), PrivateSettlementSidecarStoreErrorV1> {
    let opened = root.open_read(name);
    root.revalidate()
        .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
    match opened {
        Ok(file) if must_exist => {
            FileSnapshot::private_journal(&file)
                .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
            Ok(())
        }
        Err(error) if !must_exist && error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        _ => Err(PrivateSettlementSidecarStoreErrorV1::Corrupt),
    }
}

fn read_private_journal_bytes_v1(
    root: &PrivateDirectory,
    name: &str,
    max_bytes: u64,
) -> Result<zeroize::Zeroizing<Vec<u8>>, PrivateSettlementSidecarStoreErrorV1> {
    let read = || -> std::io::Result<zeroize::Zeroizing<Vec<u8>>> {
        let original = root.open_retained_private(name)?;
        let before = FileSnapshot::private_journal(original.file())?;
        let length = original.file().metadata()?.len();
        if length == 0 || length > max_bytes {
            return Err(std::io::Error::other("invalid sidecar extent"));
        }
        let length = usize::try_from(length)
            .map_err(|_| std::io::Error::other("sidecar extent exceeds address space"))?;
        let mut bytes = zeroize::Zeroizing::new(Vec::new());
        bytes
            .try_reserve_exact(length)
            .map_err(|_| std::io::Error::other("sidecar allocation refused"))?;
        bytes.resize(length, 0);
        iroha_fs::read_exact_at(original.file(), &mut bytes, 0)?;
        let mut tail = [0_u8; 1];
        if iroha_fs::read_at(original.file(), &mut tail, length as u64)? != 0
            || FileSnapshot::private_journal(original.file())? != before
        {
            return Err(std::io::Error::other("sidecar changed during read"));
        }
        original.revalidate()?;
        root.revalidate()?;
        Ok(bytes)
    };
    read().map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)
}

fn open_sidecar_staging_v1(
    root: &PrivateDirectory,
) -> Result<PrivateDirectory, PrivateSettlementSidecarStoreErrorV1> {
    let names = root
        .entries(SIDECAR_MAX_COMMITTED_NAMES_V1)
        .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
    if names.is_empty() {
        return root
            .create_child(SIDECAR_STAGING_DIRECTORY_V1)
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt);
    }
    // A populated first-release store requires its original staging namespace. Flat
    // temporary files and the retired root lock are unknown, never migrated or discarded.
    for name in &names {
        let name = name
            .to_str()
            .ok_or(PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
        if !matches!(
            name,
            SIDECAR_STAGING_DIRECTORY_V1
                | INVENTORY_DIRECTORY
                | INVENTORY_SIZE
                | PRICED_DIRECTORY_V1
        ) && parse_sidecar_file_name_v1(name).is_err()
            && parse_provisional_file_name_v1(name).is_err()
        {
            return Err(PrivateSettlementSidecarStoreErrorV1::Corrupt);
        }
    }
    root.open_child(SIDECAR_STAGING_DIRECTORY_V1)
        .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)
}

fn reconcile_sidecar_staging_v1(
    root: &PrivateDirectory,
    staging: &PrivateDirectory,
) -> Result<(), PrivateSettlementSidecarStoreErrorV1> {
    // Record custody is inspected one original at a time, as in ordinary loading. The
    // distinct staging namespace contains only the already-held writer lock and at most
    // one unpublished native temporary. Its recovery retains every original through
    // deletion without accumulating a descriptor per committed sidecar record.
    let names = root
        .entries(SIDECAR_MAX_COMMITTED_NAMES_V1)
        .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
    for name in &names {
        if name == SIDECAR_STAGING_DIRECTORY_V1
            || name == INVENTORY_DIRECTORY
            || name == PRICED_DIRECTORY_V1
        {
            continue;
        }
        let name = name
            .to_str()
            .ok_or(PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
        if name != INVENTORY_SIZE
            && parse_sidecar_file_name_v1(name).is_err()
            && parse_provisional_file_name_v1(name).is_err()
        {
            return Err(PrivateSettlementSidecarStoreErrorV1::Corrupt);
        }
        let original = root
            .open_retained_private(name)
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
        let before = FileSnapshot::private_journal(original.file())
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
        original
            .revalidate()
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
        if FileSnapshot::private_journal(original.file())
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)?
            != before
        {
            return Err(PrivateSettlementSidecarStoreErrorV1::Corrupt);
        }
    }
    if root
        .entries(SIDECAR_MAX_COMMITTED_NAMES_V1)
        .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)?
        != names
    {
        return Err(PrivateSettlementSidecarStoreErrorV1::Corrupt);
    }
    let max_record_bytes = usize::try_from(PRIVATE_SETTLEMENT_SIDECAR_MAX_RECORD_BYTES_V1)
        .map_err(|_| PrivateSettlementSidecarStoreErrorV1::ConfigurationInvalid)?;
    staging
        .reconcile_atomic_staging(
            &[SIDECAR_WRITER_LOCK_FILE_V1],
            1,
            SIDECAR_MAX_STAGED_FILES_V1,
            max_record_bytes,
        )
        .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
    root.revalidate()
        .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)
}

fn load_file_store_v1(
    root: &PrivateDirectory,
    staging: &PrivateDirectory,
    inventory_directory: &PrivateDirectory,
    inventory_size: u32,
) -> Result<SidecarStoreStateV1, PrivateSettlementSidecarStoreErrorV1> {
    let mut state = SidecarStoreStateV1 {
        inventory: InventoryIndex::default(),
        index: BTreeMap::new(),
        by_leg: BTreeMap::new(),
        provisional_index: BTreeMap::new(),
        provisional_by_leg: BTreeMap::new(),
        nullifier_reservations: BTreeMap::new(),
        output_reservations: BTreeMap::new(),
        pending: BTreeMap::new(),
        next_pending_ticket: 0,
        canonical_bytes: 0,
        accounting: SidecarAccountingV1::default(),
        priced: PricedCustodyIndexV1::default(),
        poisoned: false,
    };
    let mut entries = root
        .entries(SIDECAR_MAX_COMMITTED_NAMES_V1)
        .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
    entries.sort_by_key(|name| {
        let provisional = name
            .to_str()
            .is_some_and(|name| name.ends_with(PROVISIONAL_RECORD_EXTENSION_V1));
        (!provisional, name.clone())
    });
    let mut provisional_records = BTreeMap::new();
    let mut final_records = BTreeMap::new();
    for entry in entries {
        let name = entry
            .into_string()
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
        if matches!(
            name.as_str(),
            SIDECAR_STAGING_DIRECTORY_V1
                | INVENTORY_DIRECTORY
                | INVENTORY_SIZE
                | PRICED_DIRECTORY_V1
        ) {
            continue;
        }
        let provisional = name.ends_with(PROVISIONAL_RECORD_EXTENSION_V1);
        let digest = if provisional {
            parse_provisional_file_name_v1(&name)?
        } else {
            parse_sidecar_file_name_v1(&name)?
        };
        let bytes = read_private_journal_bytes_v1(
            root,
            &name,
            PRIVATE_SETTLEMENT_SIDECAR_MAX_RECORD_BYTES_V1,
        )?;
        let canonical_bytes = bytes.len() as u64;
        let next_total = state
            .canonical_bytes
            .checked_add(canonical_bytes)
            .ok_or(PrivateSettlementSidecarStoreErrorV1::CapacityExceeded)?;
        if provisional {
            let record =
                norito::decode_canonical::<DurablePrivateSettlementProvisionalSidecarV1>(&bytes)
                    .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
            record.validate()?;
            if record.payload_digest() != digest {
                return Err(PrivateSettlementSidecarStoreErrorV1::Corrupt);
            }
            insert_provisional_index_v1(&mut state, &record, canonical_bytes)?;
            provisional_records.insert(digest, record);
        } else {
            let record = norito::decode_canonical::<DurablePrivateSettlementSidecarV1>(&bytes)
                .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
            record.validate()?;
            if record.payload_digest() != digest {
                return Err(PrivateSettlementSidecarStoreErrorV1::Corrupt);
            }
            insert_index_v1(&mut state, &record, canonical_bytes)?;
            final_records.insert(digest, record);
        }
        state.canonical_bytes = next_total;
    }
    let mut promoted = Vec::new();
    for (digest, provisional) in provisional_records {
        let leg_key = provisional.leg_key();
        let Some(final_digest) = state.by_leg.get(&leg_key).copied() else {
            continue;
        };
        if final_digest != digest {
            return Err(PrivateSettlementSidecarStoreErrorV1::Corrupt);
        }
        let final_record = final_records
            .get(&digest)
            .ok_or(PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
        // Promotion copies the provisional release marker under the store
        // lock, so both files of an interrupted promotion carry the same one.
        if !final_matches_provisional_v1(&final_record.sidecar, &provisional)
            || final_record.sponsor_charge_release != provisional.sponsor_charge_release
        {
            return Err(PrivateSettlementSidecarStoreErrorV1::Corrupt);
        }
        let metadata = state
            .provisional_index
            .get(&digest)
            .cloned()
            .ok_or(PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
        promoted.push(digest);
        remove_provisional_index_v1(&mut state, digest, &metadata)?;
    }
    let record_count = state
        .index
        .len()
        .checked_add(state.provisional_index.len())
        .ok_or(PrivateSettlementSidecarStoreErrorV1::CapacityExceeded)?;
    // Only admission adds records, and it enforces the configured bounds.
    // Open checks only the hard count: an operator who lowers the configured
    // count or bytes below what the store holds must still be able to read,
    // reconcile and drain signed custody. Such a store admits nothing new
    // until prune brings it back under the configured bounds.
    if record_count > PRIVATE_SETTLEMENT_SIDECAR_HARD_MAX_RECORDS_V1 {
        return Err(PrivateSettlementSidecarStoreErrorV1::CapacityExceeded);
    }
    load_priced_custody_v1(root, &mut state)?;
    state.inventory =
        InventoryIndex::recover(root, inventory_directory, staging, inventory_size, &state)?;
    for digest in promoted {
        if !root
            .remove_private(provisional_file_name_v1(digest))
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Backend)?
        {
            return Err(PrivateSettlementSidecarStoreErrorV1::Corrupt);
        }
    }
    Ok(state)
}

fn sidecar_file_name_v1(digest: Hash) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";

    let mut name = String::with_capacity(64 + SIDECAR_RECORD_EXTENSION_V1.len());
    for byte in digest.as_ref() {
        name.push(char::from(HEX[usize::from(*byte >> 4)]));
        name.push(char::from(HEX[usize::from(*byte & 0x0f)]));
    }
    name.push_str(SIDECAR_RECORD_EXTENSION_V1);
    name
}

fn provisional_file_name_v1(digest: Hash) -> String {
    let mut name = sidecar_file_name_v1(digest);
    name.truncate(name.len() - SIDECAR_RECORD_EXTENSION_V1.len());
    name.push_str(PROVISIONAL_RECORD_EXTENSION_V1);
    name
}

fn parse_sidecar_file_name_v1(name: &str) -> Result<Hash, PrivateSettlementSidecarStoreErrorV1> {
    let hex = name
        .strip_suffix(SIDECAR_RECORD_EXTENSION_V1)
        .ok_or(PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
    if hex.len() != 64
        || hex.as_bytes().iter().any(u8::is_ascii_uppercase)
        || !hex.as_bytes().iter().all(u8::is_ascii_hexdigit)
    {
        return Err(PrivateSettlementSidecarStoreErrorV1::Corrupt);
    }
    let mut digest = [0_u8; 32];
    for (index, pair) in hex.as_bytes().as_chunks::<2>().0.iter().enumerate() {
        digest[index] = (hex_nibble_v1(pair[0])? << 4) | hex_nibble_v1(pair[1])?;
    }
    let digest = Hash::prehashed(digest);
    if sidecar_file_name_v1(digest) != name {
        return Err(PrivateSettlementSidecarStoreErrorV1::Corrupt);
    }
    Ok(digest)
}

fn parse_provisional_file_name_v1(
    name: &str,
) -> Result<Hash, PrivateSettlementSidecarStoreErrorV1> {
    let hex = name
        .strip_suffix(PROVISIONAL_RECORD_EXTENSION_V1)
        .ok_or(PrivateSettlementSidecarStoreErrorV1::Corrupt)?;
    if hex.len() != 64
        || hex.as_bytes().iter().any(u8::is_ascii_uppercase)
        || !hex.as_bytes().iter().all(u8::is_ascii_hexdigit)
    {
        return Err(PrivateSettlementSidecarStoreErrorV1::Corrupt);
    }
    let mut digest = [0_u8; 32];
    for (index, pair) in hex.as_bytes().as_chunks::<2>().0.iter().enumerate() {
        digest[index] = (hex_nibble_v1(pair[0])? << 4) | hex_nibble_v1(pair[1])?;
    }
    let digest = Hash::prehashed(digest);
    if provisional_file_name_v1(digest) != name {
        return Err(PrivateSettlementSidecarStoreErrorV1::Corrupt);
    }
    Ok(digest)
}

fn hex_nibble_v1(byte: u8) -> Result<u8, PrivateSettlementSidecarStoreErrorV1> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        _ => Err(PrivateSettlementSidecarStoreErrorV1::Corrupt),
    }
}

fn open_sidecar_store_roots_v1() -> &'static Mutex<BTreeSet<PathBuf>> {
    static ROOTS: OnceLock<Mutex<BTreeSet<PathBuf>>> = OnceLock::new();
    ROOTS.get_or_init(|| Mutex::new(BTreeSet::new()))
}

fn acquire_sidecar_store_lease_v1(
    canonical_root: PathBuf,
) -> Result<SidecarStoreDirectoryLeaseV1, PrivateSettlementSidecarStoreErrorV1> {
    let mut open_roots = open_sidecar_store_roots_v1()
        .lock()
        .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Backend)?;
    if !open_roots.insert(canonical_root.clone()) {
        return Err(PrivateSettlementSidecarStoreErrorV1::StoreAlreadyOpen);
    }
    Ok(SidecarStoreDirectoryLeaseV1 { canonical_root })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::{fs, fs::OpenOptions, io::Write as _};
    include!("sidecar_custody_tests.rs");
    mod crash {
        use super::*;
        include!("sidecar_store/crash_tests.rs");
    }
    mod priced_shared {
        use super::*;
        include!("sidecar_store/priced_shared_tests.rs");
    }
    include!("sidecar_store/quota_tests.rs");
    use crate::privacy_engines::atomic_private_settlement::test_fixtures::*;
    use crate::private_settlement::protocol::{
        private_settlement_prepare_barrier_v1, private_settlement_prepared_bundle_digest_v1,
    };
    use crate::private_settlement::{
        PrivateSettlementAuditEvaluationV1, PrivateSettlementPhaseSignerV1,
        approve_private_settlement_leg_v1,
        protocol::{
            aggregate_private_settlement_phase_votes_v1, private_settlement_phase_body_v1,
            sign_private_settlement_phase_vote_v1,
        },
        state::{
            authorize_private_settlement_auditor_view_against_governance_v1,
            validated_private_settlement_leg_for_sidecar_test_v1,
        },
    };
    use iroha_crypto::{Algorithm, HybridKeyPair, KeyPair};
    use iroha_data_model::{
        nexus::{
            ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1, PrivateSettlementAuditPlaintextV1,
            PrivateSettlementAuditPolicyBodyV1, PrivateSettlementAuditorV1,
            PrivateSettlementAuthorityCatalogV1, PrivateSettlementHybridPublicKeyV1,
            PrivateSettlementLegReceiptV1, PrivateSettlementPoolGovernanceLifecycleV1,
            PrivateSettlementPoolGovernanceV1,
        },
        privacy::{PrivacyCommitmentV1, PrivacyNullifierV1, PrivacyPoolIdV1},
    };

    pub struct SidecarFixtureV1 {
        pub(crate) sidecar: PrivateSettlementRestrictedSidecarV1,
        pub(crate) validator: PeerId,
        pub(crate) auditor: AccountId,
        pub(crate) signing: KeyPair,
        pub(crate) hybrid: HybridKeyPair,
        additional_auditors: Vec<ApsAuditorCredentialV1>,
        pub(crate) validator_keys: Vec<KeyPair>,
        pub(crate) pool_governance: PrivateSettlementPoolGovernanceV1,
        pub(crate) plaintext: PrivateSettlementAuditPlaintextV1,
    }

    #[test]
    fn sidecar_persistence_frames_keep_distinct_owner_roots_and_reject_malformed_bytes() {
        use crate::private_settlement::global_state::tests::assert_private_settlement_frame_v1;

        let fixture = sidecar_fixture();
        let wire = PrivateSettlementRestrictedSidecarWireV1::from(fixture.sidecar.clone());
        let durable = DurablePrivateSettlementSidecarV1::new(fixture.sidecar.clone());
        let provisional = DurablePrivateSettlementProvisionalSidecarV1::new(
            provisional_material_fixture(&fixture),
            fixture.sidecar.stored_at_height,
        );
        let counts = PrivateSettlementStagedLockCountsV1 {
            nullifiers: 2,
            output_commitments: 3,
            total: 5,
        };
        macro_rules! check {
            ($owner:ident, $value:expr) => {
                assert_private_settlement_frame_v1::<$owner>(
                    &$value,
                    concat!(
                        "iroha_core::private_settlement::sidecar_store::",
                        stringify!($owner)
                    ),
                );
            };
        }
        check!(PrivateSettlementStagedLockCountsV1, counts);
        check!(
            SidecarInventorySlotV1,
            SidecarInventorySlotV1::Held(fixture.sidecar.payload_digest())
        );
        check!(PrivateSettlementRestrictedSidecarWireV1, wire);
        check!(DurablePrivateSettlementSidecarV1, durable);
        check!(DurablePrivateSettlementProvisionalSidecarV1, provisional);
        let wire_frame = norito::encode_canonical(&wire).expect("immutable sidecar frame");
        assert!(matches!(
            norito::decode_canonical::<DurablePrivateSettlementSidecarV1>(&wire_frame),
            Err(norito::Error::SchemaMismatch)
        ));
        let mut invalid_lifecycle = durable;
        invalid_lifecycle.version = 0;
        let encoded = norito::encode_canonical(&invalid_lifecycle).expect("structural frame");
        let recovered: DurablePrivateSettlementSidecarV1 = norito::decode_canonical(&encoded)
            .expect("payload reconstruction preserves validation ownership");
        assert_eq!(
            recovered.validate(),
            Err(PrivateSettlementSidecarStoreErrorV1::Corrupt)
        );
    }

    pub fn sidecar_fixture() -> SidecarFixtureV1 {
        sidecar_fixture_with_threshold(1)
    }

    pub fn provisional_material_fixture(
        fixture: &SidecarFixtureV1,
    ) -> PrivateSettlementProvisionalLegMaterialV1 {
        let mut manifest = fixture.sidecar.manifest.clone();
        for leg in &mut manifest.legs {
            leg.availability_certificate_digest = Hash::prehashed([0; Hash::LENGTH]);
        }
        let payload = &fixture.sidecar.payload;
        let material = PrivateSettlementProvisionalLegMaterialV1 {
            version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
            manifest,
            audit_policy: fixture.sidecar.policy.clone(),
            committee_authority: fixture.sidecar.authority.clone(),
            statement: payload.statement.clone(),
            proof: payload.proof.clone(),
            delta: payload.delta.clone(),
            audit_capsule: payload.audit_capsule.clone(),
            availability_body: payload.availability.body,
        };
        material.validate().expect("provisional material fixture");
        material
    }

    /// Exact canonical length of the provisional record a publication
    /// writes for `material` at `stored_at_height`.
    pub fn provisional_record_len(
        material: &PrivateSettlementProvisionalLegMaterialV1,
        stored_at_height: u64,
    ) -> u64 {
        u64::try_from(
            norito::encode_canonical(&DurablePrivateSettlementProvisionalSidecarV1::new(
                material.clone(),
                stored_at_height,
            ))
            .expect("canonical provisional record")
            .len(),
        )
        .expect("record length fits u64")
    }

    pub fn sidecar_fixture_with_threshold(min_approvals: u8) -> SidecarFixtureV1 {
        sidecar_fixture_with_threshold_and_ordinal(min_approvals, 0)
    }

    pub fn sidecar_fixture_with_threshold_and_ordinal(
        min_approvals: u8,
        ordinal: u8,
    ) -> SidecarFixtureV1 {
        restricted_fixture_from(aps_sidecar_material_fixture_with_threshold_and_ordinal_v1(
            min_approvals,
            ordinal,
        ))
    }

    /// The restricted sidecar fixture of one core-privacy fixture leg, stored at height 11.
    fn restricted_fixture_from(material: ApsSidecarMaterialFixtureV1) -> SidecarFixtureV1 {
        let sidecar = PrivateSettlementRestrictedSidecarV1::from_test_parts(material.sidecar);
        SidecarFixtureV1 {
            sidecar,
            validator: material.validator,
            auditor: material.auditor,
            signing: material.signing,
            hybrid: material.hybrid,
            additional_auditors: material.additional_auditors,
            validator_keys: material.validator_keys,
            pool_governance: material.pool_governance,
            plaintext: material.plaintext,
        }
    }

    /// The canonical fixture leg built under a policy revision fixing `padding` and sealed in
    /// that class. With `KiB16` it is built exactly as [`sidecar_fixture`].
    pub fn sidecar_fixture_with_padding(
        padding: iroha_data_model::nexus::PrivateSettlementCapsulePaddingV1,
    ) -> SidecarFixtureV1 {
        restricted_fixture_from(aps_sidecar_material_fixture_with_accounts_v1(
            1,
            0,
            ApsSettlementAccountsV1::with_algorithm(Algorithm::Ed25519),
            padding,
        ))
    }

    /// A class other than `class`, for wrong-class negatives.
    pub(crate) fn other_capsule_padding(
        class: iroha_data_model::nexus::PrivateSettlementCapsulePaddingV1,
    ) -> iroha_data_model::nexus::PrivateSettlementCapsulePaddingV1 {
        use iroha_data_model::nexus::PrivateSettlementCapsulePaddingV1::{KiB16, KiB64};
        if class == KiB64 { KiB16 } else { KiB64 }
    }

    /// Label a capsule with `class` and size its ciphertext for that class, keeping every other
    /// byte: a correctly sized ciphertext falsely labelled when `class` is not its policy's.
    pub(crate) fn relabel_capsule(
        capsule: &mut PrivateSettlementAuditCapsuleV1,
        class: iroha_data_model::nexus::PrivateSettlementCapsulePaddingV1,
    ) {
        capsule.padding = class;
        capsule.ciphertext.resize(class.ciphertext_bytes(), 0xA5);
    }

    /// Rebind everything that depends on a provisional leg's audit capsule after the capsule
    /// changed: the statement and delta capsule digests, the delta statement digest, the
    /// manifest leg's delta and payload digests and the availability body's payload digest and
    /// byte count.
    pub(crate) fn rebind_provisional_capsule(
        material: &mut PrivateSettlementProvisionalLegMaterialV1,
    ) {
        let capsule_digest = material.audit_capsule.digest().expect("capsule digest");
        material.statement.audit_capsule_digest = capsule_digest;
        material.delta.capsule_digest = capsule_digest;
        material.delta.statement_digest = material.statement.digest().expect("statement digest");
        let delta_digest = material.delta.digest().expect("delta digest");
        let payload_digest = material.payload_digest().expect("payload digest");
        let payload_bytes = u32::try_from(
            material
                .sidecar_material_bytes_len()
                .expect("material byte count"),
        )
        .expect("fixture material byte bound");
        let ordinal = material.statement.leg_ordinal;
        let leg = material
            .manifest
            .legs
            .iter_mut()
            .find(|leg| leg.ordinal == ordinal)
            .expect("fixture leg");
        leg.delta_digest = delta_digest;
        leg.payload_digest = payload_digest;
        material.availability_body.payload_digest = payload_digest;
        material.availability_body.payload_bytes = payload_bytes;
    }

    /// As [`rebind_provisional_capsule`] for a certified leg, which also re-signs the
    /// availability certificate by three fixture validators and names its digest in the
    /// manifest leg.
    pub(crate) fn rebind_certified_capsule(
        manifest: &mut AtomicPrivateSettlementV1,
        payload: &mut PrivateSettlementLegPayloadV1,
        validator_keys: &[KeyPair],
    ) {
        let capsule_digest = payload.audit_capsule.digest().expect("capsule digest");
        payload.statement.audit_capsule_digest = capsule_digest;
        payload.delta.capsule_digest = capsule_digest;
        payload.delta.statement_digest = payload.statement.digest().expect("statement digest");
        let delta_digest = payload.delta.digest().expect("delta digest");
        let payload_digest = payload.payload_digest().expect("payload digest");
        payload.availability.body.payload_digest = payload_digest;
        payload.availability.body.payload_bytes = u32::try_from(
            payload
                .sidecar_material_bytes_len()
                .expect("payload byte count"),
        )
        .expect("fixture payload byte bound");
        let preimage = payload
            .availability
            .signature_preimage()
            .expect("availability preimage");
        payload.availability.quorum_signature =
            crate::private_settlement::protocol::quorum_signature_for_tests_v1(
                validator_keys[..3].iter().enumerate(),
                &preimage,
            )
            .1;
        let ordinal = payload.statement.leg_ordinal;
        let leg = manifest
            .legs
            .iter_mut()
            .find(|leg| leg.ordinal == ordinal)
            .expect("fixture leg");
        leg.delta_digest = delta_digest;
        leg.payload_digest = payload_digest;
        leg.availability_certificate_digest =
            payload.availability.digest().expect("availability digest");
    }

    /// `sidecar` with its capsule relabelled to `class` and every dependent binding rebound.
    /// With the policy's own class this is `sidecar` again; with another class only the class
    /// check refuses it.
    pub(crate) fn relabelled_sidecar(
        sidecar: &PrivateSettlementRestrictedSidecarV1,
        validator_keys: &[KeyPair],
        class: iroha_data_model::nexus::PrivateSettlementCapsulePaddingV1,
    ) -> PrivateSettlementRestrictedSidecarV1 {
        let mut relabelled = sidecar.clone();
        relabel_capsule(&mut relabelled.payload.audit_capsule, class);
        rebind_certified_capsule(
            &mut relabelled.manifest,
            &mut relabelled.payload,
            validator_keys,
        );
        relabelled
    }

    /// Rewrite the certified record of `digest` under the store directory `root` in place, as
    /// a writer with access to that directory could: its capsule is relabelled to `class` and
    /// every dependent binding rebound, the record is canonically re-encoded and the file keeps
    /// its name. Returns the shared-boundary verdict on the rewritten leg.
    pub(crate) fn rewrite_stored_capsule_class(
        root: &std::path::Path,
        digest: Hash,
        validator_keys: &[KeyPair],
        class: iroha_data_model::nexus::PrivateSettlementCapsulePaddingV1,
    ) -> Result<(), iroha_data_model::nexus::PrivateSettlementValidationError> {
        let path = root.join(sidecar_file_name_v1(digest));
        let bytes = fs::read(&path).expect("stored record");
        let mut record = norito::decode_canonical::<DurablePrivateSettlementSidecarV1>(&bytes)
            .expect("stored record decodes");
        relabel_capsule(&mut record.sidecar.payload.audit_capsule, class);
        rebind_certified_capsule(
            &mut record.sidecar.manifest,
            &mut record.sidecar.payload,
            validator_keys,
        );
        fs::write(
            &path,
            norito::encode_canonical(&record).expect("rewritten record encodes"),
        )
        .expect("rewrite record");
        record
            .sidecar
            .payload
            .validate_against(&record.sidecar.manifest, &record.sidecar.policy)
            .map(|_| ())
    }

    /// As [`rewrite_stored_capsule_class`] for the provisional record of `digest`.
    pub(crate) fn rewrite_provisional_capsule_class(
        root: &std::path::Path,
        digest: Hash,
        class: iroha_data_model::nexus::PrivateSettlementCapsulePaddingV1,
    ) -> Result<(), iroha_data_model::nexus::PrivateSettlementValidationError> {
        let path = root.join(provisional_file_name_v1(digest));
        let bytes = fs::read(&path).expect("provisional record");
        let mut record =
            norito::decode_canonical::<DurablePrivateSettlementProvisionalSidecarV1>(&bytes)
                .expect("provisional record decodes");
        relabel_capsule(&mut record.material.audit_capsule, class);
        rebind_provisional_capsule(&mut record.material);
        fs::write(
            &path,
            norito::encode_canonical(&record).expect("rewritten provisional record encodes"),
        )
        .expect("rewrite provisional record");
        record.material.validate()
    }

    fn extend_sidecar_retention(fixture: &mut SidecarFixtureV1, retention_until_height: u64) {
        fixture
            .sidecar
            .payload
            .availability
            .body
            .retention_until_height = retention_until_height;
        let preimage = fixture
            .sidecar
            .payload
            .availability
            .signature_preimage()
            .expect("retention availability preimage");
        fixture.sidecar.payload.availability.quorum_signature =
            crate::private_settlement::protocol::quorum_signature_for_tests_v1(
                fixture.validator_keys[..3].iter().enumerate(),
                &preimage,
            )
            .1;
        fixture.sidecar.manifest.legs[0].availability_certificate_digest = fixture
            .sidecar
            .payload
            .availability
            .digest()
            .expect("retention availability digest");
        fixture
            .sidecar
            .validate()
            .expect("retention-extended sidecar");
    }

    fn make_successor_policy(
        fixture: &SidecarFixtureV1,
        auditor_id: AccountId,
        signing: &KeyPair,
        hybrid: &HybridKeyPair,
    ) -> PrivateSettlementAuditPolicyV1 {
        PrivateSettlementAuditPolicyV1::new(PrivateSettlementAuditPolicyBodyV1 {
            version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
            dataspace_id: fixture.sidecar.policy.body.dataspace_id,
            policy_id: fixture.sidecar.policy.body.policy_id,
            revision: fixture.sidecar.policy.body.revision + 1,
            key_epoch: fixture.sidecar.policy.body.key_epoch + 1,
            activation_height: fixture
                .sidecar
                .policy
                .body
                .retirement_height
                .expect("fixture predecessor retires")
                - 100,
            retirement_height: None,
            min_approvals: 1,
            capsule_padding: fixture.sidecar.policy.body.capsule_padding,
            auditors: vec![PrivateSettlementAuditorV1 {
                auditor_id,
                signing_key: signing.public_key().clone(),
                encryption_key: PrivateSettlementHybridPublicKeyV1::from_hybrid(hybrid.public()),
            }],
        })
        .expect("successor policy")
    }

    fn successor_governance_projection(
        fixture: &SidecarFixtureV1,
        policy: &PrivateSettlementAuditPolicyV1,
    ) -> PrivateSettlementPoolGovernanceProjectionV1 {
        let current =
            PrivateSettlementPoolGovernanceProjectionV1::from_restricted(&fixture.pool_governance)
                .expect("current projection");
        let lifecycle = PrivateSettlementPoolGovernanceLifecycleV1 {
            governance_revision: current.lifecycle.governance_revision + 1,
            activation_height: current
                .lifecycle
                .retirement_height
                .expect("fixture governance predecessor retires"),
            retirement_height: policy.body.retirement_height,
        };
        let replacement = PrivateSettlementPoolGovernanceV1::from_restricted_mapping(
            fixture.pool_governance.body.route,
            fixture.pool_governance.body.pool_id,
            fixture.pool_governance.body.asset_definition_id.clone(),
            fixture.pool_governance.body.asset_binding_salt,
            policy,
            lifecycle,
        )
        .expect("restricted replacement governance");
        current
            .with_replacement(PrivateSettlementPoolGovernanceProjectionV1 {
                version: replacement.body.version,
                route: replacement.body.route,
                pool_id: replacement.body.pool_id,
                asset_binding_commitment: replacement.body.asset_binding_commitment,
                audit_policy_digest: replacement.body.audit_policy_digest,
                audit_key_epoch: replacement.body.audit_key_epoch,
                lifecycle: replacement.body.lifecycle,
                governance_digest: replacement.governance_digest,
                prior_revisions: Vec::new(),
            })
            .expect("successor projection")
    }

    pub fn audit_approval(
        store: &PrivateSettlementFileSidecarStoreV1,
        fixture: &SidecarFixtureV1,
        digest: Hash,
        height: u64,
    ) -> PrivateSettlementAuditApprovalV1 {
        audit_approval_with_credentials(
            store,
            fixture,
            digest,
            height,
            &fixture.auditor,
            &fixture.hybrid,
            &fixture.signing,
        )
    }

    fn audit_approval_with_credentials(
        store: &PrivateSettlementFileSidecarStoreV1,
        fixture: &SidecarFixtureV1,
        digest: Hash,
        height: u64,
        auditor: &AccountId,
        hybrid: &HybridKeyPair,
        signing: &KeyPair,
    ) -> PrivateSettlementAuditApprovalV1 {
        let view = store
            .fetch_for_auditor(digest, auditor, height)
            .expect("auditor view");
        approve_private_settlement_leg_v1(
            &view,
            &fixture.pool_governance,
            height,
            auditor,
            hybrid.secret(),
            signing,
            &approve_all_audit_material,
        )
        .expect("auditor approval")
    }

    fn approve_all_audit_material(_: PrivateSettlementAuditEvaluationV1<'_>) -> bool {
        true
    }

    fn phase_certificate(
        fixture: &SidecarFixtureV1,
        phase: PrivateSettlementPhaseV1,
        prepared_bundle_digest: Hash,
    ) -> PrivateSettlementPhaseCertificateV1 {
        phase_certificate_for(
            &fixture.sidecar.manifest,
            &fixture.sidecar.payload.delta,
            &fixture.sidecar.authority,
            &fixture.validator_keys,
            phase,
            prepared_bundle_digest,
        )
    }

    fn phase_certificate_for(
        manifest: &AtomicPrivateSettlementV1,
        delta: &PrivateSettlementDeltaV1,
        authority: &PrivateSettlementCommitteeAuthorityV1,
        validator_keys: &[KeyPair],
        phase: PrivateSettlementPhaseV1,
        prepared_bundle_digest: Hash,
    ) -> PrivateSettlementPhaseCertificateV1 {
        let body = private_settlement_phase_body_v1(
            manifest,
            delta,
            authority,
            phase,
            prepared_bundle_digest,
        )
        .expect("phase body");
        let votes = validator_keys[..3]
            .iter()
            .map(|key| sign_private_settlement_phase_vote_v1(body, key).expect("phase vote"))
            .collect::<Vec<_>>();
        aggregate_private_settlement_phase_votes_v1(body, delta.leg_ordinal, authority, &votes)
            .expect("phase certificate")
    }

    fn stage_fixture(
        store: &PrivateSettlementFileSidecarStoreV1,
        fixture: &SidecarFixtureV1,
        digest: Hash,
    ) {
        store.store(fixture.sidecar.clone()).expect("store fixture");
        let approval = audit_approval(store, fixture, digest, 12);
        store
            .record_audited(digest, vec![approval.clone()], 12)
            .expect("durably audit fixture");
        let availability = store
            .durable_availability_evidence(digest)
            .expect("durable fixture availability");
        let verified = validated_private_settlement_leg_for_sidecar_test_v1(
            &fixture.sidecar.manifest,
            &fixture.sidecar.payload,
            &[approval],
            availability.evidence_digest(),
            12,
        );
        store
            .stage_verified(digest, verified, 12)
            .expect("durably stage fixture");
    }

    fn global_receipt_fixture(fixture: &SidecarFixtureV1) -> PrivateSettlementReceiptV1 {
        let second_manifest_leg = fixture.sidecar.manifest.legs[1];
        let second_delta =
            other_leg_delta_v1(&fixture.sidecar.manifest, &fixture.sidecar.payload.delta);
        let mut second_authority = fixture.sidecar.authority.clone();
        second_authority.route = second_manifest_leg.route;
        let local_prepare = phase_certificate(
            fixture,
            PrivateSettlementPhaseV1::Prepare,
            private_settlement_reserved_prepared_bundle_digest_v1(),
        );
        let second_prepare = phase_certificate_for(
            &fixture.sidecar.manifest,
            &second_delta,
            &second_authority,
            &fixture.validator_keys,
            PrivateSettlementPhaseV1::Prepare,
            private_settlement_reserved_prepared_bundle_digest_v1(),
        );
        let authorities = vec![fixture.sidecar.authority.clone(), second_authority.clone()];
        let authority_catalog = PrivateSettlementAuthorityCatalogV1::from_leg_authorities(
            &fixture.sidecar.manifest,
            &authorities,
        )
        .expect("fixture authority catalog");
        let prepared_bundle_digest = private_settlement_prepared_bundle_digest_v1(
            &fixture.sidecar.manifest,
            &authority_catalog,
            &[fixture.sidecar.payload.delta.clone(), second_delta.clone()],
            &[local_prepare.clone(), second_prepare.clone()],
        )
        .expect("prepared fixture bundle digest");
        let local_commit = phase_certificate(
            fixture,
            PrivateSettlementPhaseV1::Commit,
            prepared_bundle_digest,
        );
        let second_commit = phase_certificate_for(
            &fixture.sidecar.manifest,
            &second_delta,
            &second_authority,
            &fixture.validator_keys,
            PrivateSettlementPhaseV1::Commit,
            prepared_bundle_digest,
        );
        PrivateSettlementReceiptV1 {
            version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
            manifest: fixture.sidecar.manifest.clone(),
            authority_catalog,
            legs: vec![
                PrivateSettlementLegReceiptV1 {
                    delta: fixture.sidecar.payload.delta.clone(),
                    prepare: local_prepare,
                    commit: local_commit,
                },
                PrivateSettlementLegReceiptV1 {
                    delta: second_delta,
                    prepare: second_prepare,
                    commit: second_commit,
                },
            ],
            finalized_height: 15,
        }
    }

    fn commit_certified_fixture(
        store: &PrivateSettlementFileSidecarStoreV1,
        fixture: &SidecarFixtureV1,
        digest: Hash,
    ) -> PrivateSettlementReceiptV1 {
        stage_fixture(store, fixture, digest);
        let receipt = global_receipt_fixture(fixture);
        let local_leg = &receipt.legs[0];
        store
            .record_prepare_certificate(digest, local_leg.prepare.clone(), 13)
            .expect("durable fixture Prepare QC");
        store
            .record_commit_certificate(
                digest,
                local_leg.commit.clone(),
                local_leg.commit.body.prepared_bundle_digest,
                14,
            )
            .expect("durable fixture Commit QC");
        receipt
    }

    fn abort_receipt(
        fixture: &SidecarFixtureV1,
        finalized_height: u64,
        reason: PrivateSettlementAbortReasonV1,
    ) -> PrivateSettlementAbortReceiptV1 {
        PrivateSettlementAbortReceiptV1 {
            version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
            network_id: fixture.sidecar.manifest.network_id,
            bundle_id: fixture.sidecar.manifest.bundle_id,
            manifest_digest: fixture
                .sidecar
                .manifest
                .manifest_digest()
                .expect("fixture manifest digest"),
            finalized_height,
            reason,
        }
    }

    /// The armed process aborts inside `record_phase_certificate_v1`. The reopened store
    /// already holds the Prepare certificate, and nothing after it.
    #[cfg(unix)]
    #[test]
    fn process_cut_follows_the_durable_prepare_certificate() {
        use crate::private_settlement::process_cut::{Boundary, tests as process_cut};
        use std::{os::unix::process::ExitStatusExt as _, path::Path, process::Stdio};

        const CHILD: &str = "IROHA_SIDECAR_PROCESS_CUT_TEST_CHILD";
        let open = |root: &Path| {
            PrivateSettlementFileSidecarStoreV1::open(
                root.join("store"),
                PrivateSettlementSidecarStoreConfigV1::default(),
            )
            .unwrap()
        };
        if let Some(root) = std::env::var_os(CHILD) {
            let root = Path::new(&root);
            let fixture = sidecar_fixture();
            let digest = fixture.sidecar.payload_digest();
            fs::write(root.join("digest"), digest.as_ref()).unwrap();
            process_cut::arm(
                &root.join("control"),
                Boundary::PrepareQc,
                &fixture.sidecar.manifest.bundle_id,
            );
            let store = open(root);
            stage_fixture(&store, &fixture, digest);
            let prepare = global_receipt_fixture(&fixture).legs[0].prepare.clone();
            store
                .record_phase_certificate_v1(
                    digest,
                    prepare,
                    PrivateSettlementPhaseV1::Prepare,
                    private_settlement_reserved_prepared_bundle_digest_v1(),
                    13,
                )
                .unwrap();
            unreachable!("the armed process passed its boundary");
        }
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().canonicalize().unwrap();
        let (_, module) = module_path!().split_once("::").unwrap();
        let exact = format!("{module}::process_cut_follows_the_durable_prepare_certificate");
        let stopped = crate::unit_test_support::spawn_test_child(|| {
            std::process::Command::new(std::env::current_exe().unwrap())
                .args([exact.as_str(), "--exact", "--nocapture", "--test-threads=1"])
                .env(CHILD, &root)
                .env(process_cut::CONTROL_DIR, root.join("control"))
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
        })
        .unwrap()
        .wait_with_output()
        .unwrap();
        assert_eq!(
            stopped.status.signal(),
            Some(rustix::process::Signal::ABORT.as_raw()),
            "{}",
            String::from_utf8_lossy(&stopped.stderr)
        );
        let digest = fs::read(root.join("digest")).unwrap();
        let durable = open(&root)
            .read_record_v1(Hash::prehashed(digest.try_into().unwrap()))
            .unwrap();
        assert!(durable.prepare_certificate.is_some());
        assert!(durable.commit_certificate.is_none());
        assert_eq!(
            durable.lifecycle,
            PrivateSettlementSidecarLifecycleV1::Prepared
        );
    }

    #[test]
    fn configuration_and_lifecycle_are_closed() {
        assert_eq!(
            PrivateSettlementSidecarStoreConfigV1::new(0, 1),
            Err(PrivateSettlementSidecarStoreErrorV1::ConfigurationInvalid)
        );
        assert_eq!(
            PrivateSettlementSidecarStoreConfigV1::new(
                PRIVATE_SETTLEMENT_SIDECAR_HARD_MAX_RECORDS_V1 + 1,
                1,
            ),
            Err(PrivateSettlementSidecarStoreErrorV1::ConfigurationInvalid)
        );
        assert!(
            PrivateSettlementSidecarLifecycleV1::Collecting
                .permits(PrivateSettlementSidecarLifecycleV1::Aborted)
        );
        assert!(
            !PrivateSettlementSidecarLifecycleV1::Collecting
                .permits(PrivateSettlementSidecarLifecycleV1::Audited)
        );
        assert!(
            !PrivateSettlementSidecarLifecycleV1::Finalized
                .permits(PrivateSettlementSidecarLifecycleV1::Prepared)
        );
    }

    #[test]
    fn nullifier_and_output_reservations_are_exclusive_and_releasable() {
        let pool = PrivacyPoolIdV1::new([0xE1; 32]);
        let participant_route = route(1);
        let reservations = PrivateSettlementReservationKeysV1 {
            nullifiers: vec![
                (participant_route, pool, PrivacyNullifierV1::new([0xE3; 32])),
                (participant_route, pool, PrivacyNullifierV1::new([0xE4; 32])),
            ],
            output_commitments: vec![
                (
                    participant_route,
                    pool,
                    PrivacyCommitmentV1::new([0xE5; 32]),
                ),
                (
                    participant_route,
                    pool,
                    PrivacyCommitmentV1::new([0xE6; 32]),
                ),
                (
                    participant_route,
                    pool,
                    PrivacyCommitmentV1::new([0xE7; 32]),
                ),
            ],
        };
        let other_route_reservations = PrivateSettlementReservationKeysV1 {
            nullifiers: reservations
                .nullifiers
                .iter()
                .map(|(_, pool, nullifier)| (route(2), *pool, *nullifier))
                .collect(),
            output_commitments: reservations
                .output_commitments
                .iter()
                .map(|(_, pool, commitment)| (route(2), *pool, *commitment))
                .collect(),
        };
        let owner_a = Hash::new(b"bundle-a");
        let owner_b = Hash::new(b"bundle-b");
        let mut state = SidecarStoreStateV1 {
            inventory: InventoryIndex::default(),
            index: BTreeMap::new(),
            by_leg: BTreeMap::new(),
            provisional_index: BTreeMap::new(),
            provisional_by_leg: BTreeMap::new(),
            nullifier_reservations: BTreeMap::new(),
            output_reservations: BTreeMap::new(),
            pending: BTreeMap::new(),
            next_pending_ticket: 0,
            canonical_bytes: 0,
            accounting: SidecarAccountingV1::default(),
            priced: PricedCustodyIndexV1::default(),
            poisoned: false,
        };

        insert_reservations_v1(&mut state, owner_a, Some(&reservations))
            .expect("first reservation");
        assert_eq!(
            ensure_reservations_available_v1(&state, owner_b, Some(&reservations)),
            Err(PrivateSettlementSidecarStoreErrorV1::Conflict)
        );
        ensure_reservations_available_v1(&state, owner_b, Some(&other_route_reservations))
            .expect("identical opaque values in a different route are independent");
        remove_reservations_v1(&mut state, owner_a, Some(&reservations)).expect("terminal release");
        ensure_reservations_available_v1(&state, owner_b, Some(&reservations))
            .expect("released resources can be reserved by another bundle");
    }

    #[test]
    fn disjoint_legs_on_one_pool_reserve_together_and_shared_identifiers_conflict() {
        let pool = PrivacyPoolIdV1::new([0xE1; 32]);
        let participant_route = route(1);
        let reservations = |seed: u8| PrivateSettlementReservationKeysV1 {
            nullifiers: (0..2)
                .map(|slot| {
                    (
                        participant_route,
                        pool,
                        PrivacyNullifierV1::new(
                            [seed, slot, 0x31, 0x31].repeat(8).try_into().unwrap(),
                        ),
                    )
                })
                .collect(),
            output_commitments: (0..3)
                .map(|slot| {
                    (
                        participant_route,
                        pool,
                        PrivacyCommitmentV1::new(
                            [seed, slot, 0x32, 0x32].repeat(8).try_into().unwrap(),
                        ),
                    )
                })
                .collect(),
        };
        let mut state = SidecarStoreStateV1 {
            inventory: InventoryIndex::default(),
            index: BTreeMap::new(),
            by_leg: BTreeMap::new(),
            provisional_index: BTreeMap::new(),
            provisional_by_leg: BTreeMap::new(),
            nullifier_reservations: BTreeMap::new(),
            output_reservations: BTreeMap::new(),
            pending: BTreeMap::new(),
            next_pending_ticket: 0,
            canonical_bytes: 0,
            accounting: SidecarAccountingV1::default(),
            priced: PricedCustodyIndexV1::default(),
            poisoned: false,
        };
        insert_reservations_v1(&mut state, Hash::new(b"bundle-a"), Some(&reservations(1)))
            .expect("first leg reserves");
        // A second leg on the same pool that shares no nullifier or output reserves too:
        // there is no pool-head reservation to collide on.
        ensure_reservations_available_v1(&state, Hash::new(b"bundle-b"), Some(&reservations(2)))
            .expect("a disjoint leg on the same pool is available");
        insert_reservations_v1(&mut state, Hash::new(b"bundle-b"), Some(&reservations(2)))
            .expect("second leg reserves");
        // A leg sharing one nullifier with a reserved leg still conflicts.
        let mut double_spend = reservations(3);
        double_spend.nullifiers[1] = reservations(1).nullifiers[0];
        assert_eq!(
            ensure_reservations_available_v1(&state, Hash::new(b"bundle-c"), Some(&double_spend)),
            Err(PrivateSettlementSidecarStoreErrorV1::Conflict)
        );
        // So does one sharing an output commitment.
        let mut shared_output = reservations(4);
        shared_output.output_commitments[2] = reservations(2).output_commitments[0];
        assert_eq!(
            ensure_reservations_available_v1(&state, Hash::new(b"bundle-d"), Some(&shared_output)),
            Err(PrivateSettlementSidecarStoreErrorV1::Conflict)
        );
    }

    #[test]
    fn public_bundle_status_accepts_sparse_local_ordinals_after_restart() {
        let fixture = sidecar_fixture_with_threshold_and_ordinal(1, 1);
        assert_eq!(fixture.sidecar.payload.statement.leg_ordinal, 1);
        fixture
            .sidecar
            .validate()
            .expect("bound nonzero-ordinal sidecar");
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().join("restricted-sidecars");
        let store =
            PrivateSettlementFileSidecarStoreV1::open(&root, crate::private_settlement::sidecar_store::PrivateSettlementSidecarStoreConfigV1::default()).expect("store");
        store
            .store(fixture.sidecar.clone())
            .expect("store actual leg one");
        drop(store);
        let store =
            PrivateSettlementFileSidecarStoreV1::open(&root, crate::private_settlement::sidecar_store::PrivateSettlementSidecarStoreConfigV1::default()).expect("reopen");
        let status = store
            .public_bundle_status(fixture.sidecar.manifest.bundle_id, 12)
            .expect("sparse local subset");
        assert_eq!(status.manifest, fixture.sidecar.manifest);
        assert_eq!(status.durable_legs, 1);
        assert_eq!(
            status.lifecycle,
            PrivateSettlementSidecarLifecycleV1::Collecting
        );
        assert_eq!(status.lifecycle_height, fixture.sidecar.stored_at_height);
    }

    #[test]
    fn public_bundle_status_rejects_index_key_misbinding() {
        let fixture = sidecar_fixture_with_threshold_and_ordinal(1, 1);
        let temp = tempfile::tempdir().expect("tempdir");
        let store = PrivateSettlementFileSidecarStoreV1::open(
            temp.path().join("restricted-sidecars"),
            crate::private_settlement::sidecar_store::PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("store");
        store
            .store(fixture.sidecar.clone())
            .expect("store actual leg one");
        let bundle = fixture.sidecar.manifest.bundle_id;
        let digest = fixture.sidecar.payload_digest();
        for incorrect_ordinal in [0, 2] {
            let mut state = store.state.lock().expect("state");
            state.by_leg.remove(&(bundle, 1));
            state.by_leg.insert((bundle, incorrect_ordinal), digest);
            drop(state);
            assert_eq!(
                store.public_bundle_status(bundle, 12),
                Err(PrivateSettlementSidecarStoreErrorV1::Corrupt)
            );
            let mut state = store.state.lock().expect("state");
            state.by_leg.remove(&(bundle, incorrect_ordinal));
            state.by_leg.insert((bundle, 1), digest);
        }
        let wrong_bundle = hash(0xFE);
        store
            .state
            .lock()
            .expect("state")
            .by_leg
            .insert((wrong_bundle, 1), digest);
        assert_eq!(
            store.public_bundle_status(wrong_bundle, 12),
            Err(PrivateSettlementSidecarStoreErrorV1::Corrupt)
        );
    }

    #[test]
    fn missing_prepared_record_refuses_restart() {
        let fixture = sidecar_fixture();
        let digest = fixture.sidecar.payload_digest();
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("prepared");
        let config = PrivateSettlementSidecarStoreConfigV1::default();
        let store = PrivateSettlementFileSidecarStoreV1::open(&root, config).unwrap();
        stage_fixture(&store, &fixture, digest);
        assert_eq!(store.staged_lock_evidence_v1().unwrap().counts.total, 5);
        drop(store);
        fs::remove_file(root.join(sidecar_file_name_v1(digest))).unwrap();
        assert_eq!(
            PrivateSettlementFileSidecarStoreV1::open(&root, config)
                .expect_err("loss of an acknowledged Prepared record must refuse restart"),
            PrivateSettlementSidecarStoreErrorV1::Corrupt
        );
    }

    #[test]
    fn durable_access_restart_lifecycle_and_retention_are_fail_closed() {
        let fixture = sidecar_fixture();
        let digest = fixture.sidecar.payload_digest();
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().join("restricted-sidecars");
        let store = PrivateSettlementFileSidecarStoreV1::open(
            &root,
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("open store");
        assert_eq!(
            store.store(fixture.sidecar.clone()).expect("first store"),
            PrivateSettlementSidecarStoreOutcomeV1::Stored
        );
        assert_eq!(
            store
                .store(fixture.sidecar.clone())
                .expect("idempotent store"),
            PrivateSettlementSidecarStoreOutcomeV1::AlreadyStored
        );
        let bundle_status = store
            .public_bundle_status(fixture.sidecar.manifest.bundle_id, 12)
            .expect("public bundle status");
        assert_eq!(bundle_status.manifest, fixture.sidecar.manifest);
        assert_eq!(bundle_status.durable_legs, 1);
        assert_eq!(
            bundle_status.lifecycle,
            PrivateSettlementSidecarLifecycleV1::Collecting
        );
        assert_eq!(
            PrivateSettlementFileSidecarStoreV1::open(
                &root,
                PrivateSettlementSidecarStoreConfigV1::default(),
            )
            .expect_err("second live opener must fail"),
            PrivateSettlementSidecarStoreErrorV1::StoreAlreadyOpen
        );

        let committee = store
            .fetch_for_committee(digest, &fixture.validator, 12)
            .expect("committee fetch");
        assert_eq!(committee.proof, fixture.sidecar.payload.proof);
        let unknown_validator = PeerId::from(
            KeyPair::from_seed(vec![0xF1; 32], Algorithm::Ed25519)
                .public_key()
                .clone(),
        );
        assert_eq!(
            store.fetch_for_committee(digest, &unknown_validator, 12),
            Err(PrivateSettlementSidecarStoreErrorV1::Unavailable)
        );
        let auditor = store
            .fetch_for_auditor(digest, &fixture.auditor, 12)
            .expect("auditor fetch");
        assert_eq!(auditor.audit_capsule, fixture.sidecar.payload.audit_capsule);
        let unknown_auditor = AccountId::new(
            KeyPair::from_seed(vec![0xF2; 32], Algorithm::Ed25519)
                .public_key()
                .clone(),
        );
        assert_eq!(
            store.fetch_for_auditor(digest, &unknown_auditor, 12),
            Err(PrivateSettlementSidecarStoreErrorV1::Unavailable)
        );
        let approval = audit_approval(&store, &fixture, digest, 12);
        store
            .record_audited(digest, vec![approval.clone()], 12)
            .expect("record audited");
        assert_eq!(
            store
                .fetch_for_committee(digest, &fixture.validator, 12)
                .expect("audited committee view")
                .audit_approvals,
            vec![approval.clone()]
        );
        let availability = store
            .durable_availability_evidence(digest)
            .expect("durable availability evidence");
        let verified = validated_private_settlement_leg_for_sidecar_test_v1(
            &fixture.sidecar.manifest,
            &fixture.sidecar.payload,
            &[approval],
            availability.evidence_digest(),
            12,
        );
        store.stage_verified(digest, verified, 12).expect("stage");
        assert_eq!(store.prune(1_000).expect("in-flight prune"), 0);
        drop(store);

        let reopened = PrivateSettlementFileSidecarStoreV1::open(
            &root,
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("reopen");
        let committee = reopened
            .fetch_for_committee(digest, &fixture.validator, 20)
            .expect("recovered committee fetch");
        assert_eq!(
            committee.lifecycle,
            PrivateSettlementSidecarLifecycleV1::Prepared
        );
        let committee_debug = format!("{committee:?}");
        assert!(!committee_debug.contains("proof"));
        assert!(!committee_debug.contains(&hex::encode(&committee.proof)));
        let abort = abort_receipt(
            &fixture,
            21,
            PrivateSettlementAbortReasonV1::ParticipantRejected,
        );
        assert_eq!(
            reopened
                .reconcile_terminal_state(digest, None, Some(&abort), 21)
                .expect("authoritative abort"),
            PrivateSettlementReconciliationOutcomeV1::Aborted
        );
        assert_eq!(reopened.prune(120).expect("through-height retention"), 0);
        assert_eq!(reopened.prune(121).expect("retention prune"), 1);
        assert_eq!(
            reopened.fetch_for_committee(digest, &fixture.validator, 120),
            Err(PrivateSettlementSidecarStoreErrorV1::Unavailable)
        );
    }

    /// Custody obligations fall only through reconciliation and signed
    /// retention, across a restart, and the store reports none once drained.
    #[test]
    fn custody_obligations_count_unresolved_and_retained_records_until_retention_drains_them() {
        let fixture = sidecar_fixture();
        let digest = fixture.sidecar.payload_digest();
        let retention = fixture
            .sidecar
            .payload
            .availability
            .body
            .retention_until_height;
        // The other leg of the same bundle, signed here but never promoted.
        let unpromoted =
            provisional_material_fixture(&sidecar_fixture_with_threshold_and_ordinal(1, 1));
        // Both legs share the bundle's expiry and so its signed retention.
        assert_eq!(
            unpromoted.availability_body.retention_until_height,
            retention
        );
        let last_retention = retention;
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().join("restricted-sidecars");
        let store = PrivateSettlementFileSidecarStoreV1::open(
            &root,
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("open store");
        let empty = store.obligations_v1(12).expect("empty store obligations");
        assert!(empty.is_drained());
        assert_eq!(empty, PrivateSettlementSidecarObligationsV1::default());

        store
            .store(fixture.sidecar.clone())
            .expect("certified record");
        store
            .store_provisional_unverified_for_tests(unpromoted, 11)
            .expect("provisional record");
        let open = store.obligations_v1(12).expect("open obligations");
        assert_eq!(
            open,
            PrivateSettlementSidecarObligationsV1 {
                unresolved: 1,
                retained: 1,
                retained_until: Some(last_retention),
            }
        );
        assert!(!open.is_drained());
        // A nonterminal certified record stays owed past its retention:
        // pruning never removes it, so only reconciliation can resolve it.
        let past = store
            .obligations_v1(last_retention + 1)
            .expect("past-retention obligations");
        assert_eq!(past.unresolved, 1);
        assert_eq!(past.retained, 0);
        assert!(!past.is_drained());

        let abort = abort_receipt(
            &fixture,
            21,
            PrivateSettlementAbortReasonV1::ParticipantRejected,
        );
        assert_eq!(
            store
                .reconcile_terminal_state(digest, None, Some(&abort), 21)
                .expect("authoritative abort"),
            PrivateSettlementReconciliationOutcomeV1::Aborted
        );
        drop(store);
        let reopened = PrivateSettlementFileSidecarStoreV1::open(
            &root,
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("reopen");
        assert_eq!(
            reopened
                .obligations_v1(last_retention)
                .expect("retained obligations after restart"),
            PrivateSettlementSidecarObligationsV1 {
                unresolved: 0,
                retained: 2,
                retained_until: Some(last_retention),
            }
        );
        assert_eq!(
            reopened.prune(last_retention).expect("prune at retention"),
            0
        );
        // Past the last signed retention nothing is owed; pruning then
        // reclaims the records, and the drained count does not change.
        let drained = reopened
            .obligations_v1(last_retention + 1)
            .expect("drained obligations");
        assert!(drained.is_drained());
        assert_eq!(
            reopened.prune(last_retention + 1).expect("retention prune"),
            2
        );
        assert_eq!(
            reopened
                .obligations_v1(last_retention + 1)
                .expect("obligations after prune"),
            PrivateSettlementSidecarObligationsV1::default()
        );
    }

    #[test]
    fn multi_auditor_threshold_is_collected_canonically_across_restart() {
        let fixture = sidecar_fixture_with_threshold(2);
        let digest = fixture.sidecar.payload_digest();
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().join("multi-auditor-sidecars");
        let store = PrivateSettlementFileSidecarStoreV1::open(
            &root,
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("open store");
        store.store(fixture.sidecar.clone()).expect("store");

        let governance =
            PrivateSettlementPoolGovernanceProjectionV1::from_restricted(&fixture.pool_governance)
                .expect("governance projection");
        assert_eq!(
            store.auditor_material_v1(digest, 10),
            Err(PrivateSettlementSidecarStoreErrorV1::Unavailable)
        );
        let view = store
            .auditor_material_v1(digest, 12)
            .expect("exact target material");
        let authenticated_auditor =
            authorize_private_settlement_auditor_view_against_governance_v1(
                &governance,
                &fixture.sidecar.manifest.network_id,
                &fixture.sidecar.policy,
                fixture.signing.public_key(),
                12,
                view.clone(),
            )
            .expect("governed signing key resolves without caller-selected identity");
        assert_eq!(authenticated_auditor.auditor_id, fixture.auditor);
        assert_eq!(authenticated_auditor.access_policy, fixture.sidecar.policy);
        let authenticated_debug = format!("{authenticated_auditor:?}");
        assert!(!authenticated_debug.contains("auditor_id"));
        assert!(!authenticated_debug.contains(&fixture.auditor.to_string()));
        let unknown_signer = KeyPair::from_seed(vec![0xF4; 32], Algorithm::Ed25519);
        assert_eq!(
            authorize_private_settlement_auditor_view_against_governance_v1(
                &governance,
                &fixture.sidecar.manifest.network_id,
                &fixture.sidecar.policy,
                unknown_signer.public_key(),
                12,
                view,
            ),
            Err(PrivateSettlementSidecarStoreErrorV1::Unavailable)
        );

        let initial = store.public_status(digest, 12).expect("public status");
        assert_eq!(
            initial.lifecycle,
            PrivateSettlementSidecarLifecycleV1::Collecting
        );

        let first = audit_approval(&store, &fixture, digest, 12);
        let first_outcome = store
            .record_audit_approval(digest, first.clone(), 12)
            .expect("first approval is durable");
        assert_eq!(
            first_outcome,
            PrivateSettlementAuditCollectionOutcomeV1 {
                collected: 1,
                required: 2,
                newly_recorded: true,
                audited: false,
            }
        );
        assert_eq!(
            store
                .public_status(digest, 12)
                .expect("partial status")
                .lifecycle,
            PrivateSettlementSidecarLifecycleV1::Collecting
        );
        drop(store);

        let reopened = PrivateSettlementFileSidecarStoreV1::open(
            &root,
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("partial threshold survives restart");
        let partial = reopened
            .public_status(digest, 13)
            .expect("recovered status");
        assert_eq!(
            partial.lifecycle,
            PrivateSettlementSidecarLifecycleV1::Collecting
        );

        let second_credentials = fixture
            .additional_auditors
            .first()
            .expect("second auditor credentials");
        let second = audit_approval_with_credentials(
            &reopened,
            &fixture,
            digest,
            13,
            &second_credentials.auditor,
            &second_credentials.hybrid,
            &second_credentials.signing,
        );
        let second_outcome = reopened
            .record_audit_approval(digest, second.clone(), 13)
            .expect("threshold approval is durable");
        assert_eq!(second_outcome.collected, 2);
        assert_eq!(second_outcome.required, 2);
        assert!(second_outcome.newly_recorded);
        assert!(second_outcome.audited);

        let retry = reopened
            .record_audit_approval(digest, second, 13)
            .expect("exact retry is idempotent");
        assert!(!retry.newly_recorded);
        assert!(retry.audited);
        let committee = reopened
            .fetch_for_committee(digest, &fixture.validator, 13)
            .expect("committee sees canonical threshold evidence");
        assert_eq!(
            committee.lifecycle,
            PrivateSettlementSidecarLifecycleV1::Audited
        );
        assert_eq!(committee.audit_approvals.len(), 2);
        assert!(
            committee
                .audit_approvals
                .windows(2)
                .all(|pair| pair[0].body.auditor_id < pair[1].body.auditor_id)
        );
    }

    #[test]
    fn governed_auditor_access_uses_current_key_and_stable_historical_identity() {
        let mut fixture = sidecar_fixture();
        extend_sidecar_retention(&mut fixture, 600);
        let digest = fixture.sidecar.payload_digest();
        let temp = tempfile::tempdir().expect("tempdir");
        let store = PrivateSettlementFileSidecarStoreV1::open(
            temp.path().join("rotated-auditor-access"),
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("open store");
        store.store(fixture.sidecar.clone()).expect("store");

        let successor_signing = KeyPair::from_seed(vec![0xD1; 32], Algorithm::Ed25519);
        let mut successor_hybrid_rng =
            iroha_crypto::rng_from_seed_slice(b"successor auditor encryption key");
        let successor_hybrid =
            HybridKeyPair::generate(&mut successor_hybrid_rng).expect("successor hybrid key");
        let successor_policy = make_successor_policy(
            &fixture,
            fixture.auditor.clone(),
            &successor_signing,
            &successor_hybrid,
        );
        let successor_governance = successor_governance_projection(&fixture, &successor_policy);
        assert!(
            successor_policy.body.activation_height
                < successor_governance.lifecycle.activation_height,
            "a pre-activated restricted policy is selected only by the WSV governance revision"
        );
        let historical_view = store
            .auditor_material_v1(digest, 500)
            .expect("retained historical capsule");
        let historical = authorize_private_settlement_auditor_view_against_governance_v1(
            &successor_governance,
            &fixture.sidecar.manifest.network_id,
            &successor_policy,
            successor_signing.public_key(),
            500,
            historical_view.clone(),
        )
        .expect("same stable auditor may fetch the retained old wrapped capsule");
        assert_eq!(historical.auditor_id, fixture.auditor);
        assert_eq!(historical.access_policy, successor_policy);
        assert!(
            historical
                .view
                .audit_capsule
                .wrapped_deks
                .iter()
                .any(|wrapped| wrapped.auditor_id == historical.auditor_id)
        );

        let unavailable = PrivateSettlementSidecarStoreErrorV1::Unavailable;
        assert_eq!(
            authorize_private_settlement_auditor_view_against_governance_v1(
                &successor_governance,
                &fixture.sidecar.manifest.network_id,
                &successor_policy,
                fixture.signing.public_key(),
                500,
                historical_view.clone(),
            ),
            Err(unavailable),
            "the retired signing key cannot authenticate under the current WSV policy"
        );
        let mut wrong_route_view = historical_view.clone();
        wrong_route_view.statement.route = route(8);
        assert_eq!(
            authorize_private_settlement_auditor_view_against_governance_v1(
                &successor_governance,
                &fixture.sidecar.manifest.network_id,
                &successor_policy,
                successor_signing.public_key(),
                500,
                wrong_route_view,
            ),
            Err(unavailable),
            "a retained capsule from another route cannot inherit access"
        );
        let mut wrong_pool_view = historical_view.clone();
        wrong_pool_view.statement.pool_id = PrivacyPoolIdV1::new([0xEE; 32]);
        assert_eq!(
            authorize_private_settlement_auditor_view_against_governance_v1(
                &successor_governance,
                &fixture.sidecar.manifest.network_id,
                &successor_policy,
                successor_signing.public_key(),
                500,
                wrong_pool_view,
            ),
            Err(unavailable),
            "a retained capsule from another pool cannot inherit access"
        );

        let unrelated_signing = KeyPair::from_seed(vec![0xD2; 32], Algorithm::Ed25519);
        let unrelated_id = AccountId::new(unrelated_signing.public_key().clone());
        let mut unrelated_hybrid_rng =
            iroha_crypto::rng_from_seed_slice(b"unrelated successor encryption key");
        let unrelated_hybrid =
            HybridKeyPair::generate(&mut unrelated_hybrid_rng).expect("unrelated hybrid key");
        let unrelated_policy = make_successor_policy(
            &fixture,
            unrelated_id,
            &unrelated_signing,
            &unrelated_hybrid,
        );
        let unrelated_governance = successor_governance_projection(&fixture, &unrelated_policy);
        assert_eq!(
            authorize_private_settlement_auditor_view_against_governance_v1(
                &unrelated_governance,
                &fixture.sidecar.manifest.network_id,
                &successor_policy,
                successor_signing.public_key(),
                500,
                historical_view.clone(),
            ),
            Err(unavailable),
            "a full policy must match the exact active WSV policy digest and epoch"
        );
        assert_eq!(
            authorize_private_settlement_auditor_view_against_governance_v1(
                &unrelated_governance,
                &fixture.sidecar.manifest.network_id,
                &unrelated_policy,
                unrelated_signing.public_key(),
                500,
                historical_view,
            ),
            Err(unavailable),
            "a different stable auditor must not inherit historical capsule access"
        );
    }

    #[test]
    fn audited_prepare_commit_and_global_receipt_are_durable_and_typed() {
        let fixture = sidecar_fixture();
        let second_manifest_leg = fixture.sidecar.manifest.legs[1];
        let second_delta =
            other_leg_delta_v1(&fixture.sidecar.manifest, &fixture.sidecar.payload.delta);
        assert_eq!(
            fixture.sidecar.manifest.legs[1].delta_digest,
            second_delta.digest().expect("second delta digest")
        );

        let digest = fixture.sidecar.payload_digest();
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().join("typed-lifecycle-sidecars");
        let store = PrivateSettlementFileSidecarStoreV1::open(
            &root,
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("open store");
        store.store(fixture.sidecar.clone()).expect("store");
        let approval = audit_approval(&store, &fixture, digest, 12);
        store
            .record_audited(digest, vec![approval.clone()], 12)
            .expect("audited");
        let availability = store
            .durable_availability_evidence(digest)
            .expect("durable availability");
        let verified = validated_private_settlement_leg_for_sidecar_test_v1(
            &fixture.sidecar.manifest,
            &fixture.sidecar.payload,
            &[approval],
            availability.evidence_digest(),
            12,
        );
        store
            .stage_verified(digest, verified, 12)
            .expect("prepared");

        let mut second_authority = fixture.sidecar.authority.clone();
        second_authority.route = second_manifest_leg.route;
        let local_prepare = phase_certificate(
            &fixture,
            PrivateSettlementPhaseV1::Prepare,
            private_settlement_reserved_prepared_bundle_digest_v1(),
        );
        let second_prepare = phase_certificate_for(
            &fixture.sidecar.manifest,
            &second_delta,
            &second_authority,
            &fixture.validator_keys,
            PrivateSettlementPhaseV1::Prepare,
            private_settlement_reserved_prepared_bundle_digest_v1(),
        );
        let authorities = vec![fixture.sidecar.authority.clone(), second_authority.clone()];
        let authority_catalog = PrivateSettlementAuthorityCatalogV1::from_leg_authorities(
            &fixture.sidecar.manifest,
            &authorities,
        )
        .expect("fixture authority catalog");
        let prepared_bundle_digest = private_settlement_prepared_bundle_digest_v1(
            &fixture.sidecar.manifest,
            &authority_catalog,
            &[fixture.sidecar.payload.delta.clone(), second_delta.clone()],
            &[local_prepare.clone(), second_prepare.clone()],
        )
        .expect("prepared bundle digest");
        let barrier = private_settlement_prepare_barrier_v1(
            fixture.sidecar.manifest.clone(),
            &[fixture.sidecar.authority.clone(), second_authority.clone()],
            vec![fixture.sidecar.payload.delta.clone(), second_delta.clone()],
            vec![local_prepare.clone(), second_prepare.clone()],
        )
        .expect("complete Prepare barrier");
        assert_eq!(
            store.commit_phase_body(digest, &fixture.validator, &barrier, 13),
            Err(PrivateSettlementSidecarStoreErrorV1::InvalidTransition),
            "Commit must fail before the local Prepare QC is durable"
        );
        assert_eq!(local_prepare.signers_bitmap, 0b0111);
        let fourth_validator =
            PrivateSettlementPhaseSignerV1::new(fixture.validator_keys[3].clone())
                .expect("fourth committee phase signer");
        fourth_validator
            .persist_certificate(
                &store,
                &fixture.sidecar.manifest,
                digest,
                local_prepare.clone(),
                13,
            )
            .expect("a staged committee node may retain an exact QC it did not sign");
        let record_path = root.join(sidecar_file_name_v1(digest));
        let before_commit_vote = fs::read(&record_path).expect("read journal before Commit vote");
        let commit_body = store
            .commit_phase_body(digest, &fixture.validator, &barrier, 13)
            .expect("complete barrier and local Prepare QC admit Commit");
        let outside_validator = PeerId::from(
            KeyPair::from_seed(vec![0xD7; 32], Algorithm::BlsNormal)
                .public_key()
                .clone(),
        );
        assert_eq!(
            store.commit_phase_body(digest, &outside_validator, &barrier, 13),
            Err(PrivateSettlementSidecarStoreErrorV1::Unavailable),
            "a signer outside the exact local roster is indistinguishably unavailable"
        );
        assert_eq!(commit_body.prepared_bundle_digest, prepared_bundle_digest);
        assert_eq!(
            fs::read(&record_path).expect("read journal after Commit vote"),
            before_commit_vote,
            "Commit candidate construction is read-only"
        );
        drop(store);
        let store = PrivateSettlementFileSidecarStoreV1::open(
            &root,
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("reopen after durable Prepare QC");
        assert_eq!(
            store
                .commit_phase_body(digest, &fixture.validator, &barrier, 13)
                .expect("Prepare QC survives restart"),
            commit_body
        );
        let local_commit = phase_certificate(
            &fixture,
            PrivateSettlementPhaseV1::Commit,
            prepared_bundle_digest,
        );
        assert_eq!(
            store.record_commit_certificate(
                digest,
                local_commit.clone(),
                Hash::new(b"substituted prepared bundle"),
                14,
            ),
            Err(PrivateSettlementSidecarStoreErrorV1::InvalidTransition)
        );
        store
            .record_commit_certificate(digest, local_commit.clone(), prepared_bundle_digest, 14)
            .expect("commit QC");
        drop(store);
        let store = PrivateSettlementFileSidecarStoreV1::open(
            &root,
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("reopen after durable Commit QC");
        let commit_certified_record =
            fs::read(&record_path).expect("read Commit-certified journal");
        let sponsor_recovery = store
            .sponsor_phase_certificates(digest, fixture.sidecar.manifest.sponsor(), 15)
            .expect("exact sponsor recovers both durable QCs");
        assert_eq!(
            sponsor_recovery.prepare_certificate,
            Some(local_prepare.clone())
        );
        assert_eq!(
            sponsor_recovery.commit_certificate,
            Some(local_commit.clone())
        );
        assert_eq!(
            sponsor_recovery.lifecycle,
            PrivateSettlementSidecarLifecycleV1::CommitCertified
        );
        let wrong_sponsor = AccountId::new(
            KeyPair::from_seed(vec![0x3B; 32], Algorithm::Ed25519)
                .public_key()
                .clone(),
        );
        assert_eq!(
            store.sponsor_phase_certificates(digest, &wrong_sponsor, 15),
            Err(PrivateSettlementSidecarStoreErrorV1::Unavailable)
        );
        assert_eq!(
            store.sponsor_phase_certificates(
                digest,
                fixture.sidecar.manifest.sponsor(),
                fixture
                    .sidecar
                    .payload
                    .availability
                    .body
                    .retention_until_height
                    + 1,
            ),
            Err(PrivateSettlementSidecarStoreErrorV1::Unavailable)
        );
        store
            .record_prepare_certificate(digest, local_prepare.clone(), 15)
            .expect("exact Prepare QC replay survives restart after Commit certification");
        assert_eq!(
            store
                .public_status(digest, 15)
                .expect("Commit-certified replay status")
                .lifecycle,
            PrivateSettlementSidecarLifecycleV1::CommitCertified,
            "replaying older phase evidence must not regress lifecycle"
        );
        assert_eq!(
            fs::read(&record_path).expect("read journal after exact Prepare QC replay"),
            commit_certified_record,
            "exact Prepare QC replay after Commit certification must be write-free"
        );
        let alternate_prepare_votes = fixture.validator_keys[1..]
            .iter()
            .map(|key| {
                sign_private_settlement_phase_vote_v1(local_prepare.body, key)
                    .expect("alternate Prepare vote")
            })
            .collect::<Vec<_>>();
        let alternate_prepare = aggregate_private_settlement_phase_votes_v1(
            local_prepare.body,
            local_prepare.authority_catalog_index,
            &fixture.sidecar.authority,
            &alternate_prepare_votes,
        )
        .expect("quorum-equivalent Prepare QC");
        assert_ne!(alternate_prepare, local_prepare);
        let mut recovered_barrier = barrier.clone();
        recovered_barrier.prepare_certificates[0] = alternate_prepare.clone();
        assert_eq!(
            store
                .commit_phase_body(digest, &fixture.validator, &recovered_barrier, 15)
                .expect("quorum-equivalent barrier admits Commit after recovery"),
            commit_body,
            "Commit identity must not depend on the recovered Prepare signer subset"
        );
        store
            .record_prepare_certificate(digest, alternate_prepare.clone(), 15)
            .expect("quorum-equivalent Prepare replay survives restart");
        assert_eq!(
            fs::read(&record_path).expect("read journal after equivalent Prepare QC replay"),
            commit_certified_record,
            "quorum-equivalent Prepare QC replay must be write-free"
        );
        let alternate_commit_votes = fixture.validator_keys[1..]
            .iter()
            .map(|key| {
                sign_private_settlement_phase_vote_v1(local_commit.body, key)
                    .expect("alternate Commit vote")
            })
            .collect::<Vec<_>>();
        let alternate_commit = aggregate_private_settlement_phase_votes_v1(
            local_commit.body,
            local_commit.authority_catalog_index,
            &fixture.sidecar.authority,
            &alternate_commit_votes,
        )
        .expect("quorum-equivalent Commit QC");
        assert_ne!(alternate_commit, local_commit);
        store
            .record_commit_certificate(digest, alternate_commit.clone(), prepared_bundle_digest, 15)
            .expect("quorum-equivalent Commit replay survives restart");
        assert_eq!(
            fs::read(&record_path).expect("read journal after equivalent Commit QC replay"),
            commit_certified_record,
            "quorum-equivalent Commit QC replay must be write-free"
        );
        let second_commit = phase_certificate_for(
            &fixture.sidecar.manifest,
            &second_delta,
            &second_authority,
            &fixture.validator_keys,
            PrivateSettlementPhaseV1::Commit,
            prepared_bundle_digest,
        );
        let receipt = PrivateSettlementReceiptV1 {
            version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
            manifest: fixture.sidecar.manifest.clone(),
            authority_catalog,
            legs: vec![
                PrivateSettlementLegReceiptV1 {
                    delta: fixture.sidecar.payload.delta.clone(),
                    prepare: alternate_prepare,
                    commit: alternate_commit,
                },
                PrivateSettlementLegReceiptV1 {
                    delta: second_delta,
                    prepare: second_prepare,
                    commit: second_commit,
                },
            ],
            finalized_height: 15,
        };
        store
            .finalize_with_receipt(digest, &receipt)
            .expect("global finality");
        store
            .finalize_with_receipt(digest, &receipt)
            .expect("idempotent global finality");
        assert_eq!(
            store
                .fetch_for_committee(digest, &fixture.validator, 15)
                .expect("finalized view")
                .lifecycle,
            PrivateSettlementSidecarLifecycleV1::Finalized
        );
        drop(store);

        let reopened = PrivateSettlementFileSidecarStoreV1::open(
            &root,
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("restart reconciliation");
        assert_eq!(
            reopened
                .fetch_for_committee(digest, &fixture.validator, 16)
                .expect("restarted finalized view")
                .lifecycle,
            PrivateSettlementSidecarLifecycleV1::Finalized
        );
    }

    #[test]
    fn reconciliation_page_reports_an_empty_store_only_after_checking_health() {
        let temp = tempfile::tempdir().expect("tempdir");
        let store = PrivateSettlementFileSidecarStoreV1::open(
            &temp.path().join("idle"),
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("open store");
        let page = store.reconciliation_page(None, 1).expect("empty store");
        assert!(page.store_empty);
        assert!(page.candidates.is_empty());
        assert!(page.next_cursor.is_none());
        store.state.lock().expect("store state").poisoned = true;
        assert_eq!(
            store.reconciliation_page(None, 1),
            Err(PrivateSettlementSidecarStoreErrorV1::Backend)
        );
    }

    #[test]
    fn finality_reconciliation_is_exact_idempotent_restart_safe_and_releases_reservations() {
        let fixture = sidecar_fixture();
        let digest = fixture.sidecar.payload_digest();
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().join("receipt-reconciliation-sidecars");
        let store = PrivateSettlementFileSidecarStoreV1::open(
            &root,
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("open store");
        let receipt = commit_certified_fixture(&store, &fixture, digest);
        let page = store
            .reconciliation_page(None, 1)
            .expect("bounded startup page");
        assert_eq!(page.candidates.len(), 1);
        assert_eq!(page.candidates[0].payload_digest, digest);
        assert_eq!(page.candidates[0].bundle_id, receipt.manifest.bundle_id);
        assert_eq!(
            page.candidates[0].lifecycle,
            Some(PrivateSettlementSidecarLifecycleV1::CommitCertified)
        );
        assert!(
            store
                .state
                .lock()
                .expect("store state")
                .nullifier_reservations
                .values()
                .any(|owner| *owner == digest),
            "CommitCertified must retain its staged nullifier reservations"
        );
        let record_path = root.join(sidecar_file_name_v1(digest));
        let before_reconciliation = fs::read(&record_path).expect("read CommitCertified record");
        let ambiguous_abort = abort_receipt(
            &fixture,
            14,
            PrivateSettlementAbortReasonV1::ParticipantRejected,
        );
        assert_eq!(
            store.reconcile_terminal_state(digest, Some(&receipt), Some(&ambiguous_abort), 15,),
            Err(PrivateSettlementSidecarStoreErrorV1::Conflict)
        );
        assert_eq!(
            fs::read(&record_path).expect("read after ambiguous WSV terminal rows"),
            before_reconciliation
        );

        // Simulate a crash after immutable WSV finality but before the local
        // sidecar transition by reopening only after the receipt exists.
        drop(store);
        let reopened = PrivateSettlementFileSidecarStoreV1::open(
            &root,
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("reopen after finality gap");
        assert_eq!(
            reopened
                .reconcile_terminal_state(digest, Some(&receipt), None, 15)
                .expect("reconcile exact WSV receipt"),
            PrivateSettlementReconciliationOutcomeV1::Finalized
        );
        let finalized_bytes = fs::read(&record_path).expect("read finalized record");
        assert_ne!(finalized_bytes, before_reconciliation);
        assert!(
            reopened
                .state
                .lock()
                .expect("reopened state")
                .nullifier_reservations
                .values()
                .all(|owner| *owner != digest),
            "reservation release occurs only after the terminal record is durable"
        );

        assert_eq!(
            reopened
                .reconcile_terminal_state(digest, Some(&receipt), None, 20)
                .expect("exact receipt retry"),
            PrivateSettlementReconciliationOutcomeV1::Finalized
        );
        assert_eq!(
            fs::read(&record_path).expect("read idempotent finalized record"),
            finalized_bytes
        );
        let mut substituted = receipt.clone();
        substituted.finalized_height += 1;
        assert_eq!(
            reopened.reconcile_terminal_state(digest, Some(&substituted), None, 20),
            Err(PrivateSettlementSidecarStoreErrorV1::Conflict)
        );
        assert_eq!(
            fs::read(&record_path).expect("read after substituted receipt"),
            finalized_bytes,
            "a substituted globally valid receipt must not rewrite local finality"
        );
        let complete_page = reopened
            .reconciliation_page(None, 1)
            .expect("terminal page");
        assert!(complete_page.candidates.is_empty());
        assert!(!complete_page.store_empty, "terminal custody needs pruning");
        assert!(complete_page.next_cursor.is_none());
        drop(reopened);

        let restarted = PrivateSettlementFileSidecarStoreV1::open(
            &root,
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("restart finalized store");
        assert_eq!(
            restarted
                .reconcile_terminal_state(digest, Some(&receipt), None, 21)
                .expect("receipt survives another restart"),
            PrivateSettlementReconciliationOutcomeV1::Finalized
        );
        assert_eq!(
            fs::read(record_path).expect("read twice-restarted record"),
            finalized_bytes
        );
    }

    #[test]
    fn exact_global_receipt_recovers_every_valid_local_prefix() {
        let fixture = sidecar_fixture();
        let digest = fixture.sidecar.payload_digest();
        let receipt = global_receipt_fixture(&fixture);
        let temp = tempfile::tempdir().expect("tempdir");

        let collecting_root = temp.path().join("collecting-receipt-recovery");
        let collecting = PrivateSettlementFileSidecarStoreV1::open(
            &collecting_root,
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("open collecting store");
        collecting
            .store(fixture.sidecar.clone())
            .expect("store collecting fixture");
        assert_eq!(
            collecting
                .reconcile_terminal_state(digest, Some(&receipt), None, 15)
                .expect("receipt recovers Collecting prefix"),
            PrivateSettlementReconciliationOutcomeV1::Finalized
        );
        drop(collecting);
        let collecting_restarted = PrivateSettlementFileSidecarStoreV1::open(
            &collecting_root,
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("restart collecting-prefix finality");
        assert_eq!(
            collecting_restarted
                .public_status(digest, 16)
                .expect("collecting-prefix terminal status")
                .lifecycle,
            PrivateSettlementSidecarLifecycleV1::Finalized
        );

        let audited_root = temp.path().join("audited-receipt-recovery");
        let audited = PrivateSettlementFileSidecarStoreV1::open(
            &audited_root,
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("open audited store");
        audited
            .store(fixture.sidecar.clone())
            .expect("store audited fixture");
        let approval = audit_approval(&audited, &fixture, digest, 12);
        audited
            .record_audited(digest, vec![approval], 12)
            .expect("durably audit fixture");
        assert_eq!(
            audited
                .reconcile_terminal_state(digest, Some(&receipt), None, 15)
                .expect("receipt recovers Audited prefix"),
            PrivateSettlementReconciliationOutcomeV1::Finalized
        );
        drop(audited);
        let audited_restarted = PrivateSettlementFileSidecarStoreV1::open(
            &audited_root,
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("restart audited-prefix finality");
        assert_eq!(
            audited_restarted
                .public_status(digest, 16)
                .expect("audited-prefix terminal status")
                .lifecycle,
            PrivateSettlementSidecarLifecycleV1::Finalized
        );

        let prepared_root = temp.path().join("prepared-receipt-recovery");
        let prepared = PrivateSettlementFileSidecarStoreV1::open(
            &prepared_root,
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("open prepared store");
        stage_fixture(&prepared, &fixture, digest);
        assert!(
            prepared
                .state
                .lock()
                .expect("prepared state")
                .nullifier_reservations
                .values()
                .any(|owner| *owner == digest)
        );
        assert_eq!(
            prepared
                .reconcile_terminal_state(digest, Some(&receipt), None, 15)
                .expect("receipt recovers Prepared prefix without a local QC"),
            PrivateSettlementReconciliationOutcomeV1::Finalized
        );
        assert!(
            prepared
                .state
                .lock()
                .expect("prepared terminal state")
                .nullifier_reservations
                .values()
                .all(|owner| *owner != digest)
        );
        drop(prepared);
        let prepared_restarted = PrivateSettlementFileSidecarStoreV1::open(
            &prepared_root,
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("restart prepared-prefix finality");
        let recovered = prepared_restarted
            .fetch_for_committee(digest, &fixture.validator, 16)
            .expect("prepared-prefix terminal record");
        assert_eq!(
            recovered.lifecycle,
            PrivateSettlementSidecarLifecycleV1::Finalized
        );
        assert!(
            recovered.audit_approvals.len()
                >= usize::from(fixture.sidecar.policy.body.min_approvals)
        );
    }

    #[test]
    fn authoritative_terminal_markers_override_delayed_valid_local_prefixes() {
        let fixture = sidecar_fixture();
        let digest = fixture.sidecar.payload_digest();
        let receipt = global_receipt_fixture(&fixture);
        let delayed_height = receipt.finalized_height + 1;
        let temp = tempfile::tempdir().expect("tempdir");

        let receipt_root = temp.path().join("delayed-prefix-receipt-recovery");
        let receipt_store = PrivateSettlementFileSidecarStoreV1::open(
            &receipt_root,
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("open delayed receipt store");
        stage_fixture(&receipt_store, &fixture, digest);
        receipt_store
            .record_prepare_certificate(digest, receipt.legs[0].prepare.clone(), delayed_height)
            .expect("persist delayed local Prepare after global finality");
        assert_eq!(
            receipt_store
                .public_status(digest, delayed_height)
                .expect("delayed receipt prefix")
                .lifecycle_height,
            delayed_height
        );
        assert_eq!(
            receipt_store
                .reconcile_terminal_state(digest, Some(&receipt), None, delayed_height)
                .expect("older exact receipt overrides delayed local prefix"),
            PrivateSettlementReconciliationOutcomeV1::Finalized
        );
        let receipt_status = receipt_store
            .public_status(digest, delayed_height)
            .expect("reconciled delayed receipt status");
        assert_eq!(
            receipt_status.lifecycle,
            PrivateSettlementSidecarLifecycleV1::Finalized
        );
        assert_eq!(receipt_status.lifecycle_height, delayed_height);
        assert!(
            receipt_store
                .state
                .lock()
                .expect("delayed receipt state")
                .nullifier_reservations
                .values()
                .all(|owner| *owner != digest)
        );

        let abort_root = temp.path().join("delayed-prefix-abort-recovery");
        let abort_store = PrivateSettlementFileSidecarStoreV1::open(
            &abort_root,
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("open delayed abort store");
        stage_fixture(&abort_store, &fixture, digest);
        abort_store
            .record_prepare_certificate(digest, receipt.legs[0].prepare.clone(), delayed_height)
            .expect("persist delayed local Prepare before observing abort");
        let abort = abort_receipt(
            &fixture,
            receipt.finalized_height,
            PrivateSettlementAbortReasonV1::ParticipantRejected,
        );
        assert_eq!(
            abort_store
                .reconcile_terminal_state(digest, None, Some(&abort), delayed_height)
                .expect("older exact abort overrides delayed local prefix"),
            PrivateSettlementReconciliationOutcomeV1::Aborted
        );
        let abort_status = abort_store
            .public_status(digest, delayed_height)
            .expect("reconciled delayed abort status");
        assert_eq!(
            abort_status.lifecycle,
            PrivateSettlementSidecarLifecycleV1::Aborted
        );
        assert_eq!(abort_status.lifecycle_height, delayed_height);
        assert!(
            abort_store
                .state
                .lock()
                .expect("delayed abort state")
                .nullifier_reservations
                .values()
                .all(|owner| *owner != digest)
        );
        drop(abort_store);
        let abort_restarted = PrivateSettlementFileSidecarStoreV1::open(
            &abort_root,
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("restart delayed abort recovery");
        assert_eq!(
            abort_restarted
                .reconcile_terminal_state(digest, None, Some(&abort), delayed_height + 1)
                .expect("delayed abort recovery is idempotent after restart"),
            PrivateSettlementReconciliationOutcomeV1::Aborted
        );
    }

    #[test]
    fn committee_reads_refuse_outside_keys_from_the_index_before_reading_the_record() {
        let fixture = sidecar_fixture();
        let digest = fixture.sidecar.payload_digest();
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().join("committee-index-sidecars");
        let store = PrivateSettlementFileSidecarStoreV1::open(
            &root,
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("open store");
        store
            .store(fixture.sidecar.clone())
            .expect("store fixture leg");
        // Damage the durable record so that any read of it reports corruption.
        fs::write(root.join(sidecar_file_name_v1(digest)), b"damaged")
            .expect("overwrite durable record");
        let outside = PeerId::from(
            KeyPair::from_seed(vec![0xF3; 32], Algorithm::Ed25519)
                .public_key()
                .clone(),
        );
        assert_eq!(
            store.fetch_for_committee(digest, &outside, 12).err(),
            Some(PrivateSettlementSidecarStoreErrorV1::Unavailable),
            "an outside key is refused from the index without reading the record"
        );
        assert_eq!(
            store
                .fetch_for_committee(digest, &fixture.validator, 12)
                .err(),
            Some(PrivateSettlementSidecarStoreErrorV1::Corrupt),
            "a committee member's read does reach the record"
        );
    }

    #[test]
    fn sponsor_recovery_refuses_another_account_from_the_index_before_reading_the_record() {
        let fixture = sidecar_fixture();
        let digest = fixture.sidecar.payload_digest();
        let sponsor = fixture.sidecar.manifest.sponsor().clone();
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().join("sponsor-index-sidecars");
        let store = PrivateSettlementFileSidecarStoreV1::open(
            &root,
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("open store");
        store
            .store(fixture.sidecar.clone())
            .expect("store fixture leg");
        assert!(
            store
                .sponsor_phase_certificates(digest, &sponsor, 12)
                .is_ok(),
            "the sponsor recovers its own record"
        );
        // Damage the durable record so that any read of it reports corruption.
        fs::write(root.join(sidecar_file_name_v1(digest)), b"damaged")
            .expect("overwrite durable record");
        let other = AccountId::new(
            KeyPair::from_seed(vec![0xF4; 32], Algorithm::Ed25519)
                .public_key()
                .clone(),
        );
        assert_eq!(
            store.sponsor_phase_certificates(digest, &other, 12).err(),
            Some(PrivateSettlementSidecarStoreErrorV1::Unavailable),
            "another account is refused from the index without reading the record"
        );
        assert_eq!(
            store
                .sponsor_phase_certificates(Hash::new(b"unknown recovery digest"), &other, 12)
                .err(),
            Some(PrivateSettlementSidecarStoreErrorV1::Unavailable),
            "the refusal is the same as for an unknown digest"
        );
        assert_eq!(
            store.sponsor_phase_certificates(digest, &sponsor, 12).err(),
            Some(PrivateSettlementSidecarStoreErrorV1::Corrupt),
            "the sponsor's read does reach the record"
        );
    }

    #[test]
    fn a_write_after_the_reconciliation_snapshot_makes_the_observation_stale_not_a_failure() {
        let fixture = sidecar_fixture_with_threshold(2);
        let digest = fixture.sidecar.payload_digest();
        let temp = tempfile::tempdir().expect("temporary parent");
        let root = temp.path().join("stale-observation");
        let store = PrivateSettlementFileSidecarStoreV1::open(
            &root,
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("open store");
        store
            .store(fixture.sidecar.clone())
            .expect("store collecting sidecar");
        // The reconciler snapshots committed state at H, which holds no
        // terminal row for the bundle.
        let snapshot_height = fixture.sidecar.stored_at_height;
        // Before it reconciles, an authorized approval completes from a view
        // at H + 1 and advances the record's local lifecycle height.
        let approval = audit_approval(&store, &fixture, digest, snapshot_height + 1);
        store
            .record_audit_approval(digest, approval, snapshot_height + 1)
            .expect("record an approval at H + 1");
        let path = root.join(sidecar_file_name_v1(digest));
        let written = fs::read(&path).expect("read the record after the H + 1 write");
        assert_eq!(
            store.reconcile_committed_state_v1(digest, None, None, snapshot_height),
            Ok(PrivateSettlementReconciliationOutcomeV1::StaleObservation)
        );
        assert_eq!(
            fs::read(&path).expect("read after the stale observation"),
            written
        );
        // The exact-row entry point still refuses a height below the record's.
        assert_eq!(
            store.reconcile_terminal_state(digest, None, None, snapshot_height),
            Err(PrivateSettlementSidecarStoreErrorV1::InvalidTransition)
        );
        // A resnapshot at H + 1 classifies the record normally, and expiry
        // still applies once its height passes.
        assert_eq!(
            store.reconcile_committed_state_v1(digest, None, None, snapshot_height + 1),
            Ok(PrivateSettlementReconciliationOutcomeV1::Pending)
        );
        assert_eq!(
            store.reconcile_committed_state_v1(
                digest,
                None,
                None,
                fixture.sidecar.manifest.expiry_height + 1
            ),
            Ok(PrivateSettlementReconciliationOutcomeV1::Expired)
        );
    }

    #[test]
    fn a_receipt_for_the_exact_provisional_material_releases_only_its_sponsor_charge() {
        let fixture = sidecar_fixture();
        let material = provisional_material_fixture(&fixture);
        let digest = material.availability_body.payload_digest;
        let sponsor = material.manifest.sponsor().clone();
        let retention = material.availability_body.retention_until_height;
        let receipt = global_receipt_fixture(&fixture);
        let temp = tempfile::tempdir().expect("temporary parent");
        let root = temp.path().join("provisional-release");
        let store = PrivateSettlementFileSidecarStoreV1::open(
            &root,
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("open store");
        // This validator signed a share but never received the promotion.
        assert_eq!(
            store.store_provisional_unverified_for_tests(material.clone(), 11),
            Ok(PrivateSettlementSidecarStoreOutcomeV1::Stored)
        );
        let charged = store.accounting_v1();
        assert_eq!(charged.unbound(&sponsor).records, 1);
        let page = store
            .reconciliation_page(None, 1)
            .expect("open-charge page");
        assert_eq!(page.candidates.len(), 1);
        assert_eq!(page.candidates[0].payload_digest, digest);
        assert_eq!(page.candidates[0].lifecycle, None);

        // No row keeps the charge. A receipt whose certificates do not verify
        // (here an altered manifest under the original certificates) is
        // refused and records nothing, so the record stays on the page.
        assert_eq!(
            store.reconcile_committed_state_v1(digest, None, None, 15),
            Ok(PrivateSettlementReconciliationOutcomeV1::Pending)
        );
        let mut variant = receipt.clone();
        variant.manifest.expiry_height += 1;
        assert_eq!(
            store.reconcile_committed_state_v1(digest, Some(&variant), None, 15),
            Err(PrivateSettlementSidecarStoreErrorV1::InvalidTransition)
        );
        assert_eq!(store.accounting_v1(), charged);
        assert_eq!(
            store
                .reconciliation_page(None, 1)
                .expect("page after a refused receipt")
                .candidates
                .len(),
            1
        );

        // The receipt for this exact material ends the charge, keeps the
        // record live and its bytes, and is idempotent.
        assert_eq!(
            store.reconcile_committed_state_v1(digest, Some(&receipt), None, 15),
            Ok(PrivateSettlementReconciliationOutcomeV1::Finalized)
        );
        let released = store.accounting_v1();
        assert_eq!(released.unbound(&sponsor), SidecarUsageV1::default());
        assert_eq!(released.live_records, charged.live_records);
        assert_eq!(
            store.reconcile_committed_state_v1(digest, Some(&receipt), None, 16),
            Ok(PrivateSettlementReconciliationOutcomeV1::Finalized)
        );
        let page = store.reconciliation_page(None, 1).expect("released page");
        assert!(page.candidates.is_empty());
        assert!(!page.store_empty, "provisional custody needs pruning");
        drop(store);

        // Reopening rebuilds the release from the durable marker; the bytes
        // stay until the signed retention passes.
        let reopened = PrivateSettlementFileSidecarStoreV1::open(
            &root,
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("reopen store");
        assert_eq!(reopened.accounting_v1(), released);
        assert_eq!(reopened.prune(retention).expect("prune at retention"), 0);
        assert_eq!(
            reopened.prune(retention + 1).expect("prune past retention"),
            1
        );
        assert_eq!(reopened.accounting_v1().live_records, 0);
    }

    /// `fixture`'s leg 0 sidecar with the same availability body certified by
    /// another valid quorum: the validators whose bits are set in
    /// `signers_bitmap`. Its final manifest differs only in that leg's
    /// availability-certificate digest.
    fn recertified_sidecar(
        fixture: &SidecarFixtureV1,
        signers_bitmap: u8,
    ) -> PrivateSettlementRestrictedSidecarV1 {
        let mut sidecar = fixture.sidecar.clone();
        let preimage = sidecar
            .payload
            .availability
            .signature_preimage()
            .expect("availability preimage");
        let (signed_bitmap, quorum_signature) =
            crate::private_settlement::protocol::quorum_signature_for_tests_v1(
                fixture
                    .validator_keys
                    .iter()
                    .enumerate()
                    .filter(|(index, _)| signers_bitmap & (1_u8 << *index) != 0),
                &preimage,
            );
        assert_eq!(signed_bitmap, signers_bitmap);
        sidecar.payload.availability.signers_bitmap = signers_bitmap;
        sidecar.payload.availability.quorum_signature = quorum_signature;
        sidecar.manifest.legs[0].availability_certificate_digest = sidecar
            .payload
            .availability
            .digest()
            .expect("availability digest");
        sidecar.validate().expect("recertified sidecar");
        sidecar
    }

    #[test]
    fn a_finality_release_survives_late_promotion_under_any_valid_certificate_and_restart() {
        let fixture = sidecar_fixture();
        let material = provisional_material_fixture(&fixture);
        let digest = material.availability_body.payload_digest;
        let sponsor = material.manifest.sponsor().clone();
        let expiry = material.manifest.expiry_height;
        let receipt = global_receipt_fixture(&fixture);
        let alternate = recertified_sidecar(&fixture, 0b1110);
        assert_eq!(
            alternate.payload.availability.body,
            fixture.sidecar.payload.availability.body
        );
        assert_ne!(alternate.manifest, receipt.manifest);
        let other_leg =
            provisional_material_fixture(&sidecar_fixture_with_threshold_and_ordinal(1, 1));
        assert_eq!(other_leg.manifest.sponsor(), &sponsor);
        let config = PrivateSettlementSidecarStoreConfigV1::default()
            .with_sponsor_quota(1, 1 << 30)
            .expect("one-record sponsor quota");
        let temp = tempfile::tempdir().expect("temporary parent");
        for (label, promoted) in [
            ("winning", fixture.sidecar.clone()),
            ("alternate", alternate),
        ] {
            let root = temp.path().join(label);
            let store =
                PrivateSettlementFileSidecarStoreV1::open(&root, config).expect("open store");
            assert_eq!(
                store.store_provisional_unverified_for_tests(material.clone(), 11),
                Ok(PrivateSettlementSidecarStoreOutcomeV1::Stored)
            );
            // This validator missed promotion; finality releases the charge.
            assert_eq!(
                store.reconcile_committed_state_v1(digest, Some(&receipt), None, 15),
                Ok(PrivateSettlementReconciliationOutcomeV1::Finalized)
            );
            assert_eq!(
                store.accounting_v1().unbound(&sponsor),
                SidecarUsageV1::default()
            );
            // The sponsor reuses the freed slot of its one-record quota.
            assert_eq!(
                store.store_provisional_unverified_for_tests(other_leg.clone(), 11),
                Ok(PrivateSettlementSidecarStoreOutcomeV1::Stored)
            );
            let reused = store.accounting_v1();
            assert_eq!(reused.unbound(&sponsor).records, 1);

            // A late promotion keeps the release, whichever valid certificate
            // it presents.
            let provisional_path = root.join(provisional_file_name_v1(digest));
            let provisional_bytes = fs::read(&provisional_path).expect("released provisional");
            assert_eq!(
                store.promote(promoted.clone()),
                Ok(PrivateSettlementSidecarStoreOutcomeV1::Stored),
                "{label} promotion"
            );
            assert_eq!(store.accounting_v1(), reused, "{label} promotion");

            // Crash point: the promoted record committed, the provisional
            // deletion did not. Reopening keeps the release.
            store
                .persist_named_record_v1(
                    &provisional_file_name_v1(digest),
                    &provisional_bytes,
                    false,
                )
                .expect("restore the provisional file of the interrupted promotion");
            drop(store);
            let reopened =
                PrivateSettlementFileSidecarStoreV1::open(&root, config).expect("reopen store");
            assert!(!provisional_path.exists());
            assert_eq!(reopened.accounting_v1(), reused, "{label} restart");

            // Reconciliation finalizes the winning manifest and lets the
            // alternate one expire; neither reinstates the charge.
            let at_receipt =
                reopened.reconcile_committed_state_v1(digest, Some(&receipt), None, 15);
            if label == "winning" {
                assert_eq!(
                    at_receipt,
                    Ok(PrivateSettlementReconciliationOutcomeV1::Finalized)
                );
            } else {
                assert_eq!(
                    at_receipt,
                    Ok(PrivateSettlementReconciliationOutcomeV1::Pending)
                );
                assert_eq!(
                    reopened.reconcile_committed_state_v1(digest, Some(&receipt), None, expiry + 1),
                    Ok(PrivateSettlementReconciliationOutcomeV1::Expired)
                );
            }
            assert_eq!(
                reopened.accounting_v1().unbound(&sponsor),
                reused.unbound(&sponsor),
                "{label} reconciliation"
            );
        }
    }

    #[test]
    fn a_receipt_naming_another_certificate_for_the_same_body_releases_a_promoted_record() {
        let fixture = sidecar_fixture();
        let material = provisional_material_fixture(&fixture);
        let digest = material.availability_body.payload_digest;
        let sponsor = material.manifest.sponsor().clone();
        let expiry = material.manifest.expiry_height;
        let retention = material.availability_body.retention_until_height;
        // The network finalized the manifest certified by validators 0, 1
        // and 2; this validator was promoted with validators 1, 2 and 3.
        let receipt = global_receipt_fixture(&fixture);
        let alternate = recertified_sidecar(&fixture, 0b1110);
        let temp = tempfile::tempdir().expect("temporary parent");
        let root = temp.path().join("alternate-certificate");
        let config = PrivateSettlementSidecarStoreConfigV1::default();
        let store = PrivateSettlementFileSidecarStoreV1::open(&root, config).expect("open store");
        assert_eq!(
            store.store_provisional_unverified_for_tests(material, 11),
            Ok(PrivateSettlementSidecarStoreOutcomeV1::Stored)
        );
        assert_eq!(
            store.promote(alternate),
            Ok(PrivateSettlementSidecarStoreOutcomeV1::Stored)
        );
        let charged = store.accounting_v1();
        assert_eq!(charged.unbound(&sponsor).records, 1);

        // The receipt names another manifest, so the record is not finalized,
        // but it finalized this leg's exact payload: the charge ends.
        assert_eq!(
            store.reconcile_committed_state_v1(digest, Some(&receipt), None, 15),
            Ok(PrivateSettlementReconciliationOutcomeV1::Pending)
        );
        let released = store.accounting_v1();
        assert_eq!(released.unbound(&sponsor), SidecarUsageV1::default());
        assert_eq!(released.live_records, charged.live_records);
        // A repeated observation reads nothing.
        let path = root.join(sidecar_file_name_v1(digest));
        let intact = fs::read(&path).expect("read the released record");
        fs::write(&path, b"damaged").expect("overwrite the certified record");
        assert_eq!(
            store.reconcile_committed_state_v1(digest, Some(&receipt), None, 16),
            Ok(PrivateSettlementReconciliationOutcomeV1::Pending)
        );
        fs::write(&path, &intact).expect("restore the certified record");
        drop(store);

        // The release is durable; the record still expires after its own
        // manifest height and keeps its bytes until the signed retention.
        let reopened =
            PrivateSettlementFileSidecarStoreV1::open(&root, config).expect("reopen store");
        assert_eq!(reopened.accounting_v1(), released);
        assert_eq!(
            reopened.reconcile_committed_state_v1(digest, Some(&receipt), None, expiry + 1),
            Ok(PrivateSettlementReconciliationOutcomeV1::Expired)
        );
        assert_eq!(
            reopened.accounting_v1().unbound(&sponsor),
            SidecarUsageV1::default()
        );
        assert_eq!(reopened.prune(retention).expect("prune at retention"), 0);
        assert_eq!(
            reopened.prune(retention + 1).expect("prune past retention"),
            1
        );
    }

    #[test]
    fn release_markers_refuse_zero_another_receipt_and_a_split_promotion() {
        let fixture = sidecar_fixture();
        let material = provisional_material_fixture(&fixture);
        let digest = material.availability_body.payload_digest;
        let receipt = global_receipt_fixture(&fixture);
        let receipt_digest =
            private_settlement_receipt_digest_v1(&receipt).expect("receipt digest");
        let zero = Hash::prehashed([0; Hash::LENGTH]);
        let another = Hash::new(b"another committed receipt");
        let config = PrivateSettlementSidecarStoreConfigV1::default();
        let temp = tempfile::tempdir().expect("temporary parent");

        // A provisional marker is a non-zero receipt digest.
        let mut provisional =
            DurablePrivateSettlementProvisionalSidecarV1::new(material.clone(), 11);
        assert_eq!(provisional.validate(), Ok(()));
        provisional.sponsor_charge_release = Some(zero);
        assert_eq!(
            provisional.validate(),
            Err(PrivateSettlementSidecarStoreErrorV1::Corrupt)
        );
        provisional.sponsor_charge_release = Some(receipt_digest);
        assert_eq!(provisional.validate(), Ok(()));

        // A finalized record released by a receipt names that receipt, and no
        // certified marker is zero.
        let root = temp.path().join("finalized");
        let store = PrivateSettlementFileSidecarStoreV1::open(&root, config).expect("open store");
        assert_eq!(
            store.store_provisional_unverified_for_tests(material.clone(), 11),
            Ok(PrivateSettlementSidecarStoreOutcomeV1::Stored)
        );
        assert_eq!(
            store.reconcile_committed_state_v1(digest, Some(&receipt), None, 15),
            Ok(PrivateSettlementReconciliationOutcomeV1::Finalized)
        );
        assert_eq!(
            store.promote(fixture.sidecar.clone()),
            Ok(PrivateSettlementSidecarStoreOutcomeV1::Stored)
        );
        assert_eq!(
            store.reconcile_committed_state_v1(digest, Some(&receipt), None, 15),
            Ok(PrivateSettlementReconciliationOutcomeV1::Finalized)
        );
        let mut finalized = store.read_record_v1(digest).expect("finalized record");
        assert_eq!(
            finalized.lifecycle,
            PrivateSettlementSidecarLifecycleV1::Finalized
        );
        assert_eq!(finalized.terminal_evidence_digest, Some(receipt_digest));
        assert_eq!(finalized.sponsor_charge_release, Some(receipt_digest));
        assert_eq!(finalized.validate(), Ok(()));
        for refused in [another, zero] {
            finalized.sponsor_charge_release = Some(refused);
            assert_eq!(
                finalized.validate(),
                Err(PrivateSettlementSidecarStoreErrorV1::Corrupt)
            );
        }
        finalized.sponsor_charge_release = None;
        assert_eq!(finalized.validate(), Ok(()));
        drop(store);

        // A durable release names the bundle's one committed receipt, so
        // finalization by another receipt is a conflict and writes nothing.
        let root = temp.path().join("another-release");
        let store = PrivateSettlementFileSidecarStoreV1::open(&root, config).expect("open store");
        assert_eq!(
            store.store_provisional_unverified_for_tests(material.clone(), 11),
            Ok(PrivateSettlementSidecarStoreOutcomeV1::Stored)
        );
        assert_eq!(
            store.promote(fixture.sidecar.clone()),
            Ok(PrivateSettlementSidecarStoreOutcomeV1::Stored)
        );
        let mut released = store.read_record_v1(digest).expect("certified record");
        released.sponsor_charge_release = Some(another);
        assert_eq!(released.validate(), Ok(()));
        store
            .persist_record_v1(
                digest,
                &norito::encode_canonical(&released).expect("encode the record"),
                true,
            )
            .expect("record a release by another receipt");
        drop(store);
        let reopened =
            PrivateSettlementFileSidecarStoreV1::open(&root, config).expect("reopen store");
        assert_eq!(
            reopened.finalize_with_receipt(digest, &receipt),
            Err(PrivateSettlementSidecarStoreErrorV1::Conflict)
        );
        assert!(reopened.read_record_v1(digest).expect("unchanged record") == released);
        drop(reopened);

        // Promotion copies the provisional marker under the store lock, so
        // the two files of an interrupted promotion with different markers
        // refuse restart.
        let root = temp.path().join("split-promotion");
        let store = PrivateSettlementFileSidecarStoreV1::open(&root, config).expect("open store");
        assert_eq!(
            store.store_provisional_unverified_for_tests(material, 11),
            Ok(PrivateSettlementSidecarStoreOutcomeV1::Stored)
        );
        let unreleased =
            fs::read(root.join(provisional_file_name_v1(digest))).expect("unreleased provisional");
        assert_eq!(
            store.reconcile_committed_state_v1(digest, Some(&receipt), None, 15),
            Ok(PrivateSettlementReconciliationOutcomeV1::Finalized)
        );
        assert_eq!(
            store.promote(fixture.sidecar.clone()),
            Ok(PrivateSettlementSidecarStoreOutcomeV1::Stored)
        );
        store
            .persist_named_record_v1(&provisional_file_name_v1(digest), &unreleased, false)
            .expect("restore the unreleased provisional file");
        drop(store);
        assert_eq!(
            PrivateSettlementFileSidecarStoreV1::open(&root, config)
                .expect_err("split release markers must refuse restart"),
            PrivateSettlementSidecarStoreErrorV1::Corrupt
        );
    }

    #[test]
    fn a_receipt_for_another_final_manifest_sets_a_provisional_record_aside_without_rereading_it() {
        let mut fixture = sidecar_fixture();
        let original = fixture.sidecar.clone();
        let exact = global_receipt_fixture(&fixture);
        let material = provisional_material_fixture(&fixture);
        let digest = material.availability_body.payload_digest;
        let expiry = material.manifest.expiry_height;
        let retention = material.availability_body.retention_until_height;
        assert!(15 <= expiry && expiry < retention);
        let temp = tempfile::tempdir().expect("temporary parent");
        let root = temp.path().join("provisional-set-aside");
        let config = PrivateSettlementSidecarStoreConfigV1::default();
        let store = PrivateSettlementFileSidecarStoreV1::open(&root, config).expect("open store");
        assert_eq!(
            store.store_provisional_unverified_for_tests(material.clone(), 11),
            Ok(PrivateSettlementSidecarStoreOutcomeV1::Stored)
        );
        let charged = store.accounting_v1();

        // The bundle finalized another final manifest: this leg is unchanged,
        // but the sibling leg committed other material.
        fixture.sidecar.manifest.legs[1].payload_digest = Hash::new(b"sibling leg material");
        let sibling = global_receipt_fixture(&fixture);
        assert_eq!(sibling.manifest.bundle_id, material.manifest.bundle_id);
        verify_private_settlement_receipt_v1(&sibling).expect("the sibling receipt verifies");
        assert_eq!(
            store.reconcile_committed_state_v1(digest, Some(&sibling), None, 15),
            Ok(PrivateSettlementReconciliationOutcomeV1::Pending)
        );

        // Damage the record so that any later read of it reports corruption.
        let path = root.join(provisional_file_name_v1(digest));
        let intact = fs::read(&path).expect("read the set-aside record");
        fs::write(&path, b"damaged").expect("overwrite the provisional record");
        assert!(
            store
                .reconciliation_page(None, 16)
                .expect("page after the set-aside")
                .candidates
                .is_empty(),
            "the page no longer offers the set-aside record"
        );
        for height in [15, 16, expiry + 1, retention] {
            assert_eq!(
                store.reconcile_committed_state_v1(digest, Some(&sibling), None, height),
                Ok(PrivateSettlementReconciliationOutcomeV1::Pending),
                "a repeated observation at {height} reads nothing"
            );
        }
        // The record keeps its sponsor charge; only one receipt can resolve
        // the bundle, so another one conflicts.
        assert_eq!(store.accounting_v1(), charged);
        assert_eq!(
            store.reconcile_committed_state_v1(digest, Some(&exact), None, 15),
            Err(PrivateSettlementSidecarStoreErrorV1::Conflict)
        );
        fs::write(&path, &intact).expect("restore the provisional record");
        drop(store);

        // A restart forgets the classification; the first observation sets
        // the record aside again from the index alone.
        let reopened =
            PrivateSettlementFileSidecarStoreV1::open(&root, config).expect("reopen store");
        assert_eq!(reopened.accounting_v1(), charged);
        assert_eq!(
            reopened
                .reconciliation_page(None, 16)
                .expect("page after restart")
                .candidates
                .len(),
            1
        );
        fs::write(&path, b"damaged").expect("overwrite the provisional record again");
        assert_eq!(
            reopened.reconcile_committed_state_v1(digest, Some(&sibling), None, 15),
            Ok(PrivateSettlementReconciliationOutcomeV1::Pending)
        );
        assert!(
            reopened
                .reconciliation_page(None, 16)
                .expect("page after the second set-aside")
                .candidates
                .is_empty()
        );
        fs::write(&path, &intact).expect("restore the provisional record again");

        // A promotion is a new generation and is reconsidered: the certified
        // record expires after its manifest height under the same receipt.
        assert_eq!(
            reopened.promote(original),
            Ok(PrivateSettlementSidecarStoreOutcomeV1::Stored)
        );
        assert_eq!(
            reopened
                .reconciliation_page(None, 16)
                .expect("page after promotion")
                .candidates
                .len(),
            1
        );
        assert_eq!(
            reopened.reconcile_committed_state_v1(digest, Some(&sibling), None, 15),
            Ok(PrivateSettlementReconciliationOutcomeV1::Pending)
        );
        assert_eq!(
            reopened.reconcile_committed_state_v1(digest, Some(&sibling), None, expiry + 1),
            Ok(PrivateSettlementReconciliationOutcomeV1::Expired)
        );
        // The bytes stay until the signed retention passes.
        assert_eq!(reopened.prune(retention).expect("prune at retention"), 0);
        assert_eq!(
            reopened.prune(retention + 1).expect("prune past retention"),
            1
        );
    }

    #[test]
    fn committed_rows_for_another_final_manifest_leave_the_record_to_its_own_custody() {
        let fixture = sidecar_fixture();
        let digest = fixture.sidecar.payload_digest();
        let expiry = fixture.sidecar.manifest.expiry_height;
        let retention = fixture
            .sidecar
            .payload
            .availability
            .body
            .retention_until_height;
        assert!(15 <= expiry && expiry < retention);
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().join("variant-manifest-sidecars");
        let store = PrivateSettlementFileSidecarStoreV1::open(
            &root,
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("open store");
        let receipt = commit_certified_fixture(&store, &fixture, digest);
        let record_path = root.join(sidecar_file_name_v1(digest));
        let certified_bytes = fs::read(&record_path).expect("read CommitCertified record");

        // The bundle settled, or aborted, under another final manifest of the
        // same intent: here one with another availability certificate on leg 0.
        let mut variant_receipt = receipt.clone();
        variant_receipt.manifest.legs[0].availability_certificate_digest =
            Hash::new(b"another availability certificate");
        assert_eq!(
            variant_receipt.manifest.bundle_id,
            fixture.sidecar.manifest.bundle_id
        );
        let mut variant_abort = abort_receipt(
            &fixture,
            15,
            PrivateSettlementAbortReasonV1::ParticipantRejected,
        );
        variant_abort.manifest_digest = Hash::new(b"another final manifest");

        // The exact-row entry point keeps refusing both rows.
        assert_eq!(
            store.reconcile_terminal_state(digest, Some(&variant_receipt), None, 15),
            Err(PrivateSettlementSidecarStoreErrorV1::InvalidTransition)
        );
        assert_eq!(
            store.reconcile_terminal_state(digest, None, Some(&variant_abort), 15),
            Err(PrivateSettlementSidecarStoreErrorV1::InvalidTransition)
        );
        // The committed-row entry point sets a single variant row aside
        // instead of failing the whole reconciliation pass, and writes nothing.
        for (receipt_row, abort_row) in
            [(Some(&variant_receipt), None), (None, Some(&variant_abort))]
        {
            assert_eq!(
                store.reconcile_committed_state_v1(digest, receipt_row, abort_row, 15),
                Ok(PrivateSettlementReconciliationOutcomeV1::Pending)
            );
        }
        // Committed state never holds a receipt and an abort for one bundle,
        // so the pair is refused before either row is set aside.
        assert_eq!(
            store.reconcile_committed_state_v1(
                digest,
                Some(&variant_receipt),
                Some(&variant_abort),
                15
            ),
            Err(PrivateSettlementSidecarStoreErrorV1::Conflict)
        );
        assert_eq!(
            fs::read(&record_path).expect("read after variant rows"),
            certified_bytes
        );
        // A row naming this exact manifest still fails closed on conflict.
        let exact_abort = abort_receipt(
            &fixture,
            15,
            PrivateSettlementAbortReasonV1::ParticipantRejected,
        );
        assert_eq!(
            store.reconcile_committed_state_v1(digest, Some(&receipt), Some(&exact_abort), 15),
            Err(PrivateSettlementSidecarStoreErrorV1::Conflict)
        );

        // Past its own expiry the record expires locally and keeps the
        // retention its availability signature promised.
        assert_eq!(
            store.reconcile_committed_state_v1(digest, Some(&variant_receipt), None, expiry + 1),
            Ok(PrivateSettlementReconciliationOutcomeV1::Expired)
        );
        assert_eq!(store.prune(retention).expect("prune at retention"), 0);
        store
            .fetch_for_committee(digest, &fixture.validator, retention)
            .expect("expired signed custody stays readable through retention");
        assert_eq!(store.prune(retention + 1).expect("prune past retention"), 1);
        assert!(!record_path.exists());
    }

    #[test]
    fn abort_and_height_expiry_reconciliation_are_bound_durable_and_idempotent() {
        let fixture = sidecar_fixture();
        let digest = fixture.sidecar.payload_digest();
        let temp = tempfile::tempdir().expect("tempdir");

        let abort_root = temp.path().join("abort-reconciliation-sidecars");
        let abort_store = PrivateSettlementFileSidecarStoreV1::open(
            &abort_root,
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("open abort store");
        stage_fixture(&abort_store, &fixture, digest);
        let abort_path = abort_root.join(sidecar_file_name_v1(digest));
        let prepared_bytes = fs::read(&abort_path).expect("read prepared abort candidate");
        let mut substituted_abort = abort_receipt(
            &fixture,
            20,
            PrivateSettlementAbortReasonV1::ParticipantRejected,
        );
        substituted_abort.manifest_digest = Hash::new(b"substituted manifest");
        assert_eq!(
            abort_store.reconcile_terminal_state(digest, None, Some(&substituted_abort), 20),
            Err(PrivateSettlementSidecarStoreErrorV1::InvalidTransition)
        );
        assert_eq!(
            fs::read(&abort_path).expect("read after substituted abort"),
            prepared_bytes
        );
        assert!(
            abort_store
                .state
                .lock()
                .expect("abort store state")
                .nullifier_reservations
                .values()
                .any(|owner| *owner == digest)
        );
        let abort = abort_receipt(
            &fixture,
            20,
            PrivateSettlementAbortReasonV1::ParticipantRejected,
        );
        assert_eq!(
            abort_store
                .reconcile_terminal_state(digest, None, Some(&abort), 20)
                .expect("exact abort marker"),
            PrivateSettlementReconciliationOutcomeV1::Aborted
        );
        let aborted_bytes = fs::read(&abort_path).expect("read aborted record");
        assert!(
            abort_store
                .state
                .lock()
                .expect("aborted store state")
                .nullifier_reservations
                .values()
                .all(|owner| *owner != digest)
        );
        assert_eq!(
            abort_store
                .reconcile_terminal_state(digest, None, Some(&abort), 30)
                .expect("exact abort retry"),
            PrivateSettlementReconciliationOutcomeV1::Aborted
        );
        assert_eq!(
            fs::read(&abort_path).expect("read idempotent abort record"),
            aborted_bytes
        );
        drop(abort_store);
        let abort_restarted = PrivateSettlementFileSidecarStoreV1::open(
            &abort_root,
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("restart aborted store");
        assert_eq!(
            abort_restarted
                .reconcile_terminal_state(digest, None, Some(&abort), 31)
                .expect("abort survives restart"),
            PrivateSettlementReconciliationOutcomeV1::Aborted
        );

        let expiry_root = temp.path().join("expiry-reconciliation-sidecars");
        let expiry_store = PrivateSettlementFileSidecarStoreV1::open(
            &expiry_root,
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("open expiry store");
        stage_fixture(&expiry_store, &fixture, digest);
        let expiry_path = expiry_root.join(sidecar_file_name_v1(digest));
        let pre_expiry_bytes = fs::read(&expiry_path).expect("read pre-expiry record");
        assert_eq!(
            expiry_store
                .reconcile_terminal_state(
                    digest,
                    None,
                    None,
                    fixture.sidecar.manifest.expiry_height,
                )
                .expect("expiry height itself is not terminal"),
            PrivateSettlementReconciliationOutcomeV1::Pending
        );
        assert_eq!(
            fs::read(&expiry_path).expect("read at expiry height"),
            pre_expiry_bytes
        );
        let observed_expiry_height = fixture.sidecar.manifest.expiry_height + 1;
        assert_eq!(
            expiry_store
                .reconcile_terminal_state(digest, None, None, observed_expiry_height)
                .expect("authoritative height expiry"),
            PrivateSettlementReconciliationOutcomeV1::Expired
        );
        let locally_expired_bytes = fs::read(&expiry_path).expect("read expired record");
        assert!(
            expiry_store
                .state
                .lock()
                .expect("expired store state")
                .nullifier_reservations
                .values()
                .all(|owner| *owner != digest)
        );
        assert_eq!(
            expiry_store
                .reconcile_terminal_state(digest, None, None, observed_expiry_height + 5)
                .expect("height-expiry retry"),
            PrivateSettlementReconciliationOutcomeV1::Expired
        );
        assert_eq!(
            fs::read(&expiry_path).expect("read idempotent expiry record"),
            locally_expired_bytes
        );

        let expiry_abort = abort_receipt(
            &fixture,
            observed_expiry_height,
            PrivateSettlementAbortReasonV1::Expired,
        );
        assert_eq!(
            expiry_store
                .reconcile_terminal_state(
                    digest,
                    None,
                    Some(&expiry_abort),
                    observed_expiry_height,
                )
                .expect("upgrade local expiry to authoritative marker"),
            PrivateSettlementReconciliationOutcomeV1::Expired
        );
        let marker_expired_bytes = fs::read(&expiry_path).expect("read marker-backed expiry");
        assert_ne!(marker_expired_bytes, locally_expired_bytes);
        assert_eq!(
            expiry_store
                .reconcile_terminal_state(
                    digest,
                    None,
                    Some(&expiry_abort),
                    observed_expiry_height + 1,
                )
                .expect("authoritative expiry-marker retry"),
            PrivateSettlementReconciliationOutcomeV1::Expired
        );
        assert_eq!(
            fs::read(&expiry_path).expect("read idempotent marker expiry"),
            marker_expired_bytes
        );
        drop(expiry_store);
        let expiry_restarted = PrivateSettlementFileSidecarStoreV1::open(
            &expiry_root,
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("restart expired store");
        assert_eq!(
            expiry_restarted
                .reconcile_terminal_state(
                    digest,
                    None,
                    Some(&expiry_abort),
                    observed_expiry_height + 2,
                )
                .expect("expiry marker survives restart"),
            PrivateSettlementReconciliationOutcomeV1::Expired
        );
    }

    #[test]
    fn unaudited_and_partial_approval_expiry_survive_restart() {
        let temp = tempfile::tempdir().expect("tempdir");

        let unaudited_fixture = sidecar_fixture();
        let unaudited_digest = unaudited_fixture.sidecar.payload_digest();
        let unaudited_root = temp.path().join("unaudited-expiry-recovery");
        let unaudited = PrivateSettlementFileSidecarStoreV1::open(
            &unaudited_root,
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("open unaudited store");
        unaudited
            .store(unaudited_fixture.sidecar.clone())
            .expect("store unaudited sidecar");
        let unaudited_expiry = unaudited_fixture.sidecar.manifest.expiry_height + 1;
        assert_eq!(
            unaudited
                .reconcile_terminal_state(unaudited_digest, None, None, unaudited_expiry)
                .expect("expire unaudited sidecar"),
            PrivateSettlementReconciliationOutcomeV1::Expired
        );
        drop(unaudited);
        let unaudited_restarted = PrivateSettlementFileSidecarStoreV1::open(
            &unaudited_root,
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("restart unaudited expiry");
        let unaudited_status = unaudited_restarted
            .public_status(unaudited_digest, unaudited_expiry)
            .expect("unaudited expiry status");
        assert_eq!(
            unaudited_status.lifecycle,
            PrivateSettlementSidecarLifecycleV1::Expired
        );

        let partial_fixture = sidecar_fixture_with_threshold(2);
        let partial_digest = partial_fixture.sidecar.payload_digest();
        let partial_root = temp.path().join("partial-audit-expiry-recovery");
        let partial = PrivateSettlementFileSidecarStoreV1::open(
            &partial_root,
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("open partial-approval store");
        partial
            .store(partial_fixture.sidecar.clone())
            .expect("store partial-approval sidecar");
        let first = audit_approval(&partial, &partial_fixture, partial_digest, 12);
        let collected = partial
            .record_audit_approval(partial_digest, first, 12)
            .expect("record partial approval");
        assert_eq!(collected.collected, 1);
        assert!(!collected.audited);
        let partial_expiry = partial_fixture.sidecar.manifest.expiry_height + 1;
        assert_eq!(
            partial
                .reconcile_terminal_state(partial_digest, None, None, partial_expiry)
                .expect("expire partial-approval sidecar"),
            PrivateSettlementReconciliationOutcomeV1::Expired
        );
        let partial_path = partial_root.join(sidecar_file_name_v1(partial_digest));
        let partial_expired_bytes = fs::read(&partial_path).expect("read partial-approval expiry");
        drop(partial);
        let partial_restarted = PrivateSettlementFileSidecarStoreV1::open(
            &partial_root,
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("restart partial-approval expiry");
        let partial_status = partial_restarted
            .public_status(partial_digest, partial_expiry)
            .expect("partial expiry status");
        assert_eq!(
            partial_status.lifecycle,
            PrivateSettlementSidecarLifecycleV1::Expired
        );
        assert_eq!(
            partial_restarted
                .reconcile_terminal_state(partial_digest, None, None, partial_expiry + 5)
                .expect("partial expiry retry"),
            PrivateSettlementReconciliationOutcomeV1::Expired
        );
        assert_eq!(
            fs::read(partial_path).expect("read retried partial expiry"),
            partial_expired_bytes
        );
    }

    #[test]
    fn substitution_expiry_and_redaction_checks_are_enforced() {
        let fixture = sidecar_fixture();
        let digest = fixture.sidecar.payload_digest();
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().join("restricted-sidecars");
        let store = PrivateSettlementFileSidecarStoreV1::open(
            &root,
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("open store");
        store.store(fixture.sidecar.clone()).expect("store");
        let mut substituted = fixture.sidecar.clone();
        substituted.authority.validator_pops[0][0] ^= 1;
        assert_eq!(
            store.store(substituted),
            Err(PrivateSettlementSidecarStoreErrorV1::InvalidSidecar)
        );
        let mut signature_substitution = fixture.sidecar.clone();
        crate::private_settlement::protocol::corrupt_quorum_signature_for_tests_v1(
            &mut signature_substitution.payload.availability.quorum_signature,
            0,
        );
        assert_eq!(
            store.store(signature_substitution),
            Err(PrivateSettlementSidecarStoreErrorV1::InvalidSidecar)
        );
        let mut body_substitution = fixture.sidecar.clone();
        body_substitution
            .payload
            .availability
            .body
            .retention_until_height += 1;
        assert_eq!(
            store.store(body_substitution),
            Err(PrivateSettlementSidecarStoreErrorV1::InvalidSidecar)
        );
        let mut roster_aad_substitution = fixture.sidecar.clone();
        roster_aad_substitution
            .payload
            .audit_capsule
            .aad
            .authority_digest = Hash::new(b"substituted capsule authority");
        assert_eq!(
            store.store(roster_aad_substitution),
            Err(PrivateSettlementSidecarStoreErrorV1::InvalidSidecar)
        );
        let mut context_aad_substitution = fixture.sidecar.clone();
        context_aad_substitution
            .payload
            .audit_capsule
            .aad
            .authority_context_height += 1;
        assert_eq!(
            store.store(context_aad_substitution),
            Err(PrivateSettlementSidecarStoreErrorV1::InvalidSidecar)
        );
        let mut four_signers = fixture.sidecar.clone();
        four_signers.payload.availability.signers_bitmap = 0b1111;
        assert_eq!(
            store.store(four_signers),
            Err(PrivateSettlementSidecarStoreErrorV1::InvalidSidecar)
        );
        let mut same_material_new_observation_height = fixture.sidecar.clone();
        same_material_new_observation_height.stored_at_height += 1;
        assert_eq!(
            store.store(same_material_new_observation_height),
            Ok(PrivateSettlementSidecarStoreOutcomeV1::AlreadyStored),
            "local observation height is not restricted material and cannot make an exact retry conflict"
        );
        assert_eq!(
            store
                .reconcile_terminal_state(
                    digest,
                    None,
                    None,
                    fixture.sidecar.manifest.expiry_height,
                )
                .expect("at-expiry reconciliation"),
            PrivateSettlementReconciliationOutcomeV1::Pending
        );
        assert_eq!(
            store
                .reconcile_terminal_state(
                    digest,
                    None,
                    None,
                    fixture.sidecar.manifest.expiry_height + 1,
                )
                .expect("post-expiry reconciliation"),
            PrivateSettlementReconciliationOutcomeV1::Expired
        );
        let sidecar_debug = format!("{:?}", fixture.sidecar);
        assert!(!sidecar_debug.contains("proof"));
        assert!(!sidecar_debug.contains("ciphertext"));
        let payload_debug = format!("{:?}", fixture.sidecar.payload);
        assert!(!payload_debug.contains("proof"));
        assert!(!payload_debug.contains("ciphertext"));
        assert_eq!(
            format!("{:?}", fixture.sidecar.payload.audit_capsule),
            "PrivateSettlementAuditCapsuleV1(<redacted>)"
        );
        assert_eq!(
            format!(
                "{:?}",
                fixture.sidecar.payload.audit_capsule.wrapped_deks[0]
            ),
            "PrivateSettlementWrappedDekV1(<redacted>)"
        );
    }

    #[test]
    fn restart_cleans_known_temp_and_rejects_tampered_canonical_record() {
        let fixture = sidecar_fixture();
        let digest = fixture.sidecar.payload_digest();
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().join("restricted-sidecars");
        let store = PrivateSettlementFileSidecarStoreV1::open(
            &root,
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("open store");
        store.store(fixture.sidecar).expect("store");
        drop(store);

        let owner = PrivateDirectory::open(&root)
            .expect("retained owner")
            .open_child(SIDECAR_STAGING_DIRECTORY_V1)
            .expect("original staging");
        let stale = owner.path().join(".iroha-fs-1-0.tmp");
        let mut stale_file = owner.create_lock(".iroha-fs-1-0.tmp").expect("stale temp");
        stale_file.write_all(b"interrupted-write").expect("write");
        stale_file.sync_all().expect("sync");
        drop(stale_file);
        drop(owner);
        let reopened = PrivateSettlementFileSidecarStoreV1::open(
            &root,
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("known temp reconciles");
        assert!(!stale.exists());
        drop(reopened);

        let target = root.join(sidecar_file_name_v1(digest));
        let mut target_file = OpenOptions::new()
            .append(true)
            .open(target)
            .expect("record");
        target_file.write_all(&[0]).expect("tamper");
        target_file.sync_all().expect("sync tamper");
        drop(target_file);
        assert_eq!(
            PrivateSettlementFileSidecarStoreV1::open(
                &root,
                PrivateSettlementSidecarStoreConfigV1::default(),
            )
            .expect_err("tamper must fail"),
            PrivateSettlementSidecarStoreErrorV1::Corrupt
        );
    }

    /// Certified upload refuses a capsule falsely labelled with another class than its policy
    /// revision fixes. Its ciphertext is sized for the false class and every dependent digest,
    /// byte count and the availability certificate are rebound, so the class check alone
    /// differs from the stored fixture: the shared boundary names the class mismatch, the store
    /// answers its redacted invalid-sidecar refusal, and neither `store` nor `promote` writes a
    /// record or releases the provisional copy. The same rebinding with the policy's own class
    /// reproduces the fixture, which promotes. A capsule labelled with the policy's class but
    /// sized for another is a ciphertext refusal, and a capsule whose digest was not rebound a
    /// digest refusal.
    #[test]
    fn certified_upload_refuses_a_capsule_relabelled_with_another_class() {
        use iroha_data_model::nexus::PrivateSettlementValidationError;
        let fixture = sidecar_fixture();
        let class = fixture.sidecar.policy.body.capsule_padding;
        let other = other_capsule_padding(class);
        let digest = fixture.sidecar.payload_digest();

        // Accepted edge: the rebinding itself changes nothing under the policy's class.
        assert_eq!(
            relabelled_sidecar(&fixture.sidecar, &fixture.validator_keys, class),
            fixture.sidecar
        );

        let relabelled = relabelled_sidecar(&fixture.sidecar, &fixture.validator_keys, other);
        assert_eq!(relabelled.payload.audit_capsule.padding, other);
        assert_eq!(
            relabelled.payload.audit_capsule.ciphertext.len(),
            other.ciphertext_bytes()
        );
        verify_private_settlement_availability_certificate_v1(
            &relabelled.payload.availability,
            &relabelled.authority,
        )
        .expect("the rebound certificate verifies");
        assert_eq!(
            relabelled
                .payload
                .validate_against(&relabelled.manifest, &relabelled.policy)
                .map(|_| ()),
            Err(PrivateSettlementValidationError::AuditCapsulePaddingPolicyMismatch)
        );
        assert_eq!(
            relabelled.validate(),
            Err(PrivateSettlementSidecarStoreErrorV1::InvalidSidecar)
        );
        let relabelled_digest = relabelled.payload_digest();
        assert_ne!(relabelled_digest, digest);

        // Failing controls: the policy's class with another class's ciphertext size, and the
        // false class without the capsule digest rebound, refuse for their own reasons.
        let mut oversized = fixture.sidecar.clone();
        oversized
            .payload
            .audit_capsule
            .ciphertext
            .resize(other.ciphertext_bytes(), 0xA5);
        rebind_certified_capsule(
            &mut oversized.manifest,
            &mut oversized.payload,
            &fixture.validator_keys,
        );
        assert_eq!(
            oversized
                .payload
                .validate_against(&oversized.manifest, &oversized.policy)
                .map(|_| ()),
            Err(PrivateSettlementValidationError::InvalidAuditCapsuleCiphertext)
        );
        let mut stale_digest = fixture.sidecar.clone();
        relabel_capsule(&mut stale_digest.payload.audit_capsule, class);
        stale_digest.payload.audit_capsule.nonce[0] ^= 1;
        assert_eq!(
            stale_digest
                .payload
                .validate_against(&stale_digest.manifest, &stale_digest.policy)
                .map(|_| ()),
            Err(PrivateSettlementValidationError::AuditCapsuleDigestMismatch)
        );

        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().join("relabelled-class-upload");
        let store = PrivateSettlementFileSidecarStoreV1::open(
            &root,
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("open store");
        let files = |root: &std::path::Path| {
            let mut names = fs::read_dir(root)
                .expect("store directory")
                .map(|entry| entry.expect("entry").file_name())
                .collect::<Vec<_>>();
            names.sort();
            names
        };
        let empty = files(&root);
        assert_eq!(
            store.store(relabelled.clone()),
            Err(PrivateSettlementSidecarStoreErrorV1::InvalidSidecar)
        );
        assert_eq!(files(&root), empty, "a refused upload writes nothing");
        assert_eq!(
            store.public_status(relabelled_digest, 12).map(|_| ()),
            Err(PrivateSettlementSidecarStoreErrorV1::Unavailable)
        );

        // Promotion of the provisional copy: the relabelled certificate is refused and the
        // provisional record stays; the fixture's own certificate promotes it.
        store
            .store_provisional_unverified_for_tests(provisional_material_fixture(&fixture), 11)
            .expect("provisional copy");
        let with_provisional = files(&root);
        assert_eq!(
            store.promote(relabelled),
            Err(PrivateSettlementSidecarStoreErrorV1::InvalidSidecar)
        );
        assert_eq!(files(&root), with_provisional);
        assert_eq!(
            store.public_status(digest, 12).map(|_| ()),
            Err(PrivateSettlementSidecarStoreErrorV1::Unavailable)
        );
        assert_eq!(
            store.promote(fixture.sidecar.clone()),
            Ok(PrivateSettlementSidecarStoreOutcomeV1::Stored)
        );
        assert_eq!(
            store
                .fetch_for_auditor(digest, &fixture.auditor, 12)
                .expect("promoted leg")
                .audit_capsule
                .padding,
            class
        );
    }

    /// A stored record rewritten on disk with its capsule relabelled to another class, every
    /// dependent binding rebound and the record canonically re-encoded under its old name, is
    /// refused: at the next read of a running store and at restart, for certified and for
    /// provisional records. Rewriting with the policy's own class leaves the record as it was,
    /// and the store keeps serving it.
    #[test]
    fn rewritten_capsule_class_in_a_stored_record_is_refused_at_read_and_restart() {
        use iroha_data_model::nexus::PrivateSettlementValidationError;
        let fixture = sidecar_fixture();
        let class = fixture.sidecar.policy.body.capsule_padding;
        let other = other_capsule_padding(class);
        let digest = fixture.sidecar.payload_digest();
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().join("rewritten-class-records");
        let open = || {
            PrivateSettlementFileSidecarStoreV1::open(
                &root,
                PrivateSettlementSidecarStoreConfigV1::default(),
            )
        };

        let store = open().expect("open store");
        store.store(fixture.sidecar.clone()).expect("store");
        let record = fs::read(root.join(sidecar_file_name_v1(digest))).expect("record");
        assert_eq!(
            rewrite_stored_capsule_class(&root, digest, &fixture.validator_keys, class),
            Ok(())
        );
        assert_eq!(
            fs::read(root.join(sidecar_file_name_v1(digest))).expect("record"),
            record,
            "rewriting with the policy's class reproduces the record"
        );
        assert_eq!(
            store
                .fetch_for_auditor(digest, &fixture.auditor, 12)
                .expect("unchanged record serves")
                .audit_capsule
                .padding,
            class
        );

        assert_eq!(
            rewrite_stored_capsule_class(&root, digest, &fixture.validator_keys, other),
            Err(PrivateSettlementValidationError::AuditCapsulePaddingPolicyMismatch)
        );
        assert_eq!(
            store
                .fetch_for_auditor(digest, &fixture.auditor, 12)
                .map(|view| view.audit_capsule.padding),
            Err(PrivateSettlementSidecarStoreErrorV1::Corrupt)
        );
        assert_eq!(
            store.public_status(digest, 12).map(|_| ()),
            Err(PrivateSettlementSidecarStoreErrorV1::Corrupt)
        );
        drop(store);
        assert_eq!(
            open().map(|_| ()),
            Err(PrivateSettlementSidecarStoreErrorV1::Corrupt)
        );

        // The provisional record.
        let provisional_root = temp.path().join("rewritten-class-provisional");
        let material = provisional_material_fixture(&fixture);
        let provisional_digest = material.payload_digest().expect("provisional digest");
        let store = PrivateSettlementFileSidecarStoreV1::open(
            &provisional_root,
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("open provisional store");
        store
            .store_provisional_unverified_for_tests(material, 11)
            .expect("provisional record");
        drop(store);
        assert_eq!(
            rewrite_provisional_capsule_class(&provisional_root, provisional_digest, class),
            Ok(())
        );
        PrivateSettlementFileSidecarStoreV1::open(
            &provisional_root,
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("an unchanged provisional record reopens");
        assert_eq!(
            rewrite_provisional_capsule_class(&provisional_root, provisional_digest, other),
            Err(PrivateSettlementValidationError::AuditCapsulePaddingPolicyMismatch)
        );
        assert_eq!(
            PrivateSettlementFileSidecarStoreV1::open(
                &provisional_root,
                PrivateSettlementSidecarStoreConfigV1::default(),
            )
            .map(|_| ()),
            Err(PrivateSettlementSidecarStoreErrorV1::Corrupt)
        );
    }

    /// Historical audit reads keep the original revision's class after a rotation to a policy
    /// of another class. A retained capsule is opened under the original policy, whose class
    /// it carries, with the access authority of the successor; the predecessor's credentials
    /// are stale and read nothing. The read is denied when the view presents the successor
    /// policy as the capsule's own. A retained record rewritten with the successor's class,
    /// every dependent binding and the availability certificate rebound, is refused as corrupt
    /// by the validated record read, which is where the class is refused: the authorization
    /// stage takes its view only from that read.
    #[test]
    fn historical_audit_read_keeps_the_original_class_after_rotation_to_another() {
        use iroha_data_model::nexus::PrivateSettlementValidationError;
        let mut fixture = sidecar_fixture();
        extend_sidecar_retention(&mut fixture, 600);
        let original_class = fixture.sidecar.policy.body.capsule_padding;
        let successor_class = other_capsule_padding(original_class);
        let digest = fixture.sidecar.payload_digest();
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().join("class-rotated-auditor-access");
        let store = PrivateSettlementFileSidecarStoreV1::open(
            &root,
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("open store");
        store.store(fixture.sidecar.clone()).expect("store");

        let successor_signing = KeyPair::from_seed(vec![0xD3; 32], Algorithm::Ed25519);
        let mut successor_hybrid_rng =
            iroha_crypto::rng_from_seed_slice(b"class-rotated auditor encryption key");
        let successor_hybrid =
            HybridKeyPair::generate(&mut successor_hybrid_rng).expect("successor hybrid key");
        let mut body = make_successor_policy(
            &fixture,
            fixture.auditor.clone(),
            &successor_signing,
            &successor_hybrid,
        )
        .body;
        body.capsule_padding = successor_class;
        let successor_policy =
            PrivateSettlementAuditPolicyV1::new(body).expect("successor policy of another class");
        let successor_governance = successor_governance_projection(&fixture, &successor_policy);
        // Both auditor routes require the historical and current classes at
        // their respective revisions when the governed addition is active.
        {
            use crate::{
                kura::Kura,
                private_settlement::{
                    fetch_private_settlement_auditor_view_v1,
                    fetch_private_settlement_retained_auditor_view_v1,
                },
                query::store::LiveQueryStore,
                state::{State, World},
            };
            use iroha_data_model::nexus::{
                PrivateSettlementPaddingKeyV1 as Key, PrivateSettlementPaddingRevisionV1 as Row,
                PrivateSettlementPoolKeyV1,
            };
            let state = State::new_with_chain_and_network_id_for_testing(
                World::default(),
                Kura::blank_kura_for_testing(),
                LiveQueryStore::start_test(),
                iroha_model_base::chain::ChainId::from("padding-history"),
                fixture.sidecar.manifest.network_id,
            );
            crate::runtime::activate_additions_for_testing(
                &state.world,
                "iroha.private_settlement.padding.v1",
            )
            .unwrap();
            let mut hashes = state.block_hashes.block();
            for height in 1_u64..=500 {
                hashes.push_for_tests(iroha_crypto::HashOf::from_untyped_unchecked(Hash::new(
                    height.to_le_bytes(),
                )));
            }
            hashes.commit_for_tests();
            let pool = PrivateSettlementPoolKeyV1 {
                route: successor_governance.route,
                pool_id: successor_governance.pool_id,
            };
            let archived = successor_governance.prior_revisions[0];
            let current = successor_governance.current_public_revision();
            let mut block = state.world.block();
            block
                .private_settlement_governance
                .insert(pool, successor_governance.clone());
            block.commit();
            let recover = || {
                fetch_private_settlement_auditor_view_v1(
                    &state.view(),
                    &store,
                    digest,
                    &successor_policy,
                    successor_signing.public_key(),
                )
            };
            let retained = || {
                fetch_private_settlement_retained_auditor_view_v1(
                    &state.view(),
                    &store,
                    digest,
                    &fixture.sidecar.authority.validators[0],
                    &fixture.sidecar.manifest,
                    &fixture.sidecar.payload.availability,
                    &successor_policy,
                    successor_signing.public_key(),
                )
            };
            for (historical, access, allowed) in [
                (None, Some(successor_class), false),
                (Some(successor_class), Some(successor_class), false),
                (Some(original_class), None, false),
                (Some(original_class), Some(original_class), false),
                (Some(original_class), Some(successor_class), true),
            ] {
                let mut block = state.world.private_settlement_padding.block();
                for (governance, class) in [(archived, historical), (current, access)] {
                    let key = Key {
                        pool,
                        revision: governance.lifecycle.governance_revision,
                    };
                    if let Some(capsule_padding) = class {
                        block.insert(
                            key,
                            Row {
                                governance,
                                capsule_padding,
                            },
                        );
                    } else {
                        block.remove(key);
                    }
                }
                block.commit();
                if allowed {
                    let read = recover().expect("original class and current authority");
                    assert_eq!(read.view.audit_capsule.padding, original_class);
                    assert!(read.access_policy == successor_policy);
                    let retained = retained().expect("share signer serves the original class");
                    assert_eq!(retained.material.audit_capsule.padding, original_class);
                    assert!(retained.access_policy == successor_policy);
                    assert_eq!(read.auditor_id, retained.auditor_id);
                } else {
                    assert!(matches!(
                        recover(),
                        Err(PrivateSettlementSidecarStoreErrorV1::Unavailable)
                    ));
                    assert!(matches!(
                        retained(),
                        Err(PrivateSettlementSidecarStoreErrorV1::Unavailable)
                    ));
                }
            }
        }
        let historical_view = store
            .auditor_material_v1(digest, 500)
            .expect("retained historical capsule");
        assert_eq!(historical_view.policy, fixture.sidecar.policy);
        assert_eq!(historical_view.audit_capsule.padding, original_class);
        let authorize = |view: PrivateSettlementAuditorSidecarViewV1| {
            authorize_private_settlement_auditor_view_against_governance_v1(
                &successor_governance,
                &fixture.sidecar.manifest.network_id,
                &successor_policy,
                successor_signing.public_key(),
                500,
                view,
            )
        };

        // Permitted: the original class under the original revision, read with the
        // successor's access authority.
        let historical = authorize(historical_view.clone()).expect("historical read");
        assert_eq!(historical.view.audit_capsule.padding, original_class);
        assert_eq!(historical.view.policy.body.capsule_padding, original_class);
        assert_eq!(historical.access_policy, successor_policy);
        assert_eq!(
            historical.access_policy.body.capsule_padding,
            successor_class
        );

        // Denied: the predecessor's stale credentials, as its own access policy with its key
        // or as its key under the successor policy.
        for (label, access_policy, signing_key) in [
            (
                "predecessor policy and key",
                &fixture.sidecar.policy,
                fixture.signing.public_key(),
            ),
            (
                "predecessor key under the successor policy",
                &successor_policy,
                fixture.signing.public_key(),
            ),
        ] {
            assert_eq!(
                authorize_private_settlement_auditor_view_against_governance_v1(
                    &successor_governance,
                    &fixture.sidecar.manifest.network_id,
                    access_policy,
                    signing_key,
                    500,
                    historical_view.clone(),
                )
                .map(|_| ()),
                Err(PrivateSettlementSidecarStoreErrorV1::Unavailable),
                "{label}"
            );
        }

        // Denied: the successor policy presented as the capsule's own.
        let mut successor_as_original = historical_view.clone();
        successor_as_original.policy = successor_policy.clone();
        assert_eq!(
            successor_as_original
                .audit_capsule
                .validate_against(&successor_as_original.policy),
            Err(PrivateSettlementValidationError::AuditCapsuleBindingMismatch)
        );
        assert_eq!(
            authorize(successor_as_original).map(|_| ()),
            Err(PrivateSettlementSidecarStoreErrorV1::Unavailable)
        );

        // Denied: the retained capsule relabelled with the successor's class. The shared
        // check refuses it, and a record rewritten that way is refused by the read before the
        // authorization stage, where it is never presented.
        let mut relabelled = historical_view;
        relabel_capsule(&mut relabelled.audit_capsule, successor_class);
        assert_eq!(
            relabelled
                .audit_capsule
                .validate_against(&relabelled.policy),
            Err(PrivateSettlementValidationError::AuditCapsulePaddingPolicyMismatch)
        );
        assert_eq!(
            rewrite_stored_capsule_class(&root, digest, &fixture.validator_keys, successor_class),
            Err(PrivateSettlementValidationError::AuditCapsulePaddingPolicyMismatch)
        );
        assert_eq!(
            store.auditor_material_v1(digest, 500).map(|_| ()),
            Err(PrivateSettlementSidecarStoreErrorV1::Corrupt)
        );
    }

    /// An approval made for a stored record is not recorded once the record's capsule class
    /// is rewritten on disk: the read refuses the record as corrupt, the record bytes stay as
    /// rewritten and no approval is collected. The identity rewrite records the same approval.
    #[test]
    fn approval_for_a_rewritten_class_record_is_not_recorded() {
        use iroha_data_model::nexus::PrivateSettlementValidationError;
        let fixture = sidecar_fixture();
        let class = fixture.sidecar.policy.body.capsule_padding;
        let digest = fixture.sidecar.payload_digest();
        let temp = tempfile::tempdir().expect("tempdir");
        for (label, rewrite_class) in [("identity", class), ("other", other_capsule_padding(class))]
        {
            let root = temp.path().join(label);
            let store = PrivateSettlementFileSidecarStoreV1::open(
                &root,
                PrivateSettlementSidecarStoreConfigV1::default(),
            )
            .expect("open store");
            store.store(fixture.sidecar.clone()).expect("store");
            let approval = audit_approval(&store, &fixture, digest, 12);
            let rewritten =
                rewrite_stored_capsule_class(&root, digest, &fixture.validator_keys, rewrite_class);
            let record = fs::read(root.join(sidecar_file_name_v1(digest))).expect("record");
            let recorded = store.record_audit_approval(digest, approval, 12);
            if rewrite_class == class {
                assert_eq!(rewritten, Ok(()));
                let outcome = recorded.expect("identity rewrite records");
                assert!(outcome.newly_recorded);
                assert_eq!(outcome.collected, 1);
            } else {
                assert_eq!(
                    rewritten,
                    Err(PrivateSettlementValidationError::AuditCapsulePaddingPolicyMismatch)
                );
                assert_eq!(
                    recorded.map(|outcome| outcome.collected),
                    Err(PrivateSettlementSidecarStoreErrorV1::Corrupt)
                );
                assert_eq!(
                    fs::read(root.join(sidecar_file_name_v1(digest))).expect("record"),
                    record,
                    "no approval is written into the record"
                );
            }
        }
    }

    #[test]
    fn empty_store_admission_bytes_are_the_exact_capacity_edge() {
        let material = provisional_material_fixture(&sidecar_fixture());
        let need = private_settlement_empty_store_admission_bytes_for_tests_v1(&material, 11);
        assert_eq!(
            need,
            provisional_record_len(&material, 11)
                + PRIVATE_SETTLEMENT_SIDECAR_GROWTH_RESERVE_BYTES_V1
        );
        for (budget, expected) in [
            (need, Ok(())),
            (
                need - 1,
                Err(PrivateSettlementSidecarStoreErrorV1::CapacityExceeded),
            ),
        ] {
            let temp = tempfile::tempdir().expect("tempdir");
            let store = PrivateSettlementFileSidecarStoreV1::open(
                temp.path().join("restricted-sidecars"),
                PrivateSettlementSidecarStoreConfigV1::new(4, budget).expect("bounded store"),
            )
            .expect("open empty store");
            assert_eq!(
                store
                    .admit_provisional_unverified_for_tests(material.clone(), 11)
                    .map(|_| ()),
                expected,
                "budget {budget} of {need}"
            );
            assert!(
                !temp
                    .path()
                    .join("restricted-sidecars")
                    .join(provisional_file_name_v1(
                        material.availability_body.payload_digest
                    ))
                    .exists(),
                "the precheck writes no record"
            );
        }
    }

    mod retained_leg {
        //! Retained-leg reads: the material an availability share covers, served to its
        //! entitled readers whether or not the record was promoted.
        use super::*;

        struct RetainedFixtureV1 {
            fixture: SidecarFixtureV1,
            digest: Hash,
            manifest: AtomicPrivateSettlementV1,
            availability: PrivateSettlementSidecarAvailabilityV1,
            temp: tempfile::TempDir,
            store: PrivateSettlementFileSidecarStoreV1,
        }

        impl RetainedFixtureV1 {
            /// A store holding only this validator's provisional record of the fixture leg.
            fn provisional() -> Self {
                let fixture = sidecar_fixture();
                let material = provisional_material_fixture(&fixture);
                let digest = material.availability_body.payload_digest;
                let temp = tempfile::tempdir().expect("temporary parent");
                let store = PrivateSettlementFileSidecarStoreV1::open(
                    &temp.path().join("retained"),
                    PrivateSettlementSidecarStoreConfigV1::default(),
                )
                .expect("open store");
                assert_eq!(
                    store.store_provisional_unverified_for_tests(material, 11),
                    Ok(PrivateSettlementSidecarStoreOutcomeV1::Stored)
                );
                Self {
                    manifest: fixture.sidecar.manifest.clone(),
                    availability: fixture.sidecar.payload.availability.clone(),
                    fixture,
                    digest,
                    temp,
                    store,
                }
            }

            /// The same store after a restart: in-memory marks are gone.
            fn reopen(self) -> Self {
                let Self {
                    fixture,
                    digest,
                    manifest,
                    availability,
                    temp,
                    store,
                } = self;
                drop(store);
                let store = PrivateSettlementFileSidecarStoreV1::open(
                    &temp.path().join("retained"),
                    PrivateSettlementSidecarStoreConfigV1::default(),
                )
                .expect("reopen store");
                Self {
                    fixture,
                    digest,
                    manifest,
                    availability,
                    temp,
                    store,
                }
            }

            fn validator(&self, index: usize) -> PeerId {
                self.fixture.sidecar.authority.validators[index].clone()
            }

            fn committee_read(
                &self,
                responder: &PeerId,
                reader: &PeerId,
                height: u64,
            ) -> Result<
                PrivateSettlementRetainedCommitteeViewV1,
                PrivateSettlementSidecarStoreErrorV1,
            > {
                self.store.fetch_retained_for_committee(
                    self.digest,
                    responder,
                    reader,
                    &self.manifest,
                    &self.availability,
                    height,
                )
            }

            fn record_path(&self) -> std::path::PathBuf {
                self.temp
                    .path()
                    .join("retained")
                    .join(provisional_file_name_v1(self.digest))
            }

            /// A verifying receipt of the same bundle that finalized another final
            /// manifest: this leg is unchanged, the sibling leg committed other
            /// material. The read keys (`manifest`, `availability`) keep the
            /// stored leg's.
            fn sibling_receipt(&mut self) -> PrivateSettlementReceiptV1 {
                self.fixture.sidecar.manifest.legs[1].payload_digest =
                    Hash::new(b"sibling leg material");
                let sibling = global_receipt_fixture(&self.fixture);
                assert_eq!(sibling.manifest.bundle_id, self.manifest.bundle_id);
                verify_private_settlement_receipt_v1(&sibling)
                    .expect("the sibling receipt verifies");
                sibling
            }
        }

        fn outsider() -> PeerId {
            PeerId::new(
                KeyPair::from_seed(vec![0xE7; 32], Algorithm::BlsNormal)
                    .public_key()
                    .clone(),
            )
        }

        #[test]
        fn a_signed_unpromoted_record_is_served_to_its_committee_and_refused_to_others() {
            let retained = RetainedFixtureV1::provisional();
            let responder = retained.validator(0);
            let view = retained
                .committee_read(&responder, &retained.validator(1), 12)
                .expect("a committee member reads the signed unpromoted leg");
            let payload = &retained.fixture.sidecar.payload;
            assert_eq!(view.manifest, retained.manifest);
            assert_eq!(view.committee_authority, retained.fixture.sidecar.authority);
            assert_eq!(view.audit_policy, retained.fixture.sidecar.policy);
            assert_eq!(view.statement, payload.statement);
            assert_eq!(view.proof, payload.proof);
            assert_eq!(view.delta, payload.delta);
            assert_eq!(
                view.audit_capsule_digest,
                payload.audit_capsule.digest().expect("capsule digest")
            );
            assert_eq!(view.availability, retained.availability);
            let auditor = retained
                .store
                .retained_material_v1(
                    retained.digest,
                    &responder,
                    PrivateSettlementRetainedReaderV1::Auditor,
                    &retained.manifest,
                    &retained.availability,
                    12,
                )
                .expect("the auditor read reaches core authorization");
            assert_eq!(auditor.audit_capsule, payload.audit_capsule);

            // A key outside the committee is refused from the index: with the
            // record damaged, it still sees only unavailability.
            fs::write(retained.record_path(), b"damaged").expect("damage the record");
            assert_eq!(
                retained.committee_read(&responder, &outsider(), 12).err(),
                Some(PrivateSettlementSidecarStoreErrorV1::Unavailable)
            );
            assert_eq!(
                retained
                    .committee_read(&responder, &retained.validator(1), 12)
                    .err(),
                Some(PrivateSettlementSidecarStoreErrorV1::Corrupt),
                "a member's read does reach the record"
            );
        }

        #[test]
        fn retained_reads_refuse_material_without_this_signers_certificate_bit() {
            let mut retained = RetainedFixtureV1::provisional();
            assert_eq!(retained.availability.signers_bitmap, 0b0111);
            assert_eq!(
                retained
                    .committee_read(&retained.validator(3), &retained.validator(1), 12)
                    .err(),
                Some(PrivateSettlementSidecarStoreErrorV1::Unavailable),
                "this validator's share is not in the certificate"
            );
            assert_eq!(
                retained
                    .committee_read(&outsider(), &retained.validator(1), 12)
                    .err(),
                Some(PrivateSettlementSidecarStoreErrorV1::Unavailable)
            );
            // A forged certificate over the exact body, named by a forged
            // manifest, is not an oracle for the stored bytes.
            let mut forged = retained.availability.clone();
            crate::private_settlement::protocol::corrupt_quorum_signature_for_tests_v1(
                &mut forged.quorum_signature,
                usize::MAX,
            );
            let ordinal = usize::from(retained.fixture.sidecar.payload.statement.leg_ordinal);
            retained.manifest.legs[ordinal].availability_certificate_digest =
                forged.digest().expect("forged digest");
            retained.availability = forged;
            assert_eq!(
                retained
                    .committee_read(&retained.validator(0), &retained.validator(1), 12)
                    .err(),
                Some(PrivateSettlementSidecarStoreErrorV1::Unavailable)
            );
        }

        #[test]
        fn retained_reads_refuse_another_body_or_projection() {
            let retained = RetainedFixtureV1::provisional();
            let responder = retained.validator(0);
            let reader = retained.validator(1);
            let ordinal = usize::from(retained.fixture.sidecar.payload.statement.leg_ordinal);
            let read =
                |manifest: &AtomicPrivateSettlementV1,
                 availability: &PrivateSettlementSidecarAvailabilityV1| {
                    retained
                        .store
                        .fetch_retained_for_committee(
                            retained.digest,
                            &responder,
                            &reader,
                            manifest,
                            availability,
                            12,
                        )
                        .err()
                };
            // A certificate the manifest does not name.
            let mut unnamed = retained.manifest.clone();
            unnamed.legs[ordinal].availability_certificate_digest = Hash::new(b"other");
            assert_eq!(
                read(&unnamed, &retained.availability),
                Some(PrivateSettlementSidecarStoreErrorV1::Unavailable)
            );
            // Another body, even one the manifest names.
            let mut body = retained.availability.clone();
            body.body.retention_until_height += 1;
            let mut naming = retained.manifest.clone();
            naming.legs[ordinal].availability_certificate_digest =
                body.digest().expect("body digest");
            assert_eq!(
                read(&naming, &body),
                Some(PrivateSettlementSidecarStoreErrorV1::Unavailable)
            );
            // Another final manifest for the bundle: its projection differs.
            let mut sibling = retained.manifest.clone();
            sibling.legs[1 - ordinal].payload_digest = Hash::new(b"sibling leg material");
            assert_eq!(
                read(&sibling, &retained.availability),
                Some(PrivateSettlementSidecarStoreErrorV1::Unavailable)
            );
            assert!(read(&retained.manifest, &retained.availability).is_none());
        }

        #[test]
        fn retained_reads_refuse_a_set_aside_record() {
            let mut retained = RetainedFixtureV1::provisional();
            let sibling = retained.sibling_receipt();
            assert_eq!(
                retained.store.reconcile_committed_state_v1(
                    retained.digest,
                    Some(&sibling),
                    None,
                    15
                ),
                Ok(PrivateSettlementReconciliationOutcomeV1::Pending)
            );
            fs::write(retained.record_path(), b"damaged").expect("damage the record");
            assert_eq!(
                retained
                    .committee_read(&retained.validator(0), &retained.validator(1), 15)
                    .err(),
                Some(PrivateSettlementSidecarStoreErrorV1::Unavailable),
                "a set-aside record is refused from the index"
            );
        }

        #[test]
        fn retained_reads_refuse_a_manifest_contradicted_by_the_committed_receipt_after_restart() {
            let mut retained = RetainedFixtureV1::provisional();
            let sibling = retained.sibling_receipt();
            assert_eq!(
                retained.store.reconcile_committed_state_v1(
                    retained.digest,
                    Some(&sibling),
                    None,
                    15
                ),
                Ok(PrivateSettlementReconciliationOutcomeV1::Pending)
            );
            assert_eq!(
                retained
                    .committee_read(&retained.validator(0), &retained.validator(1), 15)
                    .err(),
                Some(PrivateSettlementSidecarStoreErrorV1::Unavailable)
            );
            let retained = retained.reopen();
            // A restart forgets the in-memory mark; the read-time check of the
            // committed receipt refuses the contradicted manifest instead.
            assert!(
                retained
                    .committee_read(&retained.validator(0), &retained.validator(1), 15)
                    .is_ok()
            );
            let state = crate::state::State::new_for_testing(
                crate::state::World::default(),
                crate::kura::Kura::blank_kura_for_testing(),
                crate::query::store::LiveQueryStore::start_test(),
            );
            assert_eq!(
                crate::private_settlement::state::retained_read_height_v1(
                    &state.view(),
                    &retained.manifest
                ),
                Ok(0),
                "no committed receipt yet"
            );
            {
                let mut receipts = state.world.private_settlement_receipts.block();
                receipts.insert(sibling.manifest.bundle_id, sibling.clone());
                receipts.commit();
            }
            assert_eq!(
                crate::private_settlement::state::retained_read_height_v1(
                    &state.view(),
                    &retained.manifest
                ),
                Err(PrivateSettlementSidecarStoreErrorV1::Unavailable),
                "a manifest the committed receipt contradicts is refused after restart"
            );
            assert_eq!(
                crate::private_settlement::state::retained_read_height_v1(
                    &state.view(),
                    &sibling.manifest
                ),
                Ok(0)
            );
        }

        #[test]
        fn retained_reads_end_at_signed_retention() {
            let retained = RetainedFixtureV1::provisional();
            let retention = retained.availability.body.retention_until_height;
            let responder = retained.validator(0);
            let reader = retained.validator(1);
            assert!(
                retained
                    .committee_read(&responder, &reader, retention)
                    .is_ok()
            );
            for height in [10, retention + 1] {
                assert_eq!(
                    retained.committee_read(&responder, &reader, height).err(),
                    Some(PrivateSettlementSidecarStoreErrorV1::Unavailable),
                    "height {height}"
                );
            }
            assert_eq!(retained.store.prune(retention + 1), Ok(1));
            assert_eq!(
                retained
                    .committee_read(&responder, &reader, retention)
                    .err(),
                Some(PrivateSettlementSidecarStoreErrorV1::Unavailable)
            );
        }

        #[test]
        fn a_released_provisional_record_is_still_served() {
            let retained = RetainedFixtureV1::provisional();
            let receipt = global_receipt_fixture(&retained.fixture);
            assert_eq!(
                retained.store.reconcile_committed_state_v1(
                    retained.digest,
                    Some(&receipt),
                    None,
                    15
                ),
                Ok(PrivateSettlementReconciliationOutcomeV1::Finalized)
            );
            assert!(
                retained
                    .committee_read(&retained.validator(0), &retained.validator(1), 15)
                    .is_ok(),
                "release only ends the quota charge"
            );
        }

        #[test]
        fn a_promoted_record_serves_the_same_retained_view() {
            let retained = RetainedFixtureV1::provisional();
            let responder = retained.validator(0);
            let reader = retained.validator(2);
            let before = retained
                .committee_read(&responder, &reader, 12)
                .expect("provisional view");
            assert_eq!(
                retained.store.promote(retained.fixture.sidecar.clone()),
                Ok(PrivateSettlementSidecarStoreOutcomeV1::Stored)
            );
            assert_eq!(retained.committee_read(&responder, &reader, 12), Ok(before));
            assert_eq!(
                retained.committee_read(&responder, &outsider(), 12).err(),
                Some(PrivateSettlementSidecarStoreErrorV1::Unavailable)
            );
        }
    }
}
