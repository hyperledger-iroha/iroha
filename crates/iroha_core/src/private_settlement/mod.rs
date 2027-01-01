//! Atomic private-settlement runtime helpers.

/// Online governed auditor validation and approval.
pub mod auditor;
/// Fsync-before-share restricted-DA availability certification.
pub mod availability;
/// Exact signed-transaction binding for the global finalization carrier.
pub(crate) mod carrier;
/// Committee verification and durable Prepare staging.
pub(crate) mod committee;
/// Test-only reference projection for bundle-level phase ordering.
///
/// Production coordination belongs to the neutral sponsor and is implemented
/// by `iroha::client::private_settlement`; participant nodes independently
/// validate the complete barrier and the global carrier. Keeping this model
/// test-only avoids creating a second node-owned coordinator path.
#[cfg(test)]
pub(crate) mod coordinator;
#[cfg(any(test, feature = "iroha-core-tests"))]
pub use global_state::registration_fixture::PreparedRegistration;
/// Globally replicated roots, replay items, outputs, and receipts.
pub(crate) mod global_state;
/// Bounded operational Prepare/Commit voting and durable QC handoff.
pub mod phase;
/// Committed private-settlement extension policy and original local refusal ownership.
pub(crate) mod policy;
/// One-shot process cuts for real-process restart trials; shipping builds never compile them.
#[cfg(any(test, feature = "test-network-private-settlement-evidence"))]
pub(crate) mod process_cut;
/// Purpose-separated participant votes, quorum certificates, and receipts.
pub(crate) mod protocol;
/// Durable access-controlled restricted sidecar storage.
pub mod sidecar_store;
/// Validator-derived pool transitions and durable verified-leg tokens.
pub(crate) mod state;

#[cfg(any(test, feature = "iroha-core-tests"))]
pub use auditor::approve_private_settlement_leg_v1;
pub use auditor::{
    PrivateSettlementAuditEvaluationV1, PrivateSettlementAuditPolicyEvaluatorV1,
    PrivateSettlementAuditorApprovalErrorV1, PrivateSettlementAuditorCredentialErrorV1,
    PrivateSettlementAuditorCredentialProviderV1, SoftwarePrivateSettlementAuditorCredentialsV1,
    SoftwarePrivateSettlementAuditorKeyringCredentialsV1,
    approve_private_settlement_leg_with_provider_v1,
};
#[cfg(test)]
pub use availability::aggregate_private_settlement_availability_shares_v1;
pub use availability::{
    PrivateSettlementAvailabilityErrorV1, PrivateSettlementAvailabilitySignerV1,
    verify_private_settlement_audit_approval_acknowledgement_attestation_v1,
    verify_private_settlement_auditor_view_attestation_v1,
    verify_private_settlement_availability_share_v1,
};
pub use carrier::private_settlement_carrier_frame_bytes_v1;
pub use committee::PrivateSettlementCommitteeErrorV1;
pub use phase::{PrivateSettlementPhaseErrorV1, PrivateSettlementPhaseSignerV1};
pub use policy::read as read_private_settlement_policy_v1;
pub use protocol::{
    PrivateSettlementCommitteeAuthorityErrorV1, validate_private_settlement_committee_authority_v1,
};
pub use sidecar_store::{
    PRIVATE_SETTLEMENT_RECONCILIATION_MAX_PAGE_RECORDS_V1,
    PRIVATE_SETTLEMENT_SIDECAR_DEFAULT_MAX_RECORDS_V1,
    PRIVATE_SETTLEMENT_SIDECAR_DEFAULT_MAX_TOTAL_BYTES_V1,
    PRIVATE_SETTLEMENT_SIDECAR_HARD_MAX_RECORDS_V1,
    PRIVATE_SETTLEMENT_SIDECAR_HARD_MAX_TOTAL_BYTES_V1,
    PRIVATE_SETTLEMENT_SIDECAR_MAX_RECORD_BYTES_V1, PrivateSettlementAuditCollectionOutcomeV1,
    PrivateSettlementAuditorSidecarViewV1, PrivateSettlementAuthenticatedAuditorViewV1,
    PrivateSettlementAuthenticatedRetainedAuditorViewV1, PrivateSettlementCommitteeSidecarViewV1,
    PrivateSettlementFileSidecarStoreV1, PrivateSettlementPublicBundleStatusV1,
    PrivateSettlementPublicSidecarStatusV1, PrivateSettlementReconciliationCandidateV1,
    PrivateSettlementReconciliationOutcomeV1, PrivateSettlementReconciliationPageV1,
    PrivateSettlementRestrictedSidecarV1, PrivateSettlementRetainedCommitteeViewV1,
    PrivateSettlementRetainedLegMaterialV1, PrivateSettlementSidecarLifecycleV1,
    PrivateSettlementSidecarObligationsV1, PrivateSettlementSidecarStoreConfigV1,
    PrivateSettlementSidecarStoreErrorV1, PrivateSettlementSidecarStoreOutcomeV1,
    PrivateSettlementSponsorPhaseCertificatesV1,
};
#[cfg(any(test, feature = "test-network-private-settlement-evidence"))]
pub use sidecar_store::{
    PrivateSettlementStagedLockCountsV1, PrivateSettlementStagedLockEvidenceV1,
};
// The phase endpoint redacts this distinction. Integration tests check it against
// the spent keys authenticated by the same block as the returned receipt.
#[cfg(feature = "iroha-core-tests")]
pub use state::{PrivateSettlementStateErrorV1, check_private_settlement_replay_v1};
pub use state::{
    fetch_private_settlement_auditor_view_v1, fetch_private_settlement_retained_auditor_view_v1,
    fetch_private_settlement_retained_committee_view_v1,
};
