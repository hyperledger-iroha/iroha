//! Standalone qualification cases for governed capsule padding classes and pool reuse.
//!
//! The ignored tests in this module run outside the measured campaign. They take no bound
//! request, add no campaign kind, and change neither the happy-day nor the cold evidence sets,
//! their stdout or their timing. A real-process case writes an owner-only receipt directory
//! named by `APS_QUALIFICATION_RECEIPT_DIR`: a canonical JSON index (`receipt.json`) and
//! restricted canonical-Norito records. The records hold encrypted capsules, statements,
//! deltas and complete World hash snapshots, never plaintext, secret keys, openings, paths or
//! proof bytes; the index holds only digests, sizes, heights, verifier names and the canonical
//! temporary and network directories the case observed at launch.
//! `aps_qualification_receipt_check` re-checks a retained directory against the run wrapper's
//! record without starting peers.
#![cfg(unix)]

#[path = "atomic_private_settlement_pool_head.rs"]
mod pool_head;

use super::*;
use atomic_private_settlement_onecall::N3SdkFlow;
use iroha::client::VerifiedPrivateSettlementReceipt;
use iroha::data_model::{
    ValidationFail, isi::error::InstructionExecutionError,
    transaction::error::TransactionRejectionReason,
};
use iroha_core::private_settlement::{
    verify_private_settlement_audit_approval_acknowledgement_attestation_v1,
    verify_private_settlement_auditor_view_attestation_v1,
};
use iroha_core_privacy::privacy_engines::{
    atomic_private_settlement::{
        AtomicPrivateSettlementAuthorizedWalletLegV1, AtomicPrivateSettlementInputSecretV1,
        atomic_private_settlement_program_id_v1,
        audit::{
            open_private_settlement_audit_capsule_v1,
            private_settlement_capsule_plaintext_capacity_v1,
        },
        inspect_atomic_private_settlement_authorized_leg_v1,
        prepare_atomic_private_settlement_authorization_inputs_v1,
        prepare_atomic_private_settlement_leg_v1,
    },
    ivm_private_note::PRIVATE_NOTE_TREE_DEPTH_V1,
    proof_managed_accumulator::{
        ProofManagedFrontierPartsV1, append_proof_managed_commitments_v1,
        build_proof_managed_frontier_v1,
    },
};
use iroha_crypto::PublicKey;
use iroha_data_model::{
    NetworkId,
    block::consensus::SumeragiRootScope,
    isi::private_settlement::RotatePrivateSettlementPoolPolicyV1,
    nexus::{
        PRIVATE_SETTLEMENT_ML_KEM_768_CIPHERTEXT_BYTES_V1, PRIVATE_SETTLEMENT_WRAPPED_DEK_BYTES_V1,
        PrivateSettlementAuditApprovalAcknowledgementAttestationBodyV1,
        PrivateSettlementAuditApprovalAcknowledgementAttestationV1,
        PrivateSettlementAuditApprovalBodyV1, PrivateSettlementAuditApprovalV1,
        PrivateSettlementAuditCapsuleV1, PrivateSettlementAuditorViewAttestationBodyV1,
        PrivateSettlementAuditorViewAttestationV1, PrivateSettlementAuthorityCatalogV1,
        PrivateSettlementContextRequestV1, PrivateSettlementContextsProofV1,
        PrivateSettlementPhaseBodyV1, PrivateSettlementPhaseCertificateV1,
        PrivateSettlementPhaseV1, PrivateSettlementPoolGovernanceProjectionV1,
        PrivateSettlementPoolGovernanceRevisionV1, PrivateSettlementPoolKeyV1,
        PrivateSettlementPoolStateV1, PrivateSettlementPrepareBarrierV1,
        PrivateSettlementProofIntentV1, PrivateSettlementReceiptV1,
        PrivateSettlementSidecarAvailabilityBodyV1, PrivateSettlementSidecarAvailabilityV1,
        PrivateSettlementWrappedDekV1, private_settlement_proof_digest_v1,
        private_settlement_sidecar_material_bytes_len_v1,
        private_settlement_sidecar_material_digest_v1,
        validate_private_settlement_authority_cryptography_v1,
    },
    parameter::system::ConsensusMode,
    privacy::{PrivacyNamespaceScopeV1, PrivacyPoolProgramNamespaceV1, PrivacyRuntimeNamespaceV1},
    sumeragi_finality::{
        MAX_WORLD_STATE_SNAPSHOT_BYTES_V1, SignedGenesisPinsV1, SumeragiFinalityVerifier,
        VerifiedSumeragiBlock, authenticate_signed_genesis_v1, native_world_schema_family_v1,
    },
};
use iroha_fs::PrivateDirectory;
use iroha_torii_shared::private_settlement_api::{
    PrivateSettlementAuditApprovalRequestV1 as ApprovalRequest,
    PrivateSettlementAuditApprovalResponseV1,
    PrivateSettlementAuditorCapsuleRequestV1 as CapsuleRequest,
    PrivateSettlementAuditorCapsuleResponseV1, PrivateSettlementLifecycleDtoV1 as Lifecycle,
    validate_private_settlement_audit_approval_response_v1,
    validate_private_settlement_auditor_capsule_response_v1,
};
use std::{num::NonZeroU64, os::unix::fs::PermissionsExt as _};

/// Owner-only receipt directory of one qualification run (test-only; read by no other tool).
const RECEIPT_DIR_ENV: &str = "APS_QUALIFICATION_RECEIPT_DIR";
/// The run wrapper's record of the qualification run the checker examines.
const RUN_RECORD_ENV: &str = "APS_QUALIFICATION_RUN_RECORD";
/// Source commit T of the build under qualification, set by the run wrapper after its
/// clean-tree check. The test executable carries no compiled commit; the executable and
/// validator digests bind the build.
const COMMIT_ENV: &str = "APS_QUALIFICATION_COMMIT";
/// Another retained run of the same case, from which the mutation self-test borrows records.
const OTHER_RECEIPT_DIR_ENV: &str = "APS_QUALIFICATION_OTHER_RECEIPT_DIR";
/// A retained mixed-class run, whose settlement the rotation self-test substitutes (N12).
const MIXED_RECEIPT_DIR_ENV: &str = "APS_QUALIFICATION_MIXED_RECEIPT_DIR";
/// The test network's override of the base it creates network directories under
/// (`iroha_test_network`'s `TEMPDIR_IN_ENV`); without it the base is TMPDIR.
const NETWORK_TMP_DIR_ENV: &str = "TEST_NETWORK_TMP_DIR";
/// Name prefix of every network directory the test network creates
/// (`iroha_test_network`'s `TEMPDIR_PREFIX`).
const NETWORK_DIR_PREFIX: &str = "irohad_test_network_";
const RECEIPT_FILE: &str = "receipt.json";
const RECEIPT_VERSION: u8 = 1;
const RUN_RECORD_VERSION: u8 = 1;
const RECORD_EXTENSION: &str = ".norito";
const MAX_RECORD_BYTES: usize = 1024 * 1024;
/// A context frame is a complete World hash snapshot; the client bounds it at this size.
const MAX_CONTEXT_RECORD_BYTES: usize = MAX_WORLD_STATE_SNAPSHOT_BYTES_V1;
const MAX_INDEX_BYTES: usize = 1024 * 1024;
const MAX_FAILURES: usize = 64;
const CASE_MIXED_CLASS: &str = "mixed_class";
const CASE_ROTATION: &str = "rotation";
const MIXED_CLASS_TEST_FN: &str = "aps_qualification_mixed_class_settlement";
const ROTATION_TEST_FN: &str = "aps_qualification_rotation_historical_read";
const CHECK_TEST_FN: &str = "aps_qualification_receipt_check";
const SELF_TEST_FN: &str = "aps_qualification_receipt_mutation_self_test";
/// Every leg of a qualification settlement.
const LEG_COUNT: usize = 3;
/// The reused pool A1 is ordinal 1, which is not the reimbursement leg.
const ROTATED_ORDINAL: u8 = 1;
/// Exact proof length of the genuine APZ1 finite profile, asserted by the producer.
const GENUINE_PROOF_BYTES: u64 = 2_527_280;
/// Canonical sizes for a single Ed25519 auditor with a committed account ID.
/// The sealing tests independently pin all three classes against actual frames.
const KIB16_CAPSULE_NORITO_BYTES: u64 = 18_004;
/// Canonical `KiB64` capsule with the same signer and recipient layout.
const KIB64_CAPSULE_NORITO_BYTES: u64 = 67_156;
/// Canonical `KiB256` capsule with the same signer and recipient layout.
const KIB256_CAPSULE_NORITO_BYTES: u64 = 263_764;
/// Bound on attempts to land a rotation at its executing height.
const ROTATION_MAX_ATTEMPTS: usize = 6;
const ROTATION_APPLIED: &str = "applied";
const ROTATION_REJECTED: &str = "rejected";
/// The node's one outward message for every rotation refusal (`iroha_core`
/// `smartcontracts/isi/private_settlement.rs`, `invalid_pool_activation`).
const ROTATION_REJECTION_MESSAGE: &str =
    "private-settlement pool activation is invalid or inactive";
/// Stage 6's refusal of a successor policy that changes an auditor's stable identity (APS-T09).
const SUCCESSOR_AUDITOR_IDENTITY_REFUSAL: &str =
    "settlement 1's A1 policy does not keep revision 1's stable auditor identities (APS-T09)";
const ROTATION_FAILED_ATTEMPT_CAUSE: &str = "REASONED: the node erases every rotation refusal to one message; a failed attempt is read as a height refusal only because it was rejected at a block height other than its target and the identical body except its height applied at its own target";
/// Status of every stale-credential refusal. Torii answers an access-policy denial as
/// unavailable (`iroha_torii` `private_settlement.rs`, `private_settlement_unavailable`), the
/// same answer as for an unknown payload; the paired current-credential read at the same
/// endpoint, payload and request is what shows the sidecar was there.
const STALE_POLICY_STATUS: u16 = 404;
/// The only place the public client exposes the status of a refused capsule fetch.
const STALE_POLICY_STATUS_SOURCE: &str = "sdk_error_text";
/// Exact shape of the client's refused-fetch error (`iroha` `client/private_settlement.rs`,
/// `decode_private_settlement_response_with_status_v1`, context
/// `private-settlement auditor capsule fetch failed`).
const CAPSULE_FETCH_STATUS_PREFIX: &str =
    "private-settlement auditor capsule fetch failed: unexpected HTTP status ";
const CAPSULE_FETCH_STATUS_SUFFIX: &str = "; expected 200 OK";
/// The exact error text of a 404 refusal.
const STALE_POLICY_ERROR_TEXT: &str = "private-settlement auditor capsule fetch failed: unexpected HTTP status 404 Not Found; expected 200 OK";
const SECOND_INPUT_NOTE: &str = "origin_reserve";
const SECOND_INPUT_WITNESS_SOURCE: &str = "test_local_path_builder";
/// Expected A1 frontier epochs and sizes: origin, after settlement 0, after settlement 1.
const POOL_CHAIN_EPOCHS: [u64; 3] = [1, 2, 3];
const POOL_CHAIN_SIZES: [u64; 3] = [2, 5, 8];
const ROTATED_GOVERNANCE_REVISION: u64 = 2;
const CUT_POINTS: [&str; 4] = ["s0-cut", "rotated", "s1-cut", "s1-final"];
const AVAILABILITY_VERIFIED_BY: &str = "approve_private_settlement_leg_v1 (iroha_core private_settlement/auditor.rs:608), in-harness on this exact certificate";
const AUDITOR_VIEW_VERIFIED_BY: &str = "iroha_torii_shared::private_settlement_api::validate_private_settlement_auditor_capsule_response_v1";
const ACKNOWLEDGEMENT_VERIFIED_BY: &str = "iroha_torii_shared::private_settlement_api::validate_private_settlement_audit_approval_response_v1";
const VIEW_ATTESTATION_VERIFIED_BY: &str =
    "iroha_core::private_settlement::verify_private_settlement_auditor_view_attestation_v1";
const ACKNOWLEDGEMENT_ATTESTATION_VERIFIED_BY: &str = "iroha_core::private_settlement::verify_private_settlement_audit_approval_acknowledgement_attestation_v1";
const APPROVAL_VERIFIED_BY: &str = "PrivateSettlementAuditApprovalV1::verify and PrivateSettlementAuditApprovalV1::verify_signature";
const AUTHORITY_VERIFIED_BY: &str =
    "iroha_data_model::nexus::validate_private_settlement_authority_cryptography_v1";
const BARRIER_VERIFIED_BY: &str = "Client::build_private_settlement_prepare_barrier_v1 over the retained parts, equal to the retained barrier";
const RECEIPT_VERIFIED_BY: &str = "VerifiedPrivateSettlementReceipt from wait_for_identical_receipt, equal to the retained receipt";
const CUT_VERIFIED_BY: &str = "Client::get_private_settlement_context_async, then PrivateSettlementContextsProofV1::verify against the SumeragiFinalityVerifier block at the cut height, in-harness";
const OFFLINE_AVAILABILITY_SIGNATURE: &str = "offline_via_auditor_capsule_response_validator";
const OFFLINE_AVAILABILITY_KEYS: &str = "aggregate signature and every proof of possession of the retained `authorities` roster, which the view's committee_authority must equal; the retained certificate record must be byte-equal to the certificate inside the view";

/// What the offline checker cannot establish from the retained records, and the evidence that
/// covers each item instead.
const NOT_CHECKED_OFFLINE: [(&str, &str); 9] = [
    (
        "pool_state_cut_authentication",
        "verified in-harness against the finality-verified block at fetch; recorded per cut as cut_verification",
    ),
    (
        "committee_assignment_against_state",
        "the chain's acceptance of the finalized bundle, whose quorum certificates core verified against State at the authority context height",
    ),
    (
        "native_proof_verification",
        "the Prepare certificates, signed only after native proof verification and re-verified offline in the barrier rebuild",
    ),
    (
        "receipt_commit_certificate_signatures",
        "in_harness_checks.receipt: the SDK-verified receipt from wait_for_identical_receipt; offline, every Commit body is bound to the barrier's prepared bundle digest",
    ),
    (
        "receipt_inclusion_and_finalized_height",
        "in_harness_checks.receipt: wait_for_identical_receipt over finalized blocks",
    ),
    (
        "capsule_plaintext_and_auditor_opening",
        "in-harness approve_private_settlement_leg_v1 per leg and open_private_settlement_audit_capsule_v1 with the revision-1 key for the historical read; plaintext is never written",
    ),
    (
        "rotation_rejection_cause",
        "each failed attempt's erased message and its rejected-at height, and the identical body applied at its target (REASONED)",
    ),
    (
        "reject_code_not_observable_through_sdk",
        "the public client reads x-iroha-reject-code only for availability responses; each stale-credential refusal records the HTTP status parsed from the client's exact error text, never a reject code, beside the paired current-credential read of the same endpoint, payload and request",
    ),
    (
        "signed_genesis_authentication",
        "the harness built the network, authenticated its signed genesis block against the pins and walked finality from it; offline the network identifier is recomputed from the stated genesis block hash and every signed body must bind it, but the hash itself is not authenticated",
    ),
];

// ---------------------------------------------------------------------------------------------
// Receipt index (`receipt.json`, canonical JSON, lowercase hex)
// ---------------------------------------------------------------------------------------------

/// One retained record file named by the receipt index.
#[derive(Clone, Debug, PartialEq, Eq, norito::JsonSerialize, norito::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct QualificationRecordRefV1 {
    file: String,
    sha256: String,
    bytes: u64,
}

/// One verifier the harness ran on the exact object it retained.
#[derive(Clone, Debug, PartialEq, Eq, norito::JsonSerialize, norito::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct QualificationVerifierCheckV1 {
    ok: bool,
    verified_by: String,
}

/// The availability certificate's in-harness verification and its offline re-verification.
#[derive(Clone, Debug, PartialEq, Eq, norito::JsonSerialize, norito::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct QualificationAvailabilityCheckV1 {
    ok: bool,
    verified_by: String,
    offline_reverified: bool,
}

/// Per-leg verifiers run in the harness.
#[derive(Clone, Debug, PartialEq, Eq, norito::JsonSerialize, norito::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct QualificationLegChecksV1 {
    availability_certificate: QualificationAvailabilityCheckV1,
    auditor_view: QualificationVerifierCheckV1,
    acknowledgement: QualificationVerifierCheckV1,
    view_attestation: QualificationVerifierCheckV1,
    acknowledgement_attestation: QualificationVerifierCheckV1,
    approval: QualificationVerifierCheckV1,
    authority_cryptography: QualificationVerifierCheckV1,
}

impl QualificationLegChecksV1 {
    fn verified() -> Self {
        Self {
            availability_certificate: QualificationAvailabilityCheckV1 {
                ok: true,
                verified_by: AVAILABILITY_VERIFIED_BY.to_owned(),
                offline_reverified: true,
            },
            auditor_view: verifier_check(AUDITOR_VIEW_VERIFIED_BY),
            acknowledgement: verifier_check(ACKNOWLEDGEMENT_VERIFIED_BY),
            view_attestation: verifier_check(VIEW_ATTESTATION_VERIFIED_BY),
            acknowledgement_attestation: verifier_check(ACKNOWLEDGEMENT_ATTESTATION_VERIFIED_BY),
            approval: verifier_check(APPROVAL_VERIFIED_BY),
            authority_cryptography: verifier_check(AUTHORITY_VERIFIED_BY),
        }
    }
}

/// Per-settlement verifiers run in the harness.
#[derive(Clone, Debug, PartialEq, Eq, norito::JsonSerialize, norito::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct QualificationSettlementChecksV1 {
    prepare_barrier: QualificationVerifierCheckV1,
    receipt: QualificationVerifierCheckV1,
}

impl QualificationSettlementChecksV1 {
    fn verified() -> Self {
        Self {
            prepare_barrier: verifier_check(BARRIER_VERIFIED_BY),
            receipt: verifier_check(RECEIPT_VERIFIED_BY),
        }
    }
}

/// Verifiers the harness ran on the historical view.
#[derive(Clone, Debug, PartialEq, Eq, norito::JsonSerialize, norito::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct QualificationHistoricalChecksV1 {
    auditor_view: QualificationVerifierCheckV1,
    view_attestation: QualificationVerifierCheckV1,
}

impl QualificationHistoricalChecksV1 {
    fn verified() -> Self {
        Self {
            auditor_view: verifier_check(AUDITOR_VIEW_VERIFIED_BY),
            view_attestation: verifier_check(VIEW_ATTESTATION_VERIFIED_BY),
        }
    }
}

fn verifier_check(verified_by: &str) -> QualificationVerifierCheckV1 {
    QualificationVerifierCheckV1 {
        ok: true,
        verified_by: verified_by.to_owned(),
    }
}

/// One participant leg of one settlement, keyed by its ordinal.
#[derive(Clone, Debug, PartialEq, Eq, norito::JsonSerialize, norito::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct QualificationLegIndexV1 {
    ordinal: u8,
    class: String,
    audit_policy_digest: String,
    audit_policy_revision: u64,
    authority_digest: String,
    availability_certificate_digest: String,
    view_digest: String,
    approval_digest: String,
    acknowledgement_digest: String,
    capsule_norito_bytes: u64,
    proof_bytes: u64,
    original_sidecar_digest: String,
    original_capsule_digest: String,
    records: BTreeMap<String, QualificationRecordRefV1>,
    in_harness_checks: QualificationLegChecksV1,
}

/// One finalized settlement.
#[derive(Clone, Debug, PartialEq, Eq, norito::JsonSerialize, norito::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct QualificationSettlementIndexV1 {
    index: u8,
    network_id: String,
    bundle_id: String,
    manifest_digest: String,
    authority_context_height: u64,
    expiry_height: u64,
    prepared_bundle_digest: String,
    finalized_height: u64,
    receipt_digest: String,
    records: BTreeMap<String, QualificationRecordRefV1>,
    in_harness_checks: QualificationSettlementChecksV1,
    legs: Vec<QualificationLegIndexV1>,
}

/// One submission of A1's rotation at a targeted executing height.
#[derive(Clone, Debug, PartialEq, Eq, norito::JsonSerialize, norito::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct QualificationRotationAttemptV1 {
    target_height: u64,
    /// Authenticated height of the block that applied or rejected the transaction.
    executed_height: u64,
    outcome: String,
    /// The node's outward message for a rejected attempt; empty for the applied one.
    message: String,
}

/// A1's rotation to the next revision, with every attempt.
#[derive(Clone, Debug, PartialEq, Eq, norito::JsonSerialize, norito::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct QualificationRotationIndexV1 {
    ordinal: u8,
    pool_id: String,
    original_class: String,
    rotated_class: String,
    original_policy_digest: String,
    rotated_policy_digest: String,
    attempts: Vec<QualificationRotationAttemptV1>,
    failed_attempt_cause: String,
}

/// One endpoint's refusal of the historical read under revision 1's access policy and signer.
///
/// The call, endpoint, payload digest and request shape are those of the paired
/// current-credential read; only the credentials differ.
#[derive(Clone, Debug, PartialEq, Eq, norito::JsonSerialize, norito::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct QualificationEndpointRefusalV1 {
    /// Position in the committee roster, which the endpoint list follows.
    endpoint: u8,
    refused: bool,
    /// HTTP status parsed from `error_text`.
    status: u16,
    status_source: String,
    /// The client's exact error text; it names no key, path or plaintext.
    error_text: String,
}

/// One endpoint's historical read under revision 2's access policy and signer.
#[derive(Clone, Debug, PartialEq, Eq, norito::JsonSerialize, norito::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct QualificationEndpointViewV1 {
    endpoint: u8,
    view_digest: String,
}

/// The credential that authorized the historical read.
#[derive(Clone, Debug, PartialEq, Eq, norito::JsonSerialize, norito::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct QualificationAccessCredentialV1 {
    policy_digest: String,
    auditor_signing_public_key: String,
}

/// The key that opened the historical capsule; the key itself is never written.
#[derive(Clone, Debug, PartialEq, Eq, norito::JsonSerialize, norito::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct QualificationDecryptionKeyV1 {
    policy_digest: String,
    key_epoch: u64,
    capsule_opened: bool,
    /// The current revision's decryption secret failed to open the historical capsule.
    current_revision_decryption_refused: bool,
}

/// Settlement 0's A1 sidecar read again after the rotation.
#[derive(Clone, Debug, PartialEq, Eq, norito::JsonSerialize, norito::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct QualificationHistoricalReadIndexV1 {
    settlement: u8,
    ordinal: u8,
    /// Revision 1, fixed in the capsule: the view's `audit_policy`.
    historical_policy_digest: String,
    /// Revision 2, which authorized the read: the view's `access_audit_policy`.
    access_policy_digest: String,
    /// Per endpoint in roster order, the view revision 2's credentials returned.
    access_with_current_policy: Vec<QualificationEndpointViewV1>,
    /// Per endpoint in roster order, the paired refusal under revision 1's credentials.
    access_with_stale_policy: Vec<QualificationEndpointRefusalV1>,
    /// The quorum read under revision 1's credentials failed.
    quorum_with_stale_policy_refused: bool,
    access_credential: QualificationAccessCredentialV1,
    decryption_key: QualificationDecryptionKeyV1,
    /// The quorum read under revision 2's credentials.
    quorum_view_digest: String,
    records: BTreeMap<String, QualificationRecordRefV1>,
    in_harness_checks: QualificationHistoricalChecksV1,
}

/// One spend of A1, read from a finalized receipt.
#[derive(Clone, Debug, PartialEq, Eq, norito::JsonSerialize, norito::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct QualificationPoolSpendV1 {
    settlement: u8,
    ordinal: u8,
    bundle_id: String,
    receipt_digest: String,
    /// The retained root the spend proved membership under, and its epoch.
    anchor_epoch: u64,
    anchor_root: String,
    tree_size_before: u64,
    tree_size_after: u64,
}

/// A1's head read after the rotation.
#[derive(Clone, Debug, PartialEq, Eq, norito::JsonSerialize, norito::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct QualificationPoolHeadV1 {
    epoch: u64,
    root: String,
    tree_size: u64,
    restricted_pool_policy_digest: String,
}

/// A1's committed frontier read after settlement 1.
#[derive(Clone, Debug, PartialEq, Eq, norito::JsonSerialize, norito::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct QualificationFrontierV1 {
    epoch: u64,
    root: String,
    tree_size: u64,
}

/// How settlement 1's A1 input was supplied.
#[derive(Clone, Debug, PartialEq, Eq, norito::JsonSerialize, norito::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct QualificationSecondInputV1 {
    note: String,
    leaf_position: u32,
    witness_source: String,
    path_root_equals_current_root: bool,
}

/// The live in-harness authentication of one context cut.
#[derive(Clone, Debug, PartialEq, Eq, norito::JsonSerialize, norito::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct QualificationCutVerificationV1 {
    function: String,
    height: u64,
    block_hash: String,
}

/// One retained A1 context cut.
#[derive(Clone, Debug, PartialEq, Eq, norito::JsonSerialize, norito::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct QualificationCutV1 {
    point: String,
    height: u64,
    bytes: u64,
    sha256: String,
    cut_verification: QualificationCutVerificationV1,
}

/// A1 from its activation through both spends.
#[derive(Clone, Debug, PartialEq, Eq, norito::JsonSerialize, norito::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct QualificationPoolChainIndexV1 {
    /// Lowercase hex of the canonical Norito route.
    route: String,
    pool_id: String,
    origin_commitments: Vec<String>,
    origin_root: String,
    spends: Vec<QualificationPoolSpendV1>,
    head_after_rotation: QualificationPoolHeadV1,
    committed_frontier_after: QualificationFrontierV1,
    second_input: QualificationSecondInputV1,
    fresh_nullifiers: bool,
    one_time_recipient_identifiers: bool,
    cuts: Vec<QualificationCutV1>,
    records: BTreeMap<String, QualificationRecordRefV1>,
}

/// The network the test built; the wrapper cannot know its genesis before the test runs.
#[derive(Clone, Debug, PartialEq, Eq, norito::JsonSerialize, norito::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct QualificationNetworkV1 {
    chain_id: String,
    /// Hash of the signed genesis block the test built and authenticated.
    genesis_block_hash: String,
    /// The identifier every signed body binds; `NetworkId::from_genesis_hash` of the above.
    network_id: String,
}

/// The temporary directories of one run as the case observed them right after its network
/// started, as canonical paths. The case records what it sees; the governed rule on these
/// paths lives in the checker (`check_run_identity`).
#[derive(Clone, Debug, PartialEq, Eq, norito::JsonSerialize, norito::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct QualificationLaunchV1 {
    /// Canonical `std::env::temp_dir()` of the test process (TMPDIR).
    tmpdir: String,
    /// Canonical `TEST_NETWORK_TMP_DIR`; `None` (JSON `null`) when the variable is unset.
    network_tmp_dir: Option<String>,
    /// Canonical `Network::env_dir()`: the network directory the harness actually created.
    network_dir: String,
}

/// Public index of one qualification run.
#[derive(Clone, Debug, PartialEq, Eq, norito::JsonSerialize, norito::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct QualificationReceiptV1 {
    version: u8,
    test: String,
    case: String,
    commit: String,
    test_binary_sha256: String,
    validator_binary_sha256: String,
    network: QualificationNetworkV1,
    launch: QualificationLaunchV1,
    settlements: Vec<QualificationSettlementIndexV1>,
    rotation: Option<QualificationRotationIndexV1>,
    historical_read: Option<QualificationHistoricalReadIndexV1>,
    pool_chain: Option<QualificationPoolChainIndexV1>,
}

/// The run wrapper's record of one qualification run (written by the wrapper, read here).
#[derive(Clone, Debug, PartialEq, Eq, norito::JsonSerialize, norito::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct QualificationRunRecordV1 {
    version: u8,
    test: String,
    commit: String,
    tree_clean: bool,
    /// The physical path the wrapper exported as TMPDIR (its `realpath`, no trailing slash).
    tmpdir: String,
    test_binary_sha256_before: String,
    validator_binary_sha256_before: String,
    test_binary_sha256_after: String,
    validator_binary_sha256_after: String,
    command: Vec<String>,
    started_utc: String,
    ended_utc: String,
    exit_code: i32,
    libtest_results: Vec<String>,
    receipt_sha256: String,
}

/// Identity a qualification receipt binds.
#[derive(Clone, Debug, PartialEq, Eq)]
struct QualificationIdentityV1 {
    test: String,
    commit: String,
    test_binary_sha256: String,
    validator_binary_sha256: String,
    network: QualificationNetworkV1,
    launch: QualificationLaunchV1,
}

// ---------------------------------------------------------------------------------------------
// Small shared helpers
// ---------------------------------------------------------------------------------------------

fn hash_hex(hash: &Hash) -> String {
    let bytes: &[u8; Hash::LENGTH] = hash.as_ref();
    hex::encode(bytes)
}

fn same_hex<E>(computed: std::result::Result<Hash, E>, stated: &str) -> bool {
    computed.is_ok_and(|hash| hash_hex(&hash) == stated)
}

fn network_hex(network_id: &NetworkId) -> String {
    hex::encode(network_id.as_bytes())
}

/// The network identifier a signed genesis block hash derives, by the public derivation.
fn network_id_of_genesis(genesis_block_hash: Hash) -> NetworkId {
    NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(genesis_block_hash))
}

/// The receipt's network record, refused unless `network_id` derives from the genesis hash.
fn network_record(
    chain_id: String,
    genesis_block_hash: Hash,
    network_id: NetworkId,
) -> Result<QualificationNetworkV1> {
    ensure!(!chain_id.is_empty(), "qualification chain id is empty");
    ensure!(
        network_id_of_genesis(genesis_block_hash) == network_id,
        "network identifier does not derive from the signed genesis block hash"
    );
    Ok(QualificationNetworkV1 {
        chain_id,
        genesis_block_hash: hash_hex(&genesis_block_hash),
        network_id: network_hex(&network_id),
    })
}

/// Whether a stated network record is well formed and its identifier recomputes from its
/// genesis block hash.
fn network_record_recomputes(network: &QualificationNetworkV1) -> bool {
    !network.chain_id.is_empty()
        && is_sha256_hex(&network.genesis_block_hash)
        && is_sha256_hex(&network.network_id)
        && hex::decode(&network.genesis_block_hash)
            .ok()
            .and_then(|bytes| <[u8; Hash::LENGTH]>::try_from(bytes).ok())
            .and_then(Hash::from_marked_bytes)
            .is_some_and(|hash| network_hex(&network_id_of_genesis(hash)) == network.network_id)
}

/// The HTTP status inside the client's exact refused-fetch error text, if the text has that
/// exact shape.
fn sdk_error_status(text: &str) -> Option<u16> {
    let status = text
        .strip_prefix(CAPSULE_FETCH_STATUS_PREFIX)?
        .strip_suffix(CAPSULE_FETCH_STATUS_SUFFIX)?;
    let (code, reason) = status.split_at_checked(3)?;
    if !code.bytes().all(|byte| byte.is_ascii_digit())
        || !(reason.is_empty() || reason.starts_with(' '))
    {
        return None;
    }
    code.parse().ok()
}

/// One endpoint's stale-credential outcome as the client reported it.
fn endpoint_refusal(endpoint: u8, error_text: String) -> QualificationEndpointRefusalV1 {
    QualificationEndpointRefusalV1 {
        endpoint,
        refused: true,
        status: sdk_error_status(&error_text).unwrap_or(0),
        status_source: STALE_POLICY_STATUS_SOURCE.to_owned(),
        error_text,
    }
}

/// Whether a stale-credential refusal is the expected 404, read from the exact client text.
fn refusal_is_stale_unavailable(refusal: &QualificationEndpointRefusalV1, endpoint: usize) -> bool {
    usize::from(refusal.endpoint) == endpoint
        && refusal.refused
        && refusal.status == STALE_POLICY_STATUS
        && refusal.status_source == STALE_POLICY_STATUS_SOURCE
        && sdk_error_status(&refusal.error_text) == Some(refusal.status)
        && refusal.error_text == STALE_POLICY_ERROR_TEXT
}

fn pool_hex(pool_id: PrivacyPoolIdV1) -> String {
    hex::encode(pool_id.as_bytes())
}

fn root_hex(root: PrivacyRootV1) -> String {
    hex::encode(root.as_bytes())
}

fn commitment_hex(commitment: PrivacyCommitmentV1) -> String {
    hex::encode(commitment.as_bytes())
}

fn route_hex(route: &PrivateSettlementRouteV1) -> Result<String> {
    Ok(hex::encode(norito::encode_canonical(route)?))
}

fn canonical_len<T: norito::NoritoSerialize>(value: &T) -> Option<u64> {
    norito::encode_canonical(value)
        .ok()
        .and_then(|bytes| u64::try_from(bytes.len()).ok())
}

/// Exact names of the four capsule classes, as the Rust variants spell them.
const fn class_name(class: PrivateSettlementCapsulePaddingV1) -> &'static str {
    match class {
        PrivateSettlementCapsulePaddingV1::KiB4 => "KiB4",
        PrivateSettlementCapsulePaddingV1::KiB16 => "KiB16",
        PrivateSettlementCapsulePaddingV1::KiB64 => "KiB64",
        PrivateSettlementCapsulePaddingV1::KiB256 => "KiB256",
    }
}

/// Canonical capsule length of `class` with one Ed25519 auditor.
///
/// The `KiB16` anchor plus the difference of the shared frame capacities; only the ciphertext
/// width changes between these classes, and its length prefix keeps the same varint width
/// from `KiB16` upward. `KiB4` has a narrower prefix and no measured anchor.
fn expected_capsule_norito_bytes(class: PrivateSettlementCapsulePaddingV1) -> Option<u64> {
    let anchor =
        private_settlement_capsule_plaintext_capacity_v1(PrivateSettlementCapsulePaddingV1::KiB16);
    match class {
        PrivateSettlementCapsulePaddingV1::KiB4 => None,
        PrivateSettlementCapsulePaddingV1::KiB16
        | PrivateSettlementCapsulePaddingV1::KiB64
        | PrivateSettlementCapsulePaddingV1::KiB256 => {
            let extra =
                private_settlement_capsule_plaintext_capacity_v1(class).checked_sub(anchor)?;
            KIB16_CAPSULE_NORITO_BYTES.checked_add(u64::try_from(extra).ok()?)
        }
    }
}

/// The size reference applies to a policy with exactly one Ed25519 auditor.
fn capsule_size_reference(policy: &PrivateSettlementAuditPolicyV1) -> Option<u64> {
    let [auditor] = policy.body.auditors.as_slice() else {
        return None;
    };
    if auditor.signing_key.try_algorithm().ok() != Some(Algorithm::Ed25519) {
        return None;
    }
    expected_capsule_norito_bytes(policy.body.capsule_padding)
}

fn lowercase_hex_of_len(text: &str, lengths: &[usize]) -> bool {
    lengths.contains(&text.len())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn is_commit_hex(text: &str) -> bool {
    lowercase_hex_of_len(text, &[40, 64])
}

fn is_sha256_hex(text: &str) -> bool {
    lowercase_hex_of_len(text, &[64])
}

/// `YYYY-MM-DDTHH:MM:SSZ`, as `date -u +%Y-%m-%dT%H:%M:%SZ` prints it.
fn is_utc_stamp(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 20
        && bytes.iter().enumerate().all(|(index, byte)| match index {
            4 | 7 => *byte == b'-',
            10 => *byte == b'T',
            13 | 16 => *byte == b':',
            19 => *byte == b'Z',
            _ => byte.is_ascii_digit(),
        })
}

/// Whether `network_dir` names a network directory the harness created directly under `base`:
/// exactly `<base>/irohad_test_network_<suffix>`, compared as strings, so both paths must be in
/// the same canonical form (absolute, no trailing slash).
fn is_network_dir_under(base: &str, network_dir: &str) -> bool {
    Path::new(base).is_absolute()
        && network_dir
            .strip_prefix(base)
            .and_then(|rest| rest.strip_prefix('/'))
            .is_some_and(|name| {
                name.len() > NETWORK_DIR_PREFIX.len()
                    && name.starts_with(NETWORK_DIR_PREFIX)
                    && !name.contains('/')
            })
}

/// Full libtest name of a test function in this module.
fn qualification_test_name(function: &str) -> String {
    let module = module_path!();
    let module = module.split_once("::").map_or(module, |(_, rest)| rest);
    format!("{module}::{function}")
}

/// Hash of the canonical Norito receipt record; the data model has no receipt digest.
fn receipt_digest(
    receipt: &PrivateSettlementReceiptV1,
) -> std::result::Result<Hash, norito::Error> {
    norito::encode_canonical(receipt).map(Hash::new)
}

/// The proof-managed accumulator namespace of one atomic-settlement pool, as core derives it
/// (`iroha_core` `private_settlement/state.rs`, `settlement_namespace_v1`).
fn pool_namespace(pool_id: PrivacyPoolIdV1) -> Result<PrivacyRuntimeNamespaceV1> {
    let program_id = atomic_private_settlement_program_id_v1()
        .map_err(|error| eyre!("atomic-settlement program id: {error:?}"))?;
    Ok(PrivacyRuntimeNamespaceV1::new(
        PrivacyRuntimeProtocolIdV1::IrohaIvmPrivateNoteStarkV1,
        PrivacyNamespaceScopeV1::PoolProgram(PrivacyPoolProgramNamespaceV1 {
            pool_id,
            program_id,
        }),
    ))
}

/// Append `outputs` in order to `frontier` with the public accumulator.
fn append_outputs(
    namespace: PrivacyRuntimeNamespaceV1,
    frontier: &ProofManagedFrontierPartsV1,
    outputs: &[PrivacyCommitmentV1],
) -> Result<ProofManagedFrontierPartsV1> {
    Ok(append_proof_managed_commitments_v1(
        namespace,
        frontier.tree_size,
        frontier.leaf,
        &frontier.ommers,
        frontier.root,
        outputs,
    )?)
}

/// Whether a pool row carries exactly `frontier` at `epoch`.
fn row_matches(
    row: &PrivateSettlementPoolStateV1,
    frontier: &ProofManagedFrontierPartsV1,
    epoch: u64,
) -> bool {
    row.epoch == epoch
        && row.root == frontier.root
        && row.tree_size == frontier.tree_size
        && row.leaf == frontier.leaf
        && row.ommers == frontier.ommers
}

// ---------------------------------------------------------------------------------------------
// Record kinds, places and typed canonical decoding
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum RecordKind {
    Manifest,
    Authorities,
    PrepareBarrier,
    Receipt,
    Availability,
    AuditorView,
    Approval,
    Acknowledgement,
    /// The quorum read under the current access policy.
    HistoricalView,
    /// One endpoint's read under the current access policy, in roster order.
    HistoricalViewE0,
    HistoricalViewE1,
    HistoricalViewE2,
    HistoricalViewE3,
    PoolActivation,
    ContextS0Cut,
    ContextRotated,
    ContextS1Cut,
    ContextS1Final,
}

impl RecordKind {
    /// One per committee endpoint, in roster order.
    const HISTORICAL_ENDPOINTS: [Self; 4] = [
        Self::HistoricalViewE0,
        Self::HistoricalViewE1,
        Self::HistoricalViewE2,
        Self::HistoricalViewE3,
    ];
    const HISTORICAL: [Self; 5] = [
        Self::HistoricalView,
        Self::HistoricalViewE0,
        Self::HistoricalViewE1,
        Self::HistoricalViewE2,
        Self::HistoricalViewE3,
    ];
    const SETTLEMENT: [Self; 4] = [
        Self::Manifest,
        Self::Authorities,
        Self::PrepareBarrier,
        Self::Receipt,
    ];
    const LEG: [Self; 4] = [
        Self::Availability,
        Self::AuditorView,
        Self::Approval,
        Self::Acknowledgement,
    ];
    /// In `CUT_POINTS` order.
    const CONTEXTS: [Self; 4] = [
        Self::ContextS0Cut,
        Self::ContextRotated,
        Self::ContextS1Cut,
        Self::ContextS1Final,
    ];
    const POOL: [Self; 5] = [
        Self::PoolActivation,
        Self::ContextS0Cut,
        Self::ContextRotated,
        Self::ContextS1Cut,
        Self::ContextS1Final,
    ];
    const ALL: [Self; 18] = [
        Self::Manifest,
        Self::Authorities,
        Self::PrepareBarrier,
        Self::Receipt,
        Self::Availability,
        Self::AuditorView,
        Self::Approval,
        Self::Acknowledgement,
        Self::HistoricalView,
        Self::HistoricalViewE0,
        Self::HistoricalViewE1,
        Self::HistoricalViewE2,
        Self::HistoricalViewE3,
        Self::PoolActivation,
        Self::ContextS0Cut,
        Self::ContextRotated,
        Self::ContextS1Cut,
        Self::ContextS1Final,
    ];

    const fn name(self) -> &'static str {
        match self {
            Self::Manifest => "manifest",
            Self::Authorities => "authorities",
            Self::PrepareBarrier => "prepare-barrier",
            Self::Receipt => "receipt",
            Self::Availability => "availability",
            Self::AuditorView => "auditor-view",
            Self::Approval => "approval",
            Self::Acknowledgement => "acknowledgement",
            Self::HistoricalView => "historical-view",
            Self::HistoricalViewE0 => "historical-view-e0",
            Self::HistoricalViewE1 => "historical-view-e1",
            Self::HistoricalViewE2 => "historical-view-e2",
            Self::HistoricalViewE3 => "historical-view-e3",
            Self::PoolActivation => "a1-activation",
            Self::ContextS0Cut => "a1-context-s0-cut",
            Self::ContextRotated => "a1-context-rotated",
            Self::ContextS1Cut => "a1-context-s1-cut",
            Self::ContextS1Final => "a1-context-s1-final",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }

    const fn byte_limit(self) -> usize {
        match self {
            Self::ContextS0Cut
            | Self::ContextRotated
            | Self::ContextS1Cut
            | Self::ContextS1Final => MAX_CONTEXT_RECORD_BYTES,
            _ => MAX_RECORD_BYTES,
        }
    }
}

/// Where a record belongs in the index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RecordPlace {
    Settlement(u8),
    Leg(u8, u8),
    Pool,
}

impl RecordPlace {
    const fn settlement(self) -> Option<u8> {
        match self {
            Self::Settlement(settlement) | Self::Leg(settlement, _) => Some(settlement),
            Self::Pool => None,
        }
    }

    const fn ordinal(self) -> Option<u8> {
        match self {
            Self::Leg(_, ordinal) => Some(ordinal),
            Self::Pool => Some(ROTATED_ORDINAL),
            Self::Settlement(_) => None,
        }
    }

    /// The canonical flat file name of `kind` at this place.
    fn file_name(self, kind: RecordKind) -> String {
        match self {
            Self::Settlement(settlement) => {
                format!("s{settlement}-{}{RECORD_EXTENSION}", kind.name())
            }
            Self::Leg(settlement, ordinal) => {
                format!("s{settlement}-l{ordinal}-{}{RECORD_EXTENSION}", kind.name())
            }
            Self::Pool => format!("{}{RECORD_EXTENSION}", kind.name()),
        }
    }
}

/// One decoded record.
enum Record {
    Manifest(AtomicPrivateSettlementV1),
    Authorities(Vec<PrivateSettlementCommitteeAuthorityV1>),
    PrepareBarrier(PrivateSettlementPrepareBarrierV1),
    Receipt(PrivateSettlementReceiptV1),
    Availability(PrivateSettlementSidecarAvailabilityV1),
    View(Box<PrivateSettlementAuditorCapsuleResponseV1>),
    Approval(PrivateSettlementAuditApprovalV1),
    Acknowledgement(PrivateSettlementAuditApprovalResponseV1),
    Activation(Box<ActivatePrivateSettlementPoolV1>),
    Contexts(Box<PrivateSettlementContextsProofV1>),
}

/// Decode one exact canonical frame and require it to re-encode to the same bytes.
fn decode_exact<T>(bytes: &[u8]) -> Result<T>
where
    T: norito::NoritoSerialize,
    for<'de> T: norito::NoritoDeserialize<'de>,
{
    let value = norito::decode_canonical::<T>(bytes).wrap_err("decode canonical Norito record")?;
    ensure!(
        norito::encode_canonical(&value)? == bytes,
        "record does not re-encode to its exact bytes"
    );
    Ok(value)
}

/// Decode a context frame under the client's limits and require its exact bytes.
fn decode_contexts(bytes: &[u8]) -> Result<PrivateSettlementContextsProofV1> {
    let value = PrivateSettlementContextsProofV1::decode_frame(bytes)
        .wrap_err("decode context frame under the client's limits")?;
    ensure!(
        norito::encode_canonical(&value)? == bytes,
        "context frame does not re-encode to its exact bytes"
    );
    Ok(value)
}

fn decode_record(kind: RecordKind, bytes: &[u8]) -> Result<Record> {
    Ok(match kind {
        RecordKind::Manifest => Record::Manifest(decode_exact(bytes)?),
        RecordKind::Authorities => Record::Authorities(decode_exact(bytes)?),
        RecordKind::PrepareBarrier => Record::PrepareBarrier(decode_exact(bytes)?),
        RecordKind::Receipt => Record::Receipt(decode_exact(bytes)?),
        RecordKind::Availability => Record::Availability(decode_exact(bytes)?),
        RecordKind::AuditorView
        | RecordKind::HistoricalView
        | RecordKind::HistoricalViewE0
        | RecordKind::HistoricalViewE1
        | RecordKind::HistoricalViewE2
        | RecordKind::HistoricalViewE3 => Record::View(Box::new(decode_exact(bytes)?)),
        RecordKind::Approval => Record::Approval(decode_exact(bytes)?),
        RecordKind::Acknowledgement => Record::Acknowledgement(decode_exact(bytes)?),
        RecordKind::PoolActivation => Record::Activation(Box::new(decode_exact(bytes)?)),
        RecordKind::ContextS0Cut
        | RecordKind::ContextRotated
        | RecordKind::ContextS1Cut
        | RecordKind::ContextS1Final => Record::Contexts(Box::new(decode_contexts(bytes)?)),
    })
}

// ---------------------------------------------------------------------------------------------
// Evidence retained by a real-process case, and its in-harness verification
// ---------------------------------------------------------------------------------------------

/// Everything one leg retains, as the harness held it.
struct QualificationLegEvidenceV1 {
    /// Governed policy the harness configured for this leg's pool.
    policy: PrivateSettlementAuditPolicyV1,
    /// The complete certificate from the availability round.
    availability: PrivateSettlementSidecarAvailabilityV1,
    /// The signed representative of the `Collecting` view quorum.
    view: PrivateSettlementAuditorCapsuleResponseV1,
    approval: PrivateSettlementAuditApprovalV1,
    /// The signed representative of the `Audited` acknowledgement quorum.
    acknowledgement: PrivateSettlementAuditApprovalResponseV1,
    original_sidecar_digest: Hash,
    original_capsule_digest: Hash,
    /// Canonical capsule length the producer measured.
    capsule_norito_bytes: u64,
    proof_bytes: u64,
}

/// Everything one finalized settlement retains.
struct QualificationSettlementEvidenceV1 {
    manifest: AtomicPrivateSettlementV1,
    authorities: Vec<PrivateSettlementCommitteeAuthorityV1>,
    barrier: PrivateSettlementPrepareBarrierV1,
    receipt: PrivateSettlementReceiptV1,
    legs: Vec<QualificationLegEvidenceV1>,
    leg_checks: Vec<QualificationLegChecksV1>,
    checks: QualificationSettlementChecksV1,
}

/// Settlement 0's A1 sidecar read after the rotation, and the stale-policy outcomes.
struct QualificationHistoricalEvidenceV1 {
    /// The quorum read under revision 2's access policy and signer.
    view: PrivateSettlementAuditorCapsuleResponseV1,
    /// Per endpoint in roster order, the read under revision 2's access policy and signer.
    endpoint_views: Vec<PrivateSettlementAuditorCapsuleResponseV1>,
    /// Per endpoint in roster order, the paired read under revision 1's policy and signer.
    stale_refusals: Vec<QualificationEndpointRefusalV1>,
    quorum_with_stale_policy_refused: bool,
    access_signing_key: PublicKey,
    capsule_opened: bool,
    current_revision_decryption_refused: bool,
}

/// One A1 context cut the harness verified live.
struct QualificationCutEvidenceV1 {
    contexts: PrivateSettlementContextsProofV1,
    height: u64,
    block_hash: Hash,
}

/// A1's activation, its four verified cuts and how settlement 1's input was supplied.
struct QualificationPoolChainEvidenceV1 {
    activation: ActivatePrivateSettlementPoolV1,
    /// In `CUT_POINTS` order.
    cuts: [QualificationCutEvidenceV1; 4],
    second_input_leaf_position: u32,
    path_root_equals_current_root: bool,
}

/// The rotation case's complete evidence.
struct QualificationRotationCaseEvidenceV1<'a> {
    first: &'a QualificationSettlementEvidenceV1,
    second: &'a QualificationSettlementEvidenceV1,
    attempts: &'a [QualificationRotationAttemptV1],
    historical: &'a QualificationHistoricalEvidenceV1,
    pool_chain: &'a QualificationPoolChainEvidenceV1,
}

/// What one qualification run retains.
enum QualificationCaseEvidenceV1<'a> {
    MixedClass(&'a QualificationSettlementEvidenceV1),
    Rotation(QualificationRotationCaseEvidenceV1<'a>),
}

/// Attestation body a view's responder must have signed.
fn view_attestation_body(
    view: &PrivateSettlementAuditorCapsuleResponseV1,
    payload_digest: Hash,
) -> Result<PrivateSettlementAuditorViewAttestationBodyV1> {
    Ok(PrivateSettlementAuditorViewAttestationBodyV1 {
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        network_id: view.manifest.network_id,
        payload_digest,
        view_digest: view.view_digest()?,
        authority_digest: view.committee_authority.digest()?,
        lifecycle_code: view.lifecycle.attestation_code(),
        authoritative_height: view.authoritative_height,
        responder: view.responder_attestation.body.responder.clone(),
    })
}

/// Attestation body an acknowledgement's responder must have signed.
fn acknowledgement_attestation_body(
    acknowledgement: &PrivateSettlementAuditApprovalResponseV1,
    approval: &PrivateSettlementAuditApprovalV1,
    payload_digest: Hash,
) -> Result<PrivateSettlementAuditApprovalAcknowledgementAttestationBodyV1> {
    Ok(
        PrivateSettlementAuditApprovalAcknowledgementAttestationBodyV1 {
            version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
            network_id: approval.body.network_id,
            payload_digest,
            approval_digest: approval.digest()?,
            acknowledgement_digest: acknowledgement.acknowledgement_digest()?,
            authority_digest: acknowledgement.committee_authority.digest()?,
            lifecycle_code: acknowledgement.lifecycle.attestation_code(),
            authoritative_height: acknowledgement.authoritative_height,
            responder: acknowledgement.responder_attestation.body.responder.clone(),
        },
    )
}

/// Expected participant phase body for one leg.
fn phase_body(
    manifest: &AtomicPrivateSettlementV1,
    position: usize,
    authority: &PrivateSettlementCommitteeAuthorityV1,
    phase: PrivateSettlementPhaseV1,
    prepared_bundle_digest: Hash,
) -> Result<PrivateSettlementPhaseBodyV1> {
    let leg = manifest
        .legs
        .get(position)
        .ok_or_else(|| eyre!("phase leg {position} is outside the manifest"))?;
    Ok(PrivateSettlementPhaseBodyV1 {
        network_id: manifest.network_id,
        bundle_id: manifest.bundle_id,
        manifest_digest: manifest.manifest_digest()?,
        leg_ordinal: leg.ordinal,
        route: leg.route,
        delta_digest: leg.delta_digest,
        authority_digest: authority.digest()?,
        prepared_bundle_digest,
        phase,
        authority_context_height: manifest.authority_context_height,
        expiry_height: manifest.expiry_height,
    })
}

fn reserved_prepared_bundle_digest() -> Hash {
    Hash::prehashed([0; Hash::LENGTH])
}

/// The public view validator and the core attestation verifier on one view.
fn view_verifies(
    network_id: &NetworkId,
    payload_digest: Hash,
    view: &PrivateSettlementAuditorCapsuleResponseV1,
    authority: &PrivateSettlementCommitteeAuthorityV1,
) -> Result<()> {
    let request = CapsuleRequest {
        audit_policy: view.access_audit_policy.clone(),
    };
    validate_private_settlement_auditor_capsule_response_v1(
        network_id,
        payload_digest,
        &request,
        view,
    )
    .map_err(|error| eyre!("auditor view does not validate: {error:?}"))?;
    verify_private_settlement_auditor_view_attestation_v1(
        &view.responder_attestation,
        &view_attestation_body(view, payload_digest)?,
        authority,
    )
    .map_err(|error| eyre!("view attestation does not verify: {error:?}"))?;
    Ok(())
}

/// The approval against its policy, and the signature against its auditor's key.
fn approval_verifies(
    approval: &PrivateSettlementAuditApprovalV1,
    policy: &PrivateSettlementAuditPolicyV1,
    height: u64,
) -> Result<()> {
    approval
        .verify(policy, height)
        .map_err(|error| eyre!("auditor approval does not verify: {error:?}"))?;
    let auditor = policy
        .body
        .auditors
        .iter()
        .find(|auditor| auditor.auditor_id == approval.body.auditor_id)
        .ok_or_else(|| eyre!("approval names an auditor outside the policy"))?;
    approval
        .verify_signature(&auditor.signing_key)
        .map_err(|error| eyre!("auditor approval signature does not verify: {error:?}"))?;
    Ok(())
}

/// The public acknowledgement validator and the core attestation verifier.
fn acknowledgement_verifies(
    payload_digest: Hash,
    policy: &PrivateSettlementAuditPolicyV1,
    approval: &PrivateSettlementAuditApprovalV1,
    acknowledgement: &PrivateSettlementAuditApprovalResponseV1,
    authority: &PrivateSettlementCommitteeAuthorityV1,
) -> Result<()> {
    let request = ApprovalRequest {
        audit_policy: policy.clone(),
        approval: approval.clone(),
    };
    validate_private_settlement_audit_approval_response_v1(
        payload_digest,
        &request,
        acknowledgement,
    )
    .map_err(|error| eyre!("acknowledgement does not validate: {error:?}"))?;
    verify_private_settlement_audit_approval_acknowledgement_attestation_v1(
        &acknowledgement.responder_attestation,
        &acknowledgement_attestation_body(acknowledgement, approval, payload_digest)?,
        authority,
    )
    .map_err(|error| eyre!("acknowledgement attestation does not verify: {error:?}"))?;
    Ok(())
}

/// Run every per-leg verifier on the exact objects this leg will retain.
///
/// `approved` is the certificate inside the sidecar view the caller already passed to
/// `approve_private_settlement_leg_v1`, which verified its aggregate signature
/// (`iroha_core` `private_settlement/auditor.rs:608`); it must equal the retained one.
fn verify_leg_in_harness(
    manifest: &AtomicPrivateSettlementV1,
    position: usize,
    authority: &PrivateSettlementCommitteeAuthorityV1,
    approved: &PrivateSettlementSidecarAvailabilityV1,
    leg: &QualificationLegEvidenceV1,
) -> Result<QualificationLegChecksV1> {
    let committed = manifest
        .legs
        .get(position)
        .ok_or_else(|| eyre!("qualification leg {position} is outside the manifest"))?;
    ensure!(
        *approved == leg.availability && leg.view.availability == leg.availability,
        "the approve path verified a certificate other than the retained one"
    );
    ensure!(
        leg.view.committee_authority == *authority,
        "the view names a committee other than the retained roster"
    );
    ensure!(
        leg.view.audit_policy == leg.policy && leg.view.access_audit_policy == leg.policy,
        "the view's policy differs from the governed policy of the leg"
    );
    ensure!(
        canonical_len(&leg.view.audit_capsule) == Some(leg.capsule_norito_bytes),
        "the view's capsule length differs from the producer's measurement"
    );
    view_verifies(
        &manifest.network_id,
        committed.payload_digest,
        &leg.view,
        authority,
    )?;
    approval_verifies(
        &leg.approval,
        &leg.policy,
        leg.acknowledgement.authoritative_height,
    )?;
    acknowledgement_verifies(
        committed.payload_digest,
        &leg.policy,
        &leg.approval,
        &leg.acknowledgement,
        authority,
    )?;
    validate_private_settlement_authority_cryptography_v1(authority)
        .map_err(|error| eyre!("committee roster does not verify: {error:?}"))?;
    Ok(QualificationLegChecksV1::verified())
}

/// Rebuild the barrier from its retained parts; it must equal the retained barrier.
fn verify_prepare_barrier_in_harness(
    manifest: &AtomicPrivateSettlementV1,
    authorities: &[PrivateSettlementCommitteeAuthorityV1],
    barrier: &PrivateSettlementPrepareBarrierV1,
) -> Result<QualificationVerifierCheckV1> {
    ensure!(
        barrier.manifest == *manifest,
        "barrier binds another manifest"
    );
    let rebuilt = SdkClient::build_private_settlement_prepare_barrier_v1(
        manifest.clone(),
        authorities,
        barrier.deltas.clone(),
        barrier.prepare_certificates.clone(),
    )?;
    ensure!(
        rebuilt == *barrier,
        "rebuilt Prepare barrier differs from the retained one"
    );
    Ok(verifier_check(BARRIER_VERIFIED_BY))
}

/// The retained receipt must be the one the SDK authenticated against signed genesis.
fn verify_receipt_in_harness(
    verified: &VerifiedPrivateSettlementReceipt,
    receipt: &PrivateSettlementReceiptV1,
) -> Result<QualificationVerifierCheckV1> {
    ensure!(
        verified.receipt() == receipt,
        "retained receipt differs from the verified one"
    );
    Ok(verifier_check(RECEIPT_VERIFIED_BY))
}

/// Whether an endpoint's view was signed by the validator at that endpoint's roster position.
fn responder_is_endpoint(
    view: &PrivateSettlementAuditorCapsuleResponseV1,
    authority: &PrivateSettlementCommitteeAuthorityV1,
    endpoint: usize,
) -> bool {
    authority
        .validators
        .get(endpoint)
        .is_some_and(|validator| view.responder_attestation.body.responder == *validator)
}

/// The historical quorum view and every endpoint view under the current access policy,
/// verified as each settlement view is, with one refusal per endpoint beside each.
fn verify_historical_in_harness(
    first: &QualificationSettlementEvidenceV1,
    historical: &QualificationHistoricalEvidenceV1,
) -> Result<QualificationHistoricalChecksV1> {
    let position = usize::from(ROTATED_ORDINAL);
    let committed = first
        .manifest
        .legs
        .get(position)
        .ok_or_else(|| eyre!("the first settlement has no A1 leg"))?;
    let authority = first
        .authorities
        .get(position)
        .ok_or_else(|| eyre!("the first settlement has no A1 roster"))?;
    let endpoints = authority.validators.len();
    ensure!(
        historical.endpoint_views.len() == endpoints
            && historical.stale_refusals.len() == endpoints
            && endpoints == RecordKind::HISTORICAL_ENDPOINTS.len(),
        "the historical read does not pair one current read and one refusal per endpoint"
    );
    ensure!(
        historical.quorum_with_stale_policy_refused,
        "the quorum read under the stale policy was not refused"
    );
    for (endpoint, view) in std::iter::once(&historical.view)
        .chain(&historical.endpoint_views)
        .enumerate()
    {
        ensure!(
            view.committee_authority == *authority,
            "historical view {endpoint} names another committee"
        );
        view_verifies(
            &first.manifest.network_id,
            committed.payload_digest,
            view,
            authority,
        )?;
    }
    for (endpoint, view) in historical.endpoint_views.iter().enumerate() {
        ensure!(
            responder_is_endpoint(view, authority, endpoint),
            "endpoint {endpoint}'s view was signed by another validator"
        );
    }
    Ok(QualificationHistoricalChecksV1::verified())
}

// ---------------------------------------------------------------------------------------------
// Receipt writer
// ---------------------------------------------------------------------------------------------

/// Require an empty owner-only directory for a new receipt.
fn require_fresh_receipt_root(root: &Path) -> Result<()> {
    let metadata = fs::symlink_metadata(root)?;
    ensure!(
        metadata.file_type().is_dir() && metadata.permissions().mode() & 0o777 == 0o700,
        "qualification receipts require an owner-only regular directory"
    );
    ensure!(
        fs::read_dir(root)?.next().is_none(),
        "qualification receipt directory must start empty"
    );
    Ok(())
}

/// A fresh owner-only receipt directory at `root`, created if absent.
fn prepare_receipt_root(root: &Path) -> Result<()> {
    if fs::symlink_metadata(root).is_err() {
        fs::create_dir(root)?;
        fs::set_permissions(root, fs::Permissions::from_mode(0o700))?;
    }
    require_fresh_receipt_root(root)
}

/// The receipt directory named by `APS_QUALIFICATION_RECEIPT_DIR`, prepared before any peer
/// starts so that a bad directory fails the case early.
fn qualification_receipt_root() -> Result<PathBuf> {
    let root = PathBuf::from(
        std::env::var(RECEIPT_DIR_ENV).wrap_err("missing APS_QUALIFICATION_RECEIPT_DIR")?,
    );
    prepare_receipt_root(&root)?;
    Ok(root)
}

/// Identity of `test_binary` at `commit` on `network` launched in `launch`, for the receipt.
fn identity_of(
    function: &str,
    commit: String,
    test_binary: &Path,
    validator_binary_sha256: String,
    network: QualificationNetworkV1,
    launch: QualificationLaunchV1,
) -> Result<QualificationIdentityV1> {
    ensure!(is_commit_hex(&commit), "malformed qualification commit");
    ensure!(
        is_sha256_hex(&validator_binary_sha256),
        "malformed validator executable digest"
    );
    ensure!(
        network_record_recomputes(&network),
        "network record does not recompute from its genesis block hash"
    );
    Ok(QualificationIdentityV1 {
        test: qualification_test_name(function),
        commit,
        test_binary_sha256: sha256_regular_file(test_binary)?,
        validator_binary_sha256,
        network,
        launch,
    })
}

/// Identity of this test executable at the wrapper-supplied commit on `network`.
fn qualification_identity(
    function: &str,
    validator_binary_sha256: String,
    network: QualificationNetworkV1,
    launch: QualificationLaunchV1,
) -> Result<QualificationIdentityV1> {
    let commit = std::env::var(COMMIT_ENV).wrap_err("missing APS_QUALIFICATION_COMMIT")?;
    identity_of(
        function,
        commit,
        &std::env::current_exe()?,
        validator_binary_sha256,
        network,
        launch,
    )
}

/// The launch directories in canonical form. Refuses unless `network_dir` is a network
/// directory the harness created directly under its effective base: `network_tmp_dir` when
/// set, otherwise `tmpdir` (`iroha_test_network`'s `generate_and_keep_temp_dir`).
fn launch_record(
    tmpdir: &Path,
    network_tmp_dir: Option<&Path>,
    network_dir: &Path,
) -> Result<QualificationLaunchV1> {
    let canonical = |path: &Path| -> Result<String> {
        fs::canonicalize(path)
            .wrap_err_with(|| format!("canonicalize launch path {}", path.display()))?
            .into_os_string()
            .into_string()
            .map_err(|_| eyre!("launch path is not UTF-8"))
    };
    let launch = QualificationLaunchV1 {
        tmpdir: canonical(tmpdir)?,
        network_tmp_dir: network_tmp_dir.map(canonical).transpose()?,
        network_dir: canonical(network_dir)?,
    };
    let base = launch.network_tmp_dir.as_deref().unwrap_or(&launch.tmpdir);
    ensure!(
        is_network_dir_under(base, &launch.network_dir),
        "network directory {} is not a {NETWORK_DIR_PREFIX}* directory directly under its base {base}",
        launch.network_dir
    );
    Ok(launch)
}

/// Where this process's TMPDIR, `TEST_NETWORK_TMP_DIR` and the live network's directory are.
fn observed_launch(network: &Network) -> Result<QualificationLaunchV1> {
    let network_tmp_dir = std::env::var_os(NETWORK_TMP_DIR_ENV).map(PathBuf::from);
    launch_record(
        &std::env::temp_dir(),
        network_tmp_dir.as_deref(),
        network.env_dir(),
    )
}

/// The live network's chain id, signed genesis block hash and network identifier.
fn qualification_network(network: &Network) -> Result<QualificationNetworkV1> {
    network_record(
        network.chain_id().to_string(),
        Hash::from(network.genesis().0.hash()),
        network.network_id(),
    )
}

/// Digest of the one validator executable every live peer runs.
fn validator_binary_sha256(network: &Network, runtime: &tokio::runtime::Runtime) -> Result<String> {
    let mut digests = BTreeSet::new();
    for peer in network.all_peers() {
        let pid = runtime
            .block_on(peer.process_id())
            .ok_or_else(|| eyre!("qualification peer has no PID"))?;
        digests.insert(sha256_regular_file(&executable_for_pid(pid)?)?);
    }
    ensure!(
        digests.len() == 1,
        "qualification peers run {} different executables",
        digests.len()
    );
    digests
        .pop_first()
        .ok_or_else(|| eyre!("qualification network has no peers"))
}

fn write_record<T: norito::NoritoSerialize>(
    root: &Path,
    place: RecordPlace,
    kind: RecordKind,
    value: &T,
) -> Result<QualificationRecordRefV1> {
    let bytes = norito::encode_canonical(value)?;
    let written = write_smoke_evidence_bytes(
        root,
        &place.file_name(kind),
        &bytes,
        RECORD_EXTENSION,
        kind.byte_limit(),
    )?;
    Ok(QualificationRecordRefV1 {
        file: written.name,
        sha256: written.sha256,
        bytes: written.bytes,
    })
}

/// Record references keyed by kind name.
#[derive(Default)]
struct RecordRefs(BTreeMap<String, QualificationRecordRefV1>);

impl RecordRefs {
    fn put<T: norito::NoritoSerialize>(
        &mut self,
        root: &Path,
        place: RecordPlace,
        kind: RecordKind,
        value: &T,
    ) -> Result<QualificationRecordRefV1> {
        let reference = write_record(root, place, kind, value)?;
        self.0.insert(kind.name().to_owned(), reference.clone());
        Ok(reference)
    }
}

fn write_leg_records(
    root: &Path,
    settlement: u8,
    position: usize,
    authority: &PrivateSettlementCommitteeAuthorityV1,
    leg: &QualificationLegEvidenceV1,
    checks: &QualificationLegChecksV1,
) -> Result<QualificationLegIndexV1> {
    let ordinal = u8::try_from(position)?;
    let place = RecordPlace::Leg(settlement, ordinal);
    let mut records = RecordRefs::default();
    records.put(root, place, RecordKind::Availability, &leg.availability)?;
    records.put(root, place, RecordKind::AuditorView, &leg.view)?;
    records.put(root, place, RecordKind::Approval, &leg.approval)?;
    records.put(
        root,
        place,
        RecordKind::Acknowledgement,
        &leg.acknowledgement,
    )?;
    Ok(QualificationLegIndexV1 {
        ordinal,
        class: class_name(leg.policy.body.capsule_padding).to_owned(),
        audit_policy_digest: hash_hex(&leg.policy.policy_digest),
        audit_policy_revision: leg.policy.body.revision,
        authority_digest: hash_hex(&authority.digest()?),
        availability_certificate_digest: hash_hex(&leg.availability.digest()?),
        view_digest: hash_hex(&leg.view.view_digest()?),
        approval_digest: hash_hex(&leg.approval.digest()?),
        acknowledgement_digest: hash_hex(&leg.acknowledgement.acknowledgement_digest()?),
        capsule_norito_bytes: leg.capsule_norito_bytes,
        proof_bytes: leg.proof_bytes,
        original_sidecar_digest: hash_hex(&leg.original_sidecar_digest),
        original_capsule_digest: hash_hex(&leg.original_capsule_digest),
        records: records.0,
        in_harness_checks: checks.clone(),
    })
}

fn write_settlement_records(
    root: &Path,
    index: u8,
    settlement: &QualificationSettlementEvidenceV1,
) -> Result<QualificationSettlementIndexV1> {
    ensure!(
        settlement.legs.len() == LEG_COUNT
            && settlement.leg_checks.len() == LEG_COUNT
            && settlement.authorities.len() == LEG_COUNT,
        "a qualification settlement retains exactly one record set per leg"
    );
    let place = RecordPlace::Settlement(index);
    let mut records = RecordRefs::default();
    records.put(root, place, RecordKind::Manifest, &settlement.manifest)?;
    records.put(
        root,
        place,
        RecordKind::Authorities,
        &settlement.authorities,
    )?;
    records.put(root, place, RecordKind::PrepareBarrier, &settlement.barrier)?;
    records.put(root, place, RecordKind::Receipt, &settlement.receipt)?;
    let legs = settlement
        .legs
        .iter()
        .zip(&settlement.leg_checks)
        .zip(&settlement.authorities)
        .enumerate()
        .map(|(position, ((leg, checks), authority))| {
            write_leg_records(root, index, position, authority, leg, checks)
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(QualificationSettlementIndexV1 {
        index,
        network_id: network_hex(&settlement.manifest.network_id),
        bundle_id: hash_hex(&settlement.manifest.bundle_id),
        manifest_digest: hash_hex(&settlement.manifest.manifest_digest()?),
        authority_context_height: settlement.manifest.authority_context_height,
        expiry_height: settlement.manifest.expiry_height,
        prepared_bundle_digest: hash_hex(&settlement.barrier.prepared_bundle_digest),
        finalized_height: settlement.receipt.finalized_height,
        receipt_digest: hash_hex(&receipt_digest(&settlement.receipt)?),
        records: records.0,
        in_harness_checks: settlement.checks.clone(),
        legs,
    })
}

fn rotation_index(
    rotation: &QualificationRotationCaseEvidenceV1<'_>,
) -> Result<QualificationRotationIndexV1> {
    let position = usize::from(ROTATED_ORDINAL);
    let original = &rotation
        .first
        .legs
        .get(position)
        .ok_or_else(|| eyre!("the first settlement has no A1 leg"))?
        .policy;
    let rotated = &rotation
        .second
        .legs
        .get(position)
        .ok_or_else(|| eyre!("the second settlement has no A1 leg"))?
        .policy;
    Ok(QualificationRotationIndexV1 {
        ordinal: ROTATED_ORDINAL,
        pool_id: pool_hex(rotation.pool_chain.activation.pool_id),
        original_class: class_name(original.body.capsule_padding).to_owned(),
        rotated_class: class_name(rotated.body.capsule_padding).to_owned(),
        original_policy_digest: hash_hex(&original.policy_digest),
        rotated_policy_digest: hash_hex(&rotated.policy_digest),
        attempts: rotation.attempts.to_vec(),
        failed_attempt_cause: ROTATION_FAILED_ATTEMPT_CAUSE.to_owned(),
    })
}

fn write_historical_records(
    root: &Path,
    rotation: &QualificationRotationCaseEvidenceV1<'_>,
) -> Result<QualificationHistoricalReadIndexV1> {
    let historical = rotation.historical;
    let checks = verify_historical_in_harness(rotation.first, historical)?;
    let place = RecordPlace::Leg(0, ROTATED_ORDINAL);
    let mut records = RecordRefs::default();
    records.put(root, place, RecordKind::HistoricalView, &historical.view)?;
    let mut access_with_current_policy = Vec::with_capacity(historical.endpoint_views.len());
    for ((endpoint, view), kind) in historical
        .endpoint_views
        .iter()
        .enumerate()
        .zip(RecordKind::HISTORICAL_ENDPOINTS)
    {
        records.put(root, place, kind, view)?;
        access_with_current_policy.push(QualificationEndpointViewV1 {
            endpoint: u8::try_from(endpoint)?,
            view_digest: hash_hex(&view.view_digest()?),
        });
    }
    let view = &historical.view;
    Ok(QualificationHistoricalReadIndexV1 {
        settlement: 0,
        ordinal: ROTATED_ORDINAL,
        historical_policy_digest: hash_hex(&view.audit_policy.policy_digest),
        access_policy_digest: hash_hex(&view.access_audit_policy.policy_digest),
        access_with_current_policy,
        access_with_stale_policy: historical.stale_refusals.clone(),
        quorum_with_stale_policy_refused: historical.quorum_with_stale_policy_refused,
        access_credential: QualificationAccessCredentialV1 {
            policy_digest: hash_hex(&view.access_audit_policy.policy_digest),
            auditor_signing_public_key: historical.access_signing_key.to_string(),
        },
        decryption_key: QualificationDecryptionKeyV1 {
            policy_digest: hash_hex(&view.audit_policy.policy_digest),
            key_epoch: view.audit_policy.body.key_epoch,
            capsule_opened: historical.capsule_opened,
            current_revision_decryption_refused: historical.current_revision_decryption_refused,
        },
        quorum_view_digest: hash_hex(&view.view_digest()?),
        records: records.0,
        in_harness_checks: checks,
    })
}

/// A1's spend in one settlement's receipt.
fn pool_spend(
    index: u8,
    manifest: &AtomicPrivateSettlementV1,
    receipt: &PrivateSettlementReceiptV1,
    sizes: (u64, u64),
) -> Result<QualificationPoolSpendV1> {
    let delta = &receipt
        .legs
        .get(usize::from(ROTATED_ORDINAL))
        .ok_or_else(|| eyre!("receipt {index} has no A1 leg"))?
        .delta;
    Ok(QualificationPoolSpendV1 {
        settlement: index,
        ordinal: ROTATED_ORDINAL,
        bundle_id: hash_hex(&manifest.bundle_id),
        receipt_digest: hash_hex(&receipt_digest(receipt)?),
        anchor_epoch: delta.anchor_epoch,
        anchor_root: root_hex(delta.anchor_root),
        tree_size_before: sizes.0,
        tree_size_after: sizes.1,
    })
}

/// The one A1 pool row of a cut frame.
fn cut_pool(contexts: &PrivateSettlementContextsProofV1) -> Result<&PrivateSettlementPoolStateV1> {
    match contexts.contexts.as_slice() {
        [context] => Ok(&context.pool.pool),
        _ => Err(eyre!("an A1 cut must select exactly one pool")),
    }
}

/// Whether A1's nullifiers in `second` are fresh against `first`, and whether every one-time
/// recipient identifier across both receipts is distinct.
fn chain_freshness(
    first: &PrivateSettlementReceiptV1,
    second: &PrivateSettlementReceiptV1,
) -> (bool, bool) {
    let position = usize::from(ROTATED_ORDINAL);
    let spent = first
        .legs
        .get(position)
        .map(|leg| {
            leg.delta
                .nullifiers
                .iter()
                .copied()
                .collect::<BTreeSet<_>>()
        })
        .unwrap_or_default();
    let fresh_nullifiers = second.legs.get(position).is_some_and(|leg| {
        !leg.delta.nullifiers.is_empty()
            && leg
                .delta
                .nullifiers
                .iter()
                .all(|nullifier| !spent.contains(nullifier))
    });
    let mut recipients = BTreeSet::new();
    let unique = [first, second].into_iter().all(|receipt| {
        receipt.legs.iter().all(|leg| {
            leg.delta
                .encrypted_outputs
                .iter()
                .all(|output| recipients.insert(output.recipient))
        })
    });
    (fresh_nullifiers, unique)
}

fn write_pool_chain_records(
    root: &Path,
    rotation: &QualificationRotationCaseEvidenceV1<'_>,
) -> Result<QualificationPoolChainIndexV1> {
    let chain = rotation.pool_chain;
    let activation = &chain.activation;
    let mut records = RecordRefs::default();
    records.put(
        root,
        RecordPlace::Pool,
        RecordKind::PoolActivation,
        activation,
    )?;
    let mut cuts = Vec::with_capacity(CUT_POINTS.len());
    for ((point, kind), cut) in CUT_POINTS
        .into_iter()
        .zip(RecordKind::CONTEXTS)
        .zip(&chain.cuts)
    {
        let reference = records.put(root, RecordPlace::Pool, kind, &cut.contexts)?;
        cuts.push(QualificationCutV1 {
            point: point.to_owned(),
            height: cut.height,
            bytes: reference.bytes,
            sha256: reference.sha256,
            cut_verification: QualificationCutVerificationV1 {
                function: CUT_VERIFIED_BY.to_owned(),
                height: cut.height,
                block_hash: hash_hex(&cut.block_hash),
            },
        });
    }
    let origin = cut_pool(&chain.cuts[0].contexts)?;
    let rotated = cut_pool(&chain.cuts[1].contexts)?;
    let final_row = cut_pool(&chain.cuts[3].contexts)?;
    let (fresh_nullifiers, one_time_recipient_identifiers) =
        chain_freshness(&rotation.first.receipt, &rotation.second.receipt);
    Ok(QualificationPoolChainIndexV1 {
        route: route_hex(&activation.route)?,
        pool_id: pool_hex(activation.pool_id),
        origin_commitments: activation
            .initial_commitments
            .iter()
            .copied()
            .map(commitment_hex)
            .collect(),
        origin_root: root_hex(origin.root),
        spends: vec![
            pool_spend(
                0,
                &rotation.first.manifest,
                &rotation.first.receipt,
                (POOL_CHAIN_SIZES[0], POOL_CHAIN_SIZES[1]),
            )?,
            pool_spend(
                1,
                &rotation.second.manifest,
                &rotation.second.receipt,
                (POOL_CHAIN_SIZES[1], POOL_CHAIN_SIZES[2]),
            )?,
        ],
        head_after_rotation: QualificationPoolHeadV1 {
            epoch: rotated.epoch,
            root: root_hex(rotated.root),
            tree_size: rotated.tree_size,
            restricted_pool_policy_digest: hash_hex(&rotated.restricted_pool_policy_digest),
        },
        committed_frontier_after: QualificationFrontierV1 {
            epoch: final_row.epoch,
            root: root_hex(final_row.root),
            tree_size: final_row.tree_size,
        },
        second_input: QualificationSecondInputV1 {
            note: SECOND_INPUT_NOTE.to_owned(),
            leaf_position: chain.second_input_leaf_position,
            witness_source: SECOND_INPUT_WITNESS_SOURCE.to_owned(),
            path_root_equals_current_root: chain.path_root_equals_current_root,
        },
        fresh_nullifiers,
        one_time_recipient_identifiers,
        cuts,
        records: records.0,
    })
}

/// Write every record and the index, then check them as the offline checker will.
///
/// Returns the SHA-256 of `receipt.json`. Run identity is the wrapper's to establish, so the
/// self-check covers every stage after it.
fn write_qualification_receipt(
    root: &Path,
    identity: &QualificationIdentityV1,
    case: &QualificationCaseEvidenceV1<'_>,
) -> Result<String> {
    require_fresh_receipt_root(root)?;
    let (case_name, settlements, rotation, historical_read, pool_chain) = match case {
        QualificationCaseEvidenceV1::MixedClass(settlement) => (
            CASE_MIXED_CLASS,
            vec![write_settlement_records(root, 0, settlement)?],
            None,
            None,
            None,
        ),
        QualificationCaseEvidenceV1::Rotation(rotation) => (
            CASE_ROTATION,
            vec![
                write_settlement_records(root, 0, rotation.first)?,
                write_settlement_records(root, 1, rotation.second)?,
            ],
            Some(rotation_index(rotation)?),
            Some(write_historical_records(root, rotation)?),
            Some(write_pool_chain_records(root, rotation)?),
        ),
    };
    let receipt = QualificationReceiptV1 {
        version: RECEIPT_VERSION,
        test: identity.test.clone(),
        case: case_name.to_owned(),
        commit: identity.commit.clone(),
        test_binary_sha256: identity.test_binary_sha256.clone(),
        validator_binary_sha256: identity.validator_binary_sha256.clone(),
        network: identity.network.clone(),
        launch: identity.launch.clone(),
        settlements,
        rotation,
        historical_read,
        pool_chain,
    };
    let written = write_smoke_evidence(root, RECEIPT_FILE, &receipt)?;
    let outcome = check_qualification_receipt(root, None);
    ensure!(
        outcome.passed(),
        "qualification receipt failed its own record checks: {}",
        describe_failures(&outcome.failures)
    );
    ensure!(
        outcome.receipt_sha256.as_deref() == Some(written.sha256.as_str()),
        "qualification receipt changed after it was written"
    );
    Ok(written.sha256)
}

/// The one success line a real-process case prints.
#[derive(norito::JsonSerialize)]
struct ReceiptLineV1 {
    receipt_sha256: String,
}

fn receipt_line(receipt_sha256: &str) -> Result<String> {
    let json = canonical_harness_json_bytes(&ReceiptLineV1 {
        receipt_sha256: receipt_sha256.to_owned(),
    })?;
    Ok(format!(
        "APS_QUALIFICATION_RECEIPT_V1 {}",
        String::from_utf8(json)?
    ))
}

// ---------------------------------------------------------------------------------------------
// Offline checker
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum CheckCode {
    RunIdentity,
    MissingRecord,
    FileDigest,
    Decode,
    Coverage,
    Recompute,
    LegBinding,
    RevisionBinding,
    PoolChain,
    Reverify,
}

impl CheckCode {
    const fn as_str(self) -> &'static str {
        match self {
            Self::RunIdentity => "run_identity",
            Self::MissingRecord => "missing_record",
            Self::FileDigest => "file_digest",
            Self::Decode => "decode",
            Self::Coverage => "coverage",
            Self::Recompute => "recompute",
            Self::LegBinding => "leg_binding",
            Self::RevisionBinding => "revision_binding",
            Self::PoolChain => "pool_chain",
            Self::Reverify => "reverify",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CheckFailure {
    code: CheckCode,
    settlement: Option<u8>,
    ordinal: Option<u8>,
    detail: String,
}

/// Result of one checker run. Stages run in order; the first stage with a failure ends the run,
/// so every failure carries that stage's code.
#[derive(Debug, Default)]
struct CheckOutcome {
    receipt_sha256: Option<String>,
    failures: Vec<CheckFailure>,
}

impl CheckOutcome {
    fn fail(
        &mut self,
        code: CheckCode,
        settlement: Option<u8>,
        ordinal: Option<u8>,
        detail: impl Into<String>,
    ) {
        if self.failures.len() < MAX_FAILURES {
            self.failures.push(CheckFailure {
                code,
                settlement,
                ordinal,
                detail: detail.into(),
            });
        }
    }

    fn passed(&self) -> bool {
        self.failures.is_empty()
    }

    /// The one stage code every failure carries, if the run failed.
    fn stage(&self) -> Option<CheckCode> {
        let first = self.failures.first()?.code;
        self.failures
            .iter()
            .all(|failure| failure.code == first)
            .then_some(first)
    }
}

/// Failures of one stage at one settlement and leg.
struct Scope<'o> {
    outcome: &'o mut CheckOutcome,
    code: CheckCode,
    settlement: Option<u8>,
    ordinal: Option<u8>,
}

impl Scope<'_> {
    fn new(outcome: &mut CheckOutcome, code: CheckCode) -> Scope<'_> {
        Scope {
            outcome,
            code,
            settlement: None,
            ordinal: None,
        }
    }

    fn require(&mut self, condition: bool, detail: &str) {
        if !condition {
            self.outcome
                .fail(self.code, self.settlement, self.ordinal, detail);
        }
    }
}

fn describe_failures(failures: &[CheckFailure]) -> String {
    failures
        .iter()
        .take(8)
        .map(|failure| {
            format!(
                "{} s={:?} l={:?}: {}",
                failure.code.as_str(),
                failure.settlement,
                failure.ordinal,
                failure.detail
            )
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// Read a bounded regular file (not a link).
fn read_bounded_regular_file(path: &Path, limit: usize) -> Result<Vec<u8>> {
    let metadata = fs::symlink_metadata(path)?;
    ensure!(metadata.file_type().is_file(), "not a regular file");
    ensure!(
        usize::try_from(metadata.len()).is_ok_and(|len| len <= limit),
        "file exceeds its byte bound"
    );
    let mut bytes = Vec::new();
    File::open(path)?
        .take(u64::try_from(limit)?.saturating_add(1))
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= limit, "file grew past its byte bound");
    Ok(bytes)
}

/// Read a bounded owner-only regular file.
fn read_owner_only_file(path: &Path, limit: usize) -> Result<Vec<u8>> {
    let metadata = fs::symlink_metadata(path)?;
    ensure!(
        metadata.file_type().is_file() && metadata.permissions().mode() & 0o777 == 0o600,
        "not an owner-only regular file"
    );
    read_bounded_regular_file(path, limit)
}

/// One record reference with its place in the index.
struct IndexedRef<'a> {
    place: RecordPlace,
    kind: &'a str,
    reference: &'a QualificationRecordRefV1,
}

fn index_references(index: &QualificationReceiptV1) -> Vec<IndexedRef<'_>> {
    let mut places = Vec::new();
    for settlement in &index.settlements {
        places.push((
            RecordPlace::Settlement(settlement.index),
            &settlement.records,
        ));
        for leg in &settlement.legs {
            places.push((
                RecordPlace::Leg(settlement.index, leg.ordinal),
                &leg.records,
            ));
        }
    }
    if let Some(historical) = &index.historical_read {
        places.push((
            RecordPlace::Leg(historical.settlement, historical.ordinal),
            &historical.records,
        ));
    }
    if let Some(chain) = &index.pool_chain {
        places.push((RecordPlace::Pool, &chain.records));
    }
    places
        .into_iter()
        .flat_map(|(place, records)| {
            records.iter().map(move |(kind, reference)| IndexedRef {
                place,
                kind,
                reference,
            })
        })
        .collect()
}

/// Stage 1: the wrapper's record of the run equals the receipt and its actual digest.
fn check_run_identity(
    outcome: &mut CheckOutcome,
    index: &QualificationReceiptV1,
    receipt_sha256: &str,
    run_record: &Path,
) {
    let run = match read_bounded_regular_file(run_record, MAX_INDEX_BYTES).and_then(|bytes| {
        norito::json::from_slice::<QualificationRunRecordV1>(&bytes)
            .wrap_err("decode qualification run record")
    }) {
        Ok(run) => run,
        Err(error) => {
            outcome.fail(
                CheckCode::RunIdentity,
                None,
                None,
                format!("run record is unreadable: {error:#}"),
            );
            return;
        }
    };
    let mut scope = Scope::new(outcome, CheckCode::RunIdentity);
    scope.require(run.version == RUN_RECORD_VERSION, "run record version");
    scope.require(run.test == index.test, "run record names another test");
    scope.require(
        run.commit == index.commit && is_commit_hex(&index.commit),
        "run record names another commit",
    );
    scope.require(run.tree_clean, "run was not built from a clean tree");
    // The governed launch: the TMPDIR the wrapper bound is the one the case saw, nothing moved
    // the network directories off it, and the harness created this run's network there.
    scope.require(
        run.tmpdir == index.launch.tmpdir,
        "run record names another TMPDIR than the case observed",
    );
    scope.require(
        index.launch.network_tmp_dir.is_none(),
        "TEST_NETWORK_TMP_DIR was set for the run",
    );
    scope.require(
        is_network_dir_under(&index.launch.tmpdir, &index.launch.network_dir),
        "the network directory is not an irohad_test_network_* directory directly under TMPDIR",
    );
    scope.require(
        is_sha256_hex(&index.test_binary_sha256)
            && run.test_binary_sha256_before == index.test_binary_sha256
            && run.test_binary_sha256_after == index.test_binary_sha256,
        "test executable digest differs from the run record",
    );
    scope.require(
        is_sha256_hex(&index.validator_binary_sha256)
            && run.validator_binary_sha256_before == index.validator_binary_sha256
            && run.validator_binary_sha256_after == index.validator_binary_sha256,
        "validator executable digest differs from the run record",
    );
    scope.require(
        run.command.iter().any(|argument| argument == "--exact")
            && run.command.iter().any(|argument| argument == "--ignored")
            && run.command.contains(&index.test),
        "run command did not select exactly this ignored test",
    );
    scope.require(
        is_utc_stamp(&run.started_utc) && is_utc_stamp(&run.ended_utc),
        "run start or end time is malformed",
    );
    scope.require(run.exit_code == 0, "run did not exit 0");
    scope.require(
        matches!(run.libtest_results.as_slice(), [line] if line.starts_with("test result: ok. 1 passed;")),
        "run did not report exactly one passed libtest result",
    );
    scope.require(
        run.receipt_sha256 == receipt_sha256,
        "run record names another receipt",
    );
}

type LoadedRecords = BTreeMap<String, Record>;

/// Stage 2: every referenced file exists, has its listed digest and decodes as its type.
fn load_records(
    outcome: &mut CheckOutcome,
    root: &Path,
    index: &QualificationReceiptV1,
) -> Option<LoadedRecords> {
    let references = index_references(index);
    let mut raw = BTreeMap::new();
    for entry in &references {
        let (settlement, ordinal) = (entry.place.settlement(), entry.place.ordinal());
        let Some(kind) = RecordKind::from_name(entry.kind) else {
            outcome.fail(
                CheckCode::MissingRecord,
                settlement,
                ordinal,
                format!("unknown record kind {}", entry.kind),
            );
            continue;
        };
        if entry.place.file_name(kind) != entry.reference.file {
            outcome.fail(
                CheckCode::MissingRecord,
                settlement,
                ordinal,
                format!("{} names a non-canonical file", entry.kind),
            );
            continue;
        }
        match read_owner_only_file(&root.join(&entry.reference.file), kind.byte_limit()) {
            Ok(bytes) => {
                raw.insert(entry.reference.file.clone(), (kind, bytes));
            }
            Err(error) => outcome.fail(
                CheckCode::MissingRecord,
                settlement,
                ordinal,
                format!("{}: {error:#}", entry.reference.file),
            ),
        }
    }
    if !outcome.passed() {
        return None;
    }
    for entry in &references {
        let (_, bytes) = &raw[&entry.reference.file];
        if sha256_hex(bytes) != entry.reference.sha256
            || u64::try_from(bytes.len()).ok() != Some(entry.reference.bytes)
        {
            outcome.fail(
                CheckCode::FileDigest,
                entry.place.settlement(),
                entry.place.ordinal(),
                format!(
                    "{} differs from its listed digest or length",
                    entry.reference.file
                ),
            );
        }
    }
    if !outcome.passed() {
        return None;
    }
    let mut records = BTreeMap::new();
    for (file, (kind, bytes)) in &raw {
        match decode_record(*kind, bytes) {
            Ok(record) => {
                records.insert(file.clone(), record);
            }
            Err(error) => outcome.fail(CheckCode::Decode, None, None, format!("{file}: {error:#}")),
        }
    }
    outcome.passed().then_some(records)
}

/// One settlement's decoded records.
struct DecodedSettlement<'a> {
    index: &'a QualificationSettlementIndexV1,
    manifest: &'a AtomicPrivateSettlementV1,
    authorities: &'a [PrivateSettlementCommitteeAuthorityV1],
    barrier: &'a PrivateSettlementPrepareBarrierV1,
    receipt: &'a PrivateSettlementReceiptV1,
    legs: Vec<DecodedLeg<'a>>,
}

/// One leg's decoded records.
struct DecodedLeg<'a> {
    index: &'a QualificationLegIndexV1,
    availability: &'a PrivateSettlementSidecarAvailabilityV1,
    view: &'a PrivateSettlementAuditorCapsuleResponseV1,
    approval: &'a PrivateSettlementAuditApprovalV1,
    acknowledgement: &'a PrivateSettlementAuditApprovalResponseV1,
}

/// The decoded historical read.
struct DecodedHistorical<'a> {
    index: &'a QualificationHistoricalReadIndexV1,
    /// The quorum read.
    view: &'a PrivateSettlementAuditorCapsuleResponseV1,
    /// One read per endpoint, in roster order.
    endpoint_views: Vec<&'a PrivateSettlementAuditorCapsuleResponseV1>,
}

/// A1's decoded activation and cut frames.
struct DecodedPool<'a> {
    index: &'a QualificationPoolChainIndexV1,
    activation: &'a ActivatePrivateSettlementPoolV1,
    /// In `CUT_POINTS` order.
    cuts: Vec<&'a PrivateSettlementContextsProofV1>,
}

/// Every decoded record, by its place in the index.
struct DecodedReceipt<'a> {
    settlements: Vec<DecodedSettlement<'a>>,
    historical: Option<DecodedHistorical<'a>>,
    pool: Option<DecodedPool<'a>>,
}

fn record_for<'r>(
    records: &'r LoadedRecords,
    references: &BTreeMap<String, QualificationRecordRefV1>,
    kind: RecordKind,
) -> Option<&'r Record> {
    references
        .get(kind.name())
        .and_then(|reference| records.get(&reference.file))
}

fn has_exact_kinds(
    references: &BTreeMap<String, QualificationRecordRefV1>,
    kinds: &[RecordKind],
) -> bool {
    references.len() == kinds.len()
        && kinds
            .iter()
            .all(|kind| references.contains_key(kind.name()))
}

fn decode_leg<'a>(
    records: &'a LoadedRecords,
    leg: &'a QualificationLegIndexV1,
) -> Option<DecodedLeg<'a>> {
    let Record::Availability(availability) =
        record_for(records, &leg.records, RecordKind::Availability)?
    else {
        return None;
    };
    let Record::View(view) = record_for(records, &leg.records, RecordKind::AuditorView)? else {
        return None;
    };
    let Record::Approval(approval) = record_for(records, &leg.records, RecordKind::Approval)?
    else {
        return None;
    };
    let Record::Acknowledgement(acknowledgement) =
        record_for(records, &leg.records, RecordKind::Acknowledgement)?
    else {
        return None;
    };
    Some(DecodedLeg {
        index: leg,
        availability,
        view,
        approval,
        acknowledgement,
    })
}

fn decode_settlement<'a>(
    records: &'a LoadedRecords,
    settlement: &'a QualificationSettlementIndexV1,
) -> Option<DecodedSettlement<'a>> {
    let Record::Manifest(manifest) =
        record_for(records, &settlement.records, RecordKind::Manifest)?
    else {
        return None;
    };
    let Record::Authorities(authorities) =
        record_for(records, &settlement.records, RecordKind::Authorities)?
    else {
        return None;
    };
    let Record::PrepareBarrier(barrier) =
        record_for(records, &settlement.records, RecordKind::PrepareBarrier)?
    else {
        return None;
    };
    let Record::Receipt(receipt) = record_for(records, &settlement.records, RecordKind::Receipt)?
    else {
        return None;
    };
    let legs = settlement
        .legs
        .iter()
        .map(|leg| decode_leg(records, leg))
        .collect::<Option<Vec<_>>>()?;
    Some(DecodedSettlement {
        index: settlement,
        manifest,
        authorities,
        barrier,
        receipt,
        legs,
    })
}

fn decode_pool<'a>(
    records: &'a LoadedRecords,
    chain: &'a QualificationPoolChainIndexV1,
) -> Option<DecodedPool<'a>> {
    let Record::Activation(activation) =
        record_for(records, &chain.records, RecordKind::PoolActivation)?
    else {
        return None;
    };
    let cuts = RecordKind::CONTEXTS
        .into_iter()
        .map(|kind| match record_for(records, &chain.records, kind)? {
            Record::Contexts(contexts) => Some(&**contexts),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()?;
    Some(DecodedPool {
        index: chain,
        activation,
        cuts,
    })
}

/// Stage 3 on the index: the case's shape, each ordinal exactly once, every record and check
/// present, and no unreferenced file.
#[allow(clippy::too_many_lines)]
fn check_index_coverage(outcome: &mut CheckOutcome, root: &Path, index: &QualificationReceiptV1) {
    let code = CheckCode::Coverage;
    let rotation_parts = [
        index.rotation.is_some(),
        index.historical_read.is_some(),
        index.pool_chain.is_some(),
    ];
    let expected_settlements = match index.case.as_str() {
        CASE_MIXED_CLASS => {
            if rotation_parts.iter().any(|present| *present) {
                outcome.fail(
                    code,
                    None,
                    None,
                    "mixed-class receipt carries rotation parts",
                );
            }
            1
        }
        CASE_ROTATION => {
            if !rotation_parts.iter().all(|present| *present) {
                outcome.fail(code, None, None, "rotation receipt lacks a rotation part");
            }
            2
        }
        _ => {
            outcome.fail(code, None, None, "unknown qualification case");
            return;
        }
    };
    if index.version != RECEIPT_VERSION {
        outcome.fail(code, None, None, "unknown receipt version");
    }
    if index.settlements.len() != expected_settlements {
        outcome.fail(code, None, None, "wrong number of settlements for the case");
    }
    for (position, settlement) in index.settlements.iter().enumerate() {
        let s = Some(settlement.index);
        if usize::from(settlement.index) != position {
            outcome.fail(code, s, None, "settlement index out of order");
        }
        if !has_exact_kinds(&settlement.records, &RecordKind::SETTLEMENT) {
            outcome.fail(
                code,
                s,
                None,
                "settlement records are not exactly the four kinds",
            );
        }
        if settlement.in_harness_checks != QualificationSettlementChecksV1::verified() {
            outcome.fail(code, s, None, "settlement in-harness checks are incomplete");
        }
        let ordinals = settlement
            .legs
            .iter()
            .map(|leg| usize::from(leg.ordinal))
            .collect::<Vec<_>>();
        if ordinals != (0..LEG_COUNT).collect::<Vec<_>>() {
            outcome.fail(
                code,
                s,
                None,
                "legs are not ordinals 0, 1 and 2 exactly once",
            );
        }
        for leg in &settlement.legs {
            let o = Some(leg.ordinal);
            if !has_exact_kinds(&leg.records, &RecordKind::LEG) {
                outcome.fail(code, s, o, "leg records are not exactly the four kinds");
            }
            if leg.in_harness_checks != QualificationLegChecksV1::verified() {
                outcome.fail(code, s, o, "leg in-harness checks are incomplete");
            }
        }
    }
    if let Some(historical) = &index.historical_read {
        let (s, o) = (Some(historical.settlement), Some(historical.ordinal));
        if !has_exact_kinds(&historical.records, &RecordKind::HISTORICAL) {
            outcome.fail(
                code,
                s,
                o,
                "historical read records are not one quorum view and one view per endpoint",
            );
        }
        let endpoints = RecordKind::HISTORICAL_ENDPOINTS.len();
        if historical.access_with_current_policy.len() != endpoints
            || historical.access_with_stale_policy.len() != endpoints
        {
            outcome.fail(
                code,
                s,
                o,
                "historical read does not pair one current read and one refusal per endpoint",
            );
        }
        if historical.in_harness_checks != QualificationHistoricalChecksV1::verified() {
            outcome.fail(code, s, o, "historical in-harness checks are incomplete");
        }
    }
    if let Some(chain) = &index.pool_chain {
        let o = Some(ROTATED_ORDINAL);
        if !has_exact_kinds(&chain.records, &RecordKind::POOL) {
            outcome.fail(code, None, o, "pool records are not exactly A1's five");
        }
        let points = chain
            .cuts
            .iter()
            .map(|cut| cut.point.as_str())
            .collect::<Vec<_>>();
        if points != CUT_POINTS {
            outcome.fail(code, None, o, "cuts are not the four points in order");
        }
        if chain.spends.len() != 2 {
            outcome.fail(code, None, o, "pool chain does not hold two spends");
        }
    }
    let mut expected_files = index_references(index)
        .into_iter()
        .map(|entry| entry.reference.file.clone())
        .collect::<BTreeSet<_>>();
    expected_files.insert(RECEIPT_FILE.to_owned());
    match fs::read_dir(root) {
        Ok(entries) => {
            for entry in entries {
                match entry {
                    Ok(entry) => {
                        let name = entry.file_name().to_string_lossy().into_owned();
                        if !expected_files.contains(&name) {
                            outcome.fail(code, None, None, format!("unreferenced file {name}"));
                        }
                    }
                    Err(error) => {
                        outcome.fail(code, None, None, format!("directory entry: {error}"));
                    }
                }
            }
        }
        Err(error) => outcome.fail(code, None, None, format!("directory unreadable: {error}")),
    }
}

/// Stage 3 on the records: every record has its type and every settlement covers three legs.
fn decode_coverage<'a>(
    outcome: &mut CheckOutcome,
    index: &'a QualificationReceiptV1,
    records: &'a LoadedRecords,
) -> Option<DecodedReceipt<'a>> {
    let code = CheckCode::Coverage;
    let mut settlements = Vec::new();
    for settlement in &index.settlements {
        let Some(decoded) = decode_settlement(records, settlement) else {
            outcome.fail(
                code,
                Some(settlement.index),
                None,
                "a record has the wrong type",
            );
            return None;
        };
        let shapes_complete = decoded.manifest.legs.len() == LEG_COUNT
            && decoded.authorities.len() == LEG_COUNT
            && decoded.barrier.deltas.len() == LEG_COUNT
            && decoded.barrier.prepare_certificates.len() == LEG_COUNT
            && decoded.receipt.legs.len() == LEG_COUNT;
        if !shapes_complete {
            outcome.fail(
                code,
                Some(settlement.index),
                None,
                "records do not cover three legs",
            );
        }
        settlements.push(decoded);
    }
    let historical = match &index.historical_read {
        Some(historical) => {
            let views = RecordKind::HISTORICAL
                .into_iter()
                .map(
                    |kind| match record_for(records, &historical.records, kind)? {
                        Record::View(view) => Some(&**view),
                        _ => None,
                    },
                )
                .collect::<Option<Vec<_>>>();
            let Some((view, endpoint_views)) = views
                .as_deref()
                .and_then(|views| views.split_first())
                .map(|(view, endpoints)| (*view, endpoints.to_vec()))
            else {
                outcome.fail(
                    code,
                    Some(historical.settlement),
                    Some(historical.ordinal),
                    "a historical view is missing or has the wrong type",
                );
                return None;
            };
            Some(DecodedHistorical {
                index: historical,
                view,
                endpoint_views,
            })
        }
        None => None,
    };
    let pool = match &index.pool_chain {
        Some(chain) => {
            let Some(decoded) = decode_pool(records, chain) else {
                outcome.fail(
                    code,
                    None,
                    Some(ROTATED_ORDINAL),
                    "a pool record has the wrong type",
                );
                return None;
            };
            Some(decoded)
        }
        None => None,
    };
    outcome.passed().then_some(DecodedReceipt {
        settlements,
        historical,
        pool,
    })
}

fn policy_digest_is_recomputed(policy: &PrivateSettlementAuditPolicyV1) -> bool {
    policy
        .computed_policy_digest()
        .is_ok_and(|digest| digest == policy.policy_digest)
}

/// The producer's sidecar digest over a view's parts.
fn view_sidecar_digest(view: &PrivateSettlementAuditorCapsuleResponseV1) -> Result<Hash> {
    atomic_private_settlement_onecall::sidecar_digest(
        &view.audit_policy,
        &view.committee_authority,
        &view.statement,
        &view.delta,
        &view.audit_capsule,
    )
}

/// Stage 4: digests recomputed from the decoded objects equal the index and the objects.
fn check_recompute(outcome: &mut CheckOutcome, decoded: &DecodedReceipt<'_>) {
    for settlement in &decoded.settlements {
        let manifest = settlement.manifest;
        let mut scope = Scope::new(&mut *outcome, CheckCode::Recompute);
        scope.settlement = Some(settlement.index.index);
        scope.require(manifest.validate().is_ok(), "manifest does not validate");
        scope.require(
            manifest
                .computed_bundle_id()
                .is_ok_and(|bundle| bundle == manifest.bundle_id),
            "bundle identifier is not its recomputed value",
        );
        scope.require(
            manifest
                .computed_fee_intent_digest()
                .is_ok_and(|digest| digest == manifest.fee_intent_digest),
            "fee intent digest is not its recomputed value",
        );
        scope.require(
            same_hex(
                manifest.manifest_digest(),
                &settlement.index.manifest_digest,
            ),
            "manifest digest differs from the index",
        );
        scope.require(
            settlement
                .barrier
                .computed_prepared_bundle_digest()
                .is_ok_and(|digest| digest == settlement.barrier.prepared_bundle_digest)
                && hash_hex(&settlement.barrier.prepared_bundle_digest)
                    == settlement.index.prepared_bundle_digest,
            "prepared bundle digest is not recomputed or differs from the index",
        );
        scope.require(
            same_hex(
                receipt_digest(settlement.receipt),
                &settlement.index.receipt_digest,
            ),
            "receipt digest differs from the index",
        );
        for (position, leg) in settlement.legs.iter().enumerate() {
            scope.ordinal = Some(leg.index.ordinal);
            scope.require(
                settlement
                    .authorities
                    .get(position)
                    .is_some_and(|authority| {
                        same_hex(authority.digest(), &leg.index.authority_digest)
                    }),
                "authority digest differs from the index",
            );
            scope.require(
                same_hex(
                    leg.availability.digest(),
                    &leg.index.availability_certificate_digest,
                ),
                "availability certificate digest differs from the index",
            );
            scope.require(
                same_hex(leg.view.view_digest(), &leg.index.view_digest),
                "view digest differs from the index",
            );
            scope.require(
                policy_digest_is_recomputed(&leg.view.audit_policy)
                    && policy_digest_is_recomputed(&leg.view.access_audit_policy),
                "a view policy digest is not its recomputed value",
            );
            scope.require(
                same_hex(leg.approval.digest(), &leg.index.approval_digest),
                "approval digest differs from the index",
            );
            scope.require(
                same_hex(
                    leg.acknowledgement.acknowledgement_digest(),
                    &leg.index.acknowledgement_digest,
                ),
                "acknowledgement digest differs from the index",
            );
            scope.require(
                leg.view.audit_capsule.digest().is_ok() && view_sidecar_digest(leg.view).is_ok(),
                "capsule or sidecar digest cannot be computed",
            );
        }
    }
    if let Some(historical) = &decoded.historical {
        let mut scope = Scope::new(&mut *outcome, CheckCode::Recompute);
        scope.settlement = Some(historical.index.settlement);
        scope.ordinal = Some(historical.index.ordinal);
        scope.require(
            same_hex(
                historical.view.view_digest(),
                &historical.index.quorum_view_digest,
            ),
            "historical quorum view digest differs from the index",
        );
        scope.require(
            historical.endpoint_views.len() == historical.index.access_with_current_policy.len()
                && historical
                    .endpoint_views
                    .iter()
                    .zip(&historical.index.access_with_current_policy)
                    .enumerate()
                    .all(|(endpoint, (view, read))| {
                        usize::from(read.endpoint) == endpoint
                            && same_hex(view.view_digest(), &read.view_digest)
                    }),
            "a historical endpoint view digest differs from the index",
        );
        scope.require(
            std::iter::once(&historical.view)
                .chain(&historical.endpoint_views)
                .all(|view| {
                    policy_digest_is_recomputed(&view.audit_policy)
                        && policy_digest_is_recomputed(&view.access_audit_policy)
                }),
            "a historical view policy digest is not its recomputed value",
        );
    }
}

/// Stage 5, one leg: every signed field binds this leg of this settlement.
#[allow(clippy::too_many_lines)]
fn check_leg_binding_of(
    outcome: &mut CheckOutcome,
    settlement: &DecodedSettlement<'_>,
    position: usize,
    leg: &DecodedLeg<'_>,
) {
    let manifest = settlement.manifest;
    let mut scope = Scope::new(outcome, CheckCode::LegBinding);
    scope.settlement = Some(settlement.index.index);
    scope.ordinal = u8::try_from(position).ok();
    let (Some(committed), Some(authority), Some(prepare), Some(barrier_delta), Some(receipt_leg)) = (
        manifest.legs.get(position),
        settlement.authorities.get(position),
        settlement.barrier.prepare_certificates.get(position),
        settlement.barrier.deltas.get(position),
        settlement.receipt.legs.get(position),
    ) else {
        scope.require(
            false,
            "leg is outside the manifest, roster, barrier or receipt",
        );
        return;
    };
    let authority_digest = authority.digest().ok();
    let ordinal_matches = |ordinal: u8| usize::from(ordinal) == position;

    // Manifest and roster.
    scope.require(
        ordinal_matches(committed.ordinal) && ordinal_matches(leg.index.ordinal),
        "manifest leg ordinal",
    );
    scope.require(
        committed.route == authority.route,
        "roster route differs from the leg",
    );

    // Availability certificate.
    let body = &leg.availability.body;
    scope.require(
        leg.availability
            .digest()
            .is_ok_and(|digest| digest == committed.availability_certificate_digest),
        "certificate is not the one the manifest commits",
    );
    scope.require(
        body.network_id == manifest.network_id
            && body.bundle_id == manifest.bundle_id
            && ordinal_matches(body.leg_ordinal)
            && body.route == committed.route
            && Some(body.authority_digest) == authority_digest
            && body.authority_context_height == manifest.authority_context_height
            && body.payload_digest == committed.payload_digest
            && body.retention_until_height >= manifest.expiry_height,
        "certificate body binds another network, bundle, leg, roster or payload",
    );

    // Authenticated `Collecting` view.
    let view = leg.view;
    let policy = &view.audit_policy;
    scope.require(view.manifest == *manifest, "view binds another manifest");
    scope.require(
        norito::encode_canonical(&view.availability)
            .ok()
            .zip(norito::encode_canonical(leg.availability).ok())
            .is_some_and(|(inside, retained)| inside == retained),
        "retained certificate is not byte-equal to the certificate inside the view",
    );
    scope.require(
        view.lifecycle == Lifecycle::Collecting,
        "view is not Collecting",
    );
    scope.require(
        view.committee_authority == *authority,
        "view names another committee",
    );
    scope.require(
        view.access_audit_policy == *policy,
        "settlement view was read under another policy",
    );
    scope.require(
        policy.policy_digest == committed.audit_policy_digest
            && hash_hex(&policy.policy_digest) == leg.index.audit_policy_digest,
        "view policy is not the leg's committed policy",
    );
    scope.require(
        class_name(policy.body.capsule_padding) == leg.index.class
            && policy.body.revision == leg.index.audit_policy_revision,
        "view policy class or revision differs from the index",
    );
    scope.require(
        view_sidecar_digest(view)
            .is_ok_and(|digest| hash_hex(&digest) == leg.index.original_sidecar_digest),
        "view sidecar is not the producer's original",
    );
    scope.require(
        view.audit_capsule
            .digest()
            .is_ok_and(|digest| hash_hex(&digest) == leg.index.original_capsule_digest),
        "view capsule is not the producer's original",
    );
    scope.require(
        canonical_len(&view.audit_capsule) == Some(leg.index.capsule_norito_bytes)
            && capsule_size_reference(policy) == Some(leg.index.capsule_norito_bytes),
        "capsule length is not the class's fixed size",
    );
    scope.require(
        leg.index.proof_bytes == GENUINE_PROOF_BYTES,
        "stated proof length is not the genuine profile's",
    );
    scope.require(
        ordinal_matches(view.statement.leg_ordinal)
            && view
                .delta
                .digest()
                .is_ok_and(|digest| digest == committed.delta_digest),
        "view statement or delta belongs to another leg",
    );
    let attestation = &view.responder_attestation.body;
    scope.require(
        attestation.version == ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1
            && attestation.network_id == manifest.network_id
            && attestation.payload_digest == committed.payload_digest
            && view
                .view_digest()
                .is_ok_and(|digest| digest == attestation.view_digest)
            && Some(attestation.authority_digest) == authority_digest
            && attestation.lifecycle_code == Lifecycle::Collecting.attestation_code()
            && attestation.authoritative_height == view.authoritative_height,
        "view attestation body binds another view",
    );
    scope.require(
        (manifest.authority_context_height..=manifest.expiry_height)
            .contains(&view.authoritative_height),
        "view height is outside the settlement window",
    );

    // Signed approval.
    let approval = &leg.approval.body;
    scope.require(
        approval.network_id == manifest.network_id
            && approval.bundle_id == manifest.bundle_id
            && ordinal_matches(approval.leg_ordinal)
            && approval.route == committed.route
            && approval.audit_policy_digest == committed.audit_policy_digest
            && approval.audit_key_epoch == policy.body.key_epoch,
        "approval binds another network, bundle, leg or policy",
    );
    scope.require(
        view.audit_capsule
            .digest()
            .is_ok_and(|digest| digest == approval.capsule_digest)
            && approval.delta_digest == committed.delta_digest
            && view
                .statement
                .digest()
                .is_ok_and(|digest| digest == approval.statement_digest)
            && approval.proof_digest == view.delta.proof_digest
            && approval.anchor_root == view.delta.anchor_root,
        "approval binds another capsule, statement, proof or delta",
    );
    scope.require(
        Some(approval.authority_digest) == authority_digest
            && approval.authority_context_height == manifest.authority_context_height
            && approval.expiry_height == manifest.expiry_height,
        "approval binds another authority context",
    );
    scope.require(
        policy
            .body
            .auditors
            .iter()
            .any(|auditor| auditor.auditor_id == approval.auditor_id),
        "approval auditor is not in the policy",
    );

    // Signed `Audited` acknowledgement.
    let acknowledgement = leg.acknowledgement;
    scope.require(
        acknowledgement.bundle_id == manifest.bundle_id
            && acknowledgement.payload_digest == committed.payload_digest
            && ordinal_matches(acknowledgement.leg_ordinal)
            && acknowledgement.committee_authority == *authority,
        "acknowledgement binds another bundle, payload, leg or committee",
    );
    scope.require(
        acknowledgement.lifecycle == Lifecycle::Audited
            && acknowledgement.required == policy.body.min_approvals
            && acknowledgement.collected >= acknowledgement.required,
        "acknowledgement is not Audited at the policy threshold",
    );
    let acknowledged = &acknowledgement.responder_attestation.body;
    scope.require(
        acknowledged.version == ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1
            && acknowledged.network_id == manifest.network_id
            && acknowledged.payload_digest == committed.payload_digest
            && leg
                .approval
                .digest()
                .is_ok_and(|digest| digest == acknowledged.approval_digest)
            && acknowledgement
                .acknowledgement_digest()
                .is_ok_and(|digest| digest == acknowledged.acknowledgement_digest)
            && Some(acknowledged.authority_digest) == authority_digest
            && acknowledged.lifecycle_code == Lifecycle::Audited.attestation_code()
            && acknowledged.authoritative_height == acknowledgement.authoritative_height,
        "acknowledgement attestation binds another approval or acknowledgement",
    );

    // Prepare certificate, barrier delta and receipt leg.
    let expected_prepare = phase_body(
        manifest,
        position,
        authority,
        PrivateSettlementPhaseV1::Prepare,
        reserved_prepared_bundle_digest(),
    )
    .ok();
    scope.require(
        ordinal_matches(prepare.authority_catalog_index)
            && expected_prepare.as_ref() == Some(&prepare.body),
        "Prepare certificate binds another leg, manifest, delta or authority",
    );
    scope.require(
        barrier_delta
            .digest()
            .is_ok_and(|digest| digest == committed.delta_digest)
            && barrier_delta.route == committed.route
            && barrier_delta.pool_id == committed.pool_id,
        "barrier delta is not the leg's committed delta",
    );
    let expected_commit = phase_body(
        manifest,
        position,
        authority,
        PrivateSettlementPhaseV1::Commit,
        settlement.barrier.prepared_bundle_digest,
    )
    .ok();
    scope.require(
        receipt_leg.delta == *barrier_delta
            && receipt_leg.prepare.body == prepare.body
            && ordinal_matches(receipt_leg.prepare.authority_catalog_index)
            && ordinal_matches(receipt_leg.commit.authority_catalog_index)
            && expected_commit.as_ref() == Some(&receipt_leg.commit.body),
        "receipt leg binds another delta, Prepare body or barrier",
    );
}

/// Stage 5: the checks that a digest list alone cannot make. Every settlement binds the one
/// network the receipt states, whose identifier recomputes from its genesis block hash; each
/// leg's signed bodies bind its manifest's network.
fn check_leg_binding(
    outcome: &mut CheckOutcome,
    index: &QualificationReceiptV1,
    settlements: &[DecodedSettlement<'_>],
) {
    Scope::new(&mut *outcome, CheckCode::LegBinding).require(
        network_record_recomputes(&index.network),
        "the receipt's network identifier does not recompute from its genesis block hash",
    );
    let mut bundles = BTreeSet::new();
    for settlement in settlements {
        let manifest = settlement.manifest;
        let mut scope = Scope::new(&mut *outcome, CheckCode::LegBinding);
        scope.settlement = Some(settlement.index.index);
        scope.require(
            network_hex(&manifest.network_id) == index.network.network_id,
            "a settlement binds a network other than the receipt's",
        );
        scope.require(
            bundles.insert(manifest.bundle_id),
            "a bundle identifier repeats",
        );
        scope.require(
            settlement.index.network_id == network_hex(&manifest.network_id)
                && settlement.index.bundle_id == hash_hex(&manifest.bundle_id)
                && settlement.index.authority_context_height == manifest.authority_context_height
                && settlement.index.expiry_height == manifest.expiry_height,
            "index settlement fields differ from the manifest",
        );
        scope.require(
            settlement.barrier.manifest == *manifest
                && PrivateSettlementAuthorityCatalogV1::from_leg_authorities(
                    manifest,
                    settlement.authorities,
                )
                .is_ok_and(|catalog| catalog == settlement.barrier.authority_catalog),
            "barrier binds another manifest or roster",
        );
        scope.require(
            settlement.receipt.manifest == *manifest
                && settlement.receipt.authority_catalog == settlement.barrier.authority_catalog
                && settlement.receipt.finalized_height == settlement.index.finalized_height
                && settlement.receipt.finalized_height > manifest.authority_context_height
                && settlement.receipt.finalized_height <= manifest.expiry_height,
            "receipt binds another manifest, roster or height",
        );
        for (position, leg) in settlement.legs.iter().enumerate() {
            check_leg_binding_of(outcome, settlement, position, leg);
        }
    }
}

/// Encoded auditor encryption keys of a policy, for disjointness checks.
fn encryption_keys(policy: &PrivateSettlementAuditPolicyV1) -> BTreeSet<Vec<u8>> {
    policy
        .body
        .auditors
        .iter()
        .filter_map(|auditor| norito::encode_canonical(&auditor.encryption_key).ok())
        .collect()
}

/// Stage 6, the rotation record: bounded attempts, refusals at other heights, one application
/// between settlement 0's finality and settlement 1's authority context.
fn check_rotation_attempts(
    scope: &mut Scope<'_>,
    rotation: &QualificationRotationIndexV1,
    first: &DecodedSettlement<'_>,
    second: &DecodedSettlement<'_>,
) {
    let attempts = &rotation.attempts;
    let shaped = attempts.split_last().is_some_and(|(last, earlier)| {
        last.outcome == ROTATION_APPLIED
            && last.message.is_empty()
            && last.executed_height == last.target_height
            && earlier.iter().all(|attempt| {
                attempt.outcome == ROTATION_REJECTED
                    && attempt.message == ROTATION_REJECTION_MESSAGE
                    && attempt.executed_height != attempt.target_height
            })
    });
    let ascending = attempts.windows(2).all(|pair| {
        pair[0].target_height < pair[1].target_height
            && pair[0].executed_height <= pair[1].executed_height
    });
    scope.require(
        (1..=ROTATION_MAX_ATTEMPTS).contains(&attempts.len()) && shaped && ascending,
        "rotation attempts are not bounded height refusals ending in one application",
    );
    let applied = attempts.last().map_or(0, |attempt| attempt.executed_height);
    scope.require(
        first.receipt.finalized_height < applied
            && applied <= second.manifest.authority_context_height,
        "rotation was not applied between the first settlement and the second's cut",
    );
    scope.require(
        rotation.failed_attempt_cause == ROTATION_FAILED_ATTEMPT_CAUSE,
        "rotation record does not state the failed-attempt cause as REASONED",
    );
}

/// Stage 6, one historical view: settlement 0's original A1 sidecar under its revision-1
/// policy, read with revision 2's access policy after finality.
fn check_historical_view(
    scope: &mut Scope<'_>,
    view: &PrivateSettlementAuditorCapsuleResponseV1,
    read: &QualificationHistoricalReadIndexV1,
    first: &DecodedSettlement<'_>,
    original: &DecodedLeg<'_>,
    rotated_policy: &PrivateSettlementAuditPolicyV1,
) {
    let original_policy = &original.view.audit_policy;
    let position = usize::from(ROTATED_ORDINAL);
    scope.require(
        view.manifest == *first.manifest && view.availability == *original.availability,
        "historical view is not the first settlement's sidecar",
    );
    scope.require(
        view_sidecar_digest(view)
            .is_ok_and(|digest| hash_hex(&digest) == original.index.original_sidecar_digest)
            && view
                .audit_capsule
                .digest()
                .is_ok_and(|digest| hash_hex(&digest) == original.index.original_capsule_digest),
        "historical view does not carry the original sidecar and capsule",
    );
    scope.require(
        view.audit_policy == *original_policy
            && hash_hex(&original_policy.policy_digest) == read.historical_policy_digest
            && original_policy.body.capsule_padding == PrivateSettlementCapsulePaddingV1::KiB16,
        "historical view is not under the original revision and class",
    );
    scope.require(
        view.access_audit_policy == *rotated_policy
            && hash_hex(&rotated_policy.policy_digest) == read.access_policy_digest,
        "historical read was not authorized by the current revision",
    );
    scope.require(
        first
            .authorities
            .get(position)
            .is_some_and(|authority| view.committee_authority == *authority),
        "historical view names another committee",
    );
    scope.require(
        view.lifecycle == Lifecycle::Finalized
            && view.authoritative_height >= first.receipt.finalized_height
            && view.authoritative_height <= view.availability.body.retention_until_height,
        "historical view is not a finalized read within retention",
    );
    let attestation = &view.responder_attestation.body;
    scope.require(
        attestation.network_id == first.manifest.network_id
            && first
                .manifest
                .legs
                .get(position)
                .is_some_and(|leg| attestation.payload_digest == leg.payload_digest)
            && attestation.lifecycle_code == Lifecycle::Finalized.attestation_code()
            && attestation.authoritative_height == view.authoritative_height
            && view
                .view_digest()
                .is_ok_and(|digest| digest == attestation.view_digest),
        "historical view attestation binds another network, payload or view",
    );
}

/// Stage 6, the historical read: the quorum and every endpoint return the original sidecar
/// under the current access policy; the same call with revision 1's access policy and signer
/// is refused at every endpoint and by the quorum.
fn check_historical_read(
    scope: &mut Scope<'_>,
    historical: &DecodedHistorical<'_>,
    first: &DecodedSettlement<'_>,
    original: &DecodedLeg<'_>,
    rotated_policy: &PrivateSettlementAuditPolicyV1,
) {
    let read = historical.index;
    let original_policy = &original.view.audit_policy;
    scope.settlement = Some(read.settlement);
    scope.require(
        read.settlement == 0 && read.ordinal == ROTATED_ORDINAL,
        "historical read names another settlement or leg",
    );
    check_historical_view(
        scope,
        historical.view,
        read,
        first,
        original,
        rotated_policy,
    );
    let authority = first.authorities.get(usize::from(ROTATED_ORDINAL));
    let endpoints = authority.map_or(0, |authority| authority.validators.len());
    scope.require(
        endpoints == RecordKind::HISTORICAL_ENDPOINTS.len()
            && historical.endpoint_views.len() == endpoints,
        "historical read does not hold one current read per committee endpoint",
    );
    for (endpoint, view) in historical.endpoint_views.iter().enumerate() {
        check_historical_view(scope, view, read, first, original, rotated_policy);
        scope.require(
            authority.is_some_and(|authority| responder_is_endpoint(view, authority, endpoint)),
            "an endpoint's current read was signed by a validator at another position",
        );
    }
    let refusals = &read.access_with_stale_policy;
    scope.require(
        refusals.len() == endpoints
            && refusals
                .iter()
                .enumerate()
                .all(|(endpoint, refusal)| refusal_is_stale_unavailable(refusal, endpoint)),
        "a stale-credential read was not refused with 404 at its endpoint",
    );
    scope.require(
        read.quorum_with_stale_policy_refused,
        "the quorum read under the stale access policy was not refused",
    );
    let credential = &read.access_credential;
    let key = &read.decryption_key;
    scope.require(
        credential.policy_digest == read.access_policy_digest
            && rotated_policy.body.auditors.iter().any(|auditor| {
                auditor.signing_key.to_string() == credential.auditor_signing_public_key
            }),
        "access credential is not a current-revision auditor signing key",
    );
    scope.require(
        key.policy_digest == read.historical_policy_digest
            && key.key_epoch == original_policy.body.key_epoch
            && key.capsule_opened
            && key.current_revision_decryption_refused
            && credential.policy_digest != key.policy_digest
            && encryption_keys(original_policy).is_disjoint(&encryption_keys(rotated_policy)),
        "decryption key is not the original revision's, distinct from the access credential",
    );
}

/// Stage 6 (rotation): A1 moved to its next revision and class with the same stable auditor
/// identities (APS-T09), the other legs are revision 1, the rotation landed in its window, and
/// the historical read returned settlement 0's original sidecar. Pool identity across the two
/// spends is `pool_chain`'s.
fn check_revision_binding(
    outcome: &mut CheckOutcome,
    index: &QualificationReceiptV1,
    decoded: &DecodedReceipt<'_>,
) {
    if index.case != CASE_ROTATION {
        return;
    }
    let mut scope = Scope::new(outcome, CheckCode::RevisionBinding);
    let (Some(rotation), Some(historical), [first, second]) = (
        index.rotation.as_ref(),
        decoded.historical.as_ref(),
        decoded.settlements.as_slice(),
    ) else {
        scope.require(
            false,
            "rotation needs its record, its read and two settlements",
        );
        return;
    };
    let position = usize::from(ROTATED_ORDINAL);
    scope.ordinal = Some(ROTATED_ORDINAL);
    let (Some(original), Some(rotated)) = (first.legs.get(position), second.legs.get(position))
    else {
        scope.require(false, "A1 is outside the settlements");
        return;
    };
    let original_policy = &original.view.audit_policy;
    let rotated_policy = &rotated.view.audit_policy;
    scope.require(
        rotation.ordinal == ROTATED_ORDINAL
            && rotated_policy.policy_digest != original_policy.policy_digest
            && rotated_policy.body.policy_id == original_policy.body.policy_id
            && original_policy.body.revision.checked_add(1) == Some(rotated_policy.body.revision)
            && rotated_policy.body.key_epoch > original_policy.body.key_epoch,
        "settlement 1's A1 leg is not the next revision of settlement 0's policy",
    );
    // APS-T09: a successor-policy read requires the same stable auditor identity in the
    // historical policy and its wrapped-DEK set, so the successor keeps every auditor id.
    scope.require(
        rotated_policy
            .body
            .auditors
            .iter()
            .map(|auditor| &auditor.auditor_id)
            .eq(original_policy
                .body
                .auditors
                .iter()
                .map(|auditor| &auditor.auditor_id)),
        SUCCESSOR_AUDITOR_IDENTITY_REFUSAL,
    );
    scope.require(
        hash_hex(&original_policy.policy_digest) == rotation.original_policy_digest
            && hash_hex(&rotated_policy.policy_digest) == rotation.rotated_policy_digest
            && class_name(original_policy.body.capsule_padding) == rotation.original_class
            && class_name(rotated_policy.body.capsule_padding) == rotation.rotated_class
            && original_policy.body.capsule_padding == PrivateSettlementCapsulePaddingV1::KiB16
            && rotated_policy.body.capsule_padding == PrivateSettlementCapsulePaddingV1::KiB64,
        "rotation did not move A1 from KiB16 to KiB64 as recorded",
    );
    scope.require(
        first
            .manifest
            .legs
            .get(position)
            .is_some_and(|leg| pool_hex(leg.pool_id) == rotation.pool_id),
        "the rotated pool is not settlement 0's A1 pool",
    );
    // The class lives only inside the governed policy body, bound by the per-leg policy digest;
    // no projected class field exists to consult.
    for settlement in [first, second] {
        for (leg_position, leg) in settlement.legs.iter().enumerate() {
            if settlement.index.index == 1 && leg_position == position {
                continue;
            }
            scope.require(
                leg.view.audit_policy.body.revision == 1
                    && leg.view.audit_policy.body.capsule_padding
                        == PrivateSettlementCapsulePaddingV1::KiB16,
                "a leg other than A1's second spend is not revision 1 KiB16",
            );
        }
    }
    check_rotation_attempts(&mut scope, rotation, first, second);
    check_historical_read(&mut scope, historical, first, original, rotated_policy);
}

/// The expected spend entry for one settlement's A1 leg.
fn expected_spend(
    index: u8,
    settlement: &DecodedSettlement<'_>,
    sizes: (u64, u64),
) -> Option<QualificationPoolSpendV1> {
    pool_spend(index, settlement.manifest, settlement.receipt, sizes).ok()
}

/// Stage 7 (rotation): A1's chain from its activation through both spends, offline.
#[allow(clippy::too_many_lines)]
fn check_pool_chain(
    outcome: &mut CheckOutcome,
    index: &QualificationReceiptV1,
    decoded: &DecodedReceipt<'_>,
) {
    let Some(pool) = decoded.pool.as_ref() else {
        return;
    };
    let mut scope = Scope::new(outcome, CheckCode::PoolChain);
    scope.ordinal = Some(ROTATED_ORDINAL);
    let chain = pool.index;
    let activation = pool.activation;
    let position = usize::from(ROTATED_ORDINAL);
    let ([first, second], Some(rotation)) =
        (decoded.settlements.as_slice(), index.rotation.as_ref())
    else {
        scope.require(
            false,
            "pool chain needs two settlements and the rotation record",
        );
        return;
    };
    let (Some(first_leg), Some(second_leg), Some(original), Some(rotated)) = (
        first.receipt.legs.get(position),
        second.receipt.legs.get(position),
        first.legs.get(position),
        second.legs.get(position),
    ) else {
        scope.require(false, "a settlement has no A1 leg");
        return;
    };
    let (d0, d1) = (&first_leg.delta, &second_leg.delta);
    let original_policy = &original.view.audit_policy;
    let rotated_policy = &rotated.view.audit_policy;

    // One pool: the activation's route, id and asset binding, on both spends.
    scope.require(
        route_hex(&activation.route).is_ok_and(|route| route == chain.route)
            && pool_hex(activation.pool_id) == chain.pool_id,
        "pool chain names another route or pool than the activation",
    );
    for (settlement, delta) in [(first, d0), (second, d1)] {
        scope.settlement = Some(settlement.index.index);
        scope.require(
            settlement
                .manifest
                .legs
                .get(position)
                .is_some_and(|committed| {
                    committed.route == activation.route
                        && committed.pool_id == activation.pool_id
                        && committed.asset_binding_commitment == activation.asset_binding_commitment
                })
                && delta.route == activation.route
                && delta.pool_id == activation.pool_id,
            "an A1 spend is on another route, pool or asset than the activation",
        );
    }
    scope.settlement = None;
    scope.require(
        activation.audit_policy_digest == original_policy.policy_digest
            && activation.audit_key_epoch == original_policy.body.key_epoch,
        "activation does not govern A1 with settlement 0's policy",
    );

    // Origin and the two ordered appends.
    let origin_sorted = activation
        .initial_commitments
        .windows(2)
        .all(|pair| pair[0] < pair[1]);
    scope.require(
        origin_sorted
            && activation
                .initial_commitments
                .iter()
                .copied()
                .map(commitment_hex)
                .eq(chain.origin_commitments.iter().cloned()),
        "origin commitments are not the activation's sorted set",
    );
    let frontiers = pool_namespace(activation.pool_id).and_then(|namespace| {
        let origin = build_proof_managed_frontier_v1(namespace, &activation.initial_commitments)?;
        let after_first = append_outputs(namespace, &origin, &d0.output_commitments)?;
        let after_second = append_outputs(namespace, &after_first, &d1.output_commitments)?;
        Ok([origin, after_first, after_second])
    });
    let Ok(frontiers) = frontiers else {
        scope.require(false, "A1's frontier chain cannot be recomputed");
        return;
    };
    let sizes = frontiers.each_ref().map(|frontier| frontier.tree_size);
    scope.require(
        sizes == POOL_CHAIN_SIZES && root_hex(frontiers[0].root) == chain.origin_root,
        "recomputed sizes or origin root differ",
    );
    // A spend names only its anchor; the ledger appends its outputs at finalization, so the
    // appended heads are the recomputed frontiers the cuts below must show.
    scope.require(
        d0.anchor_root == frontiers[0].root && d1.anchor_root == frontiers[1].root,
        "an A1 spend does not anchor at the head it was built on",
    );
    scope.require(
        [d0.anchor_epoch, d1.anchor_epoch] == [POOL_CHAIN_EPOCHS[0], POOL_CHAIN_EPOCHS[1]],
        "A1's anchors are not epochs 1 and 2, or the second spend does not anchor at the first's \
         appended head",
    );
    let expected_spends = [
        expected_spend(0, first, (POOL_CHAIN_SIZES[0], POOL_CHAIN_SIZES[1])),
        expected_spend(1, second, (POOL_CHAIN_SIZES[1], POOL_CHAIN_SIZES[2])),
    ];
    scope.require(
        chain.spends.len() == 2
            && chain
                .spends
                .iter()
                .zip(&expected_spends)
                .all(|(stated, expected)| expected.as_ref() == Some(stated))
            && chain.spends[0].bundle_id != chain.spends[1].bundle_id
            && chain.spends[0].receipt_digest != chain.spends[1].receipt_digest,
        "pool spends differ from the receipts or do not name two distinct settlements",
    );

    // The four cuts: one A1 row each, at the recomputed frontiers.
    let rows = pool
        .cuts
        .iter()
        .map(|contexts| match contexts.contexts.as_slice() {
            [context] => Some(context),
            _ => None,
        })
        .collect::<Option<Vec<_>>>();
    let Some([s0_cut, rotated_cut, s1_cut, s1_final]) = rows.as_deref() else {
        scope.require(false, "an A1 cut does not select exactly one pool");
        return;
    };
    for context in [s0_cut, rotated_cut, s1_cut, s1_final] {
        let (row, governance) = (&context.pool.pool, &context.pool.governance);
        // The A1 row has no `governance_digest` field. It names its governance record by
        // `restricted_pool_policy_digest`, which `PrivateSettlementPoolCutProofV1::verify` requires
        // to equal the record's `governance_digest`.
        let row_governance_digest = row.restricted_pool_policy_digest;
        scope.require(
            row.route == activation.route
                && row.pool_id == activation.pool_id
                && governance.route == activation.route
                && governance.pool_id == activation.pool_id
                && governance.governance_digest == row_governance_digest
                && governance.asset_binding_commitment == activation.asset_binding_commitment,
            "a cut selects another pool or its row and governance disagree",
        );
    }
    scope.require(
        row_matches(&s0_cut.pool.pool, &frontiers[0], POOL_CHAIN_EPOCHS[0])
            && row_matches(&rotated_cut.pool.pool, &frontiers[1], POOL_CHAIN_EPOCHS[1])
            && row_matches(&s1_cut.pool.pool, &frontiers[1], POOL_CHAIN_EPOCHS[1])
            && row_matches(&s1_final.pool.pool, &frontiers[2], POOL_CHAIN_EPOCHS[2]),
        "a cut's A1 frontier is not the recomputed origin, first or second successor",
    );
    let original_digest = activation.governance_digest;
    let rotated_digest = rotated_cut.pool.pool.restricted_pool_policy_digest;
    scope.require(
        s0_cut.pool.pool.restricted_pool_policy_digest == original_digest
            && rotated_digest != original_digest
            && s1_cut.pool.pool.restricted_pool_policy_digest == rotated_digest
            && s1_final.pool.pool.restricted_pool_policy_digest == rotated_digest,
        "A1's governance digest did not move exactly once, at the rotation",
    );
    let original_governance = &s0_cut.pool.governance;
    scope.require(
        original_governance.lifecycle.governance_revision == 1
            && original_governance.audit_policy_digest == original_policy.policy_digest
            && original_governance.prior_revisions.is_empty(),
        "the s0 cut does not carry A1's first governance revision",
    );
    for context in [rotated_cut, s1_cut, s1_final] {
        let governance = &context.pool.governance;
        let lineage_keeps_original = matches!(
            governance.prior_revisions.as_slice(),
            [prior] if prior.governance_digest == original_digest
                && prior.audit_policy_digest == original_policy.policy_digest
        );
        scope.require(
            governance.lifecycle.governance_revision == ROTATED_GOVERNANCE_REVISION
                && governance.audit_policy_digest == rotated_policy.policy_digest
                && governance.audit_key_epoch == rotated_policy.body.key_epoch
                && lineage_keeps_original,
            "a cut after the rotation does not carry revision 2 with the original in its lineage",
        );
    }
    let head = &chain.head_after_rotation;
    scope.require(
        head.epoch == rotated_cut.pool.pool.epoch
            && head.root == root_hex(rotated_cut.pool.pool.root)
            && head.tree_size == rotated_cut.pool.pool.tree_size
            && head.restricted_pool_policy_digest == hash_hex(&rotated_digest)
            && head.root == root_hex(frontiers[1].root),
        "head after rotation differs from the rotated cut or the first appended head",
    );
    let after = &chain.committed_frontier_after;
    scope.require(
        after.epoch == s1_final.pool.pool.epoch
            && after.root == root_hex(s1_final.pool.pool.root)
            && after.tree_size == s1_final.pool.pool.tree_size
            && after.root == root_hex(frontiers[2].root),
        "committed frontier after settlement 1 differs from the final cut or the second appended \
         head",
    );

    // Cut records, their live verification and their heights. A frame carries no height; the
    // stated heights are ordered against the settlements and the applied rotation.
    scope.require(
        chain
            .cuts
            .iter()
            .zip(RecordKind::CONTEXTS)
            .all(|(cut, kind)| {
                chain.records.get(kind.name()).is_some_and(|reference| {
                    reference.bytes == cut.bytes && reference.sha256 == cut.sha256
                }) && cut.cut_verification.function == CUT_VERIFIED_BY
                    && cut.cut_verification.height == cut.height
                    && is_sha256_hex(&cut.cut_verification.block_hash)
            }),
        "a cut's size, digest or live verification record differs",
    );
    let applied = rotation
        .attempts
        .last()
        .map_or(u64::MAX, |attempt| attempt.executed_height);
    scope.require(
        rotated_cut.pool.governance.lifecycle.activation_height == applied,
        "revision 2 does not take effect at the height that applied the rotation",
    );
    let heights = chain.cuts.iter().map(|cut| cut.height).collect::<Vec<_>>();
    scope.require(
        matches!(
            heights.as_slice(),
            [s0, rotated, s1, last]
                if *s0 == first.manifest.authority_context_height
                    && *rotated >= applied
                    && *rotated <= second.manifest.authority_context_height
                    && *s1 == second.manifest.authority_context_height
                    && *last >= second.receipt.finalized_height
        ),
        "cut heights are not settlement 0's cut, after the rotation, settlement 1's cut and after it",
    );

    // Second input and freshness.
    let input = &chain.second_input;
    scope.require(
        input.note == SECOND_INPUT_NOTE
            && u64::from(input.leaf_position) < POOL_CHAIN_SIZES[0]
            && input.witness_source == SECOND_INPUT_WITNESS_SOURCE
            && input.path_root_equals_current_root,
        "second input is not the origin reserve with a self-checked test-local witness",
    );
    let (fresh_nullifiers, unique_recipients) = chain_freshness(first.receipt, second.receipt);
    scope.require(
        fresh_nullifiers && chain.fresh_nullifiers,
        "settlement 1's A1 nullifiers are not fresh",
    );
    scope.require(
        unique_recipients && chain.one_time_recipient_identifiers,
        "a one-time recipient identifier repeats across the receipts",
    );
}

/// Stage 8: every public verifier rerun on the decoded records.
fn check_reverify(outcome: &mut CheckOutcome, decoded: &DecodedReceipt<'_>) {
    for settlement in &decoded.settlements {
        let manifest = settlement.manifest;
        let mut scope = Scope::new(&mut *outcome, CheckCode::Reverify);
        scope.settlement = Some(settlement.index.index);
        scope.require(
            settlement.authorities.iter().all(|authority| {
                validate_private_settlement_authority_cryptography_v1(authority).is_ok()
            }),
            "a committee roster or proof of possession does not verify",
        );
        scope.require(
            SdkClient::build_private_settlement_prepare_barrier_v1(
                manifest.clone(),
                settlement.authorities,
                settlement.barrier.deltas.clone(),
                settlement.barrier.prepare_certificates.clone(),
            )
            .is_ok_and(|rebuilt| rebuilt == *settlement.barrier),
            "Prepare barrier certificates do not verify",
        );
        let receipt = settlement.receipt;
        let receipt_authorities = (0..receipt.legs.len())
            .map(|leg| {
                receipt
                    .authority_catalog
                    .authority_for_leg(&receipt.manifest, leg)
                    .ok()
            })
            .collect::<Option<Vec<_>>>();
        let receipt_barrier = receipt_authorities.and_then(|authorities| {
            SdkClient::build_private_settlement_prepare_barrier_v1(
                receipt.manifest.clone(),
                &authorities,
                receipt.legs.iter().map(|leg| leg.delta.clone()).collect(),
                receipt.legs.iter().map(|leg| leg.prepare.clone()).collect(),
            )
            .ok()
        });
        scope.require(
            receipt.validate_shape().is_ok()
                && receipt_barrier
                    .is_some_and(|rebuilt| rebuilt.quorum_equivalent_to(settlement.barrier)),
            "receipt shape or its Prepare certificates do not verify",
        );
        for (position, leg) in settlement.legs.iter().enumerate() {
            scope.ordinal = Some(leg.index.ordinal);
            let (Some(authority), Some(committed)) = (
                settlement.authorities.get(position),
                manifest.legs.get(position),
            ) else {
                scope.require(false, "leg is outside the roster or manifest");
                continue;
            };
            let payload_digest = committed.payload_digest;
            scope.require(
                view_verifies(&manifest.network_id, payload_digest, leg.view, authority).is_ok(),
                "view, its availability certificate or its attestation does not verify",
            );
            let policy = &leg.view.access_audit_policy;
            scope.require(
                approval_verifies(
                    leg.approval,
                    policy,
                    leg.acknowledgement.authoritative_height,
                )
                .is_ok(),
                "auditor approval does not verify",
            );
            scope.require(
                acknowledgement_verifies(
                    payload_digest,
                    policy,
                    leg.approval,
                    leg.acknowledgement,
                    authority,
                )
                .is_ok(),
                "acknowledgement or its attestation does not verify",
            );
        }
    }
    if let Some(historical) = &decoded.historical {
        let position = usize::from(historical.index.ordinal);
        let verifies = decoded
            .settlements
            .get(usize::from(historical.index.settlement))
            .is_some_and(|settlement| {
                settlement
                    .authorities
                    .get(position)
                    .zip(settlement.manifest.legs.get(position))
                    .is_some_and(|(authority, committed)| {
                        std::iter::once(&historical.view)
                            .chain(&historical.endpoint_views)
                            .all(|view| {
                                view_verifies(
                                    &settlement.manifest.network_id,
                                    committed.payload_digest,
                                    view,
                                    authority,
                                )
                                .is_ok()
                            })
                    })
            });
        if !verifies {
            outcome.fail(
                CheckCode::Reverify,
                Some(historical.index.settlement),
                Some(historical.index.ordinal),
                "a historical view, its availability certificate or its attestation does not verify",
            );
        }
    }
}

/// Run every check in order; `run_record` is `None` only for the writer's own record check.
fn check_qualification_receipt(root: &Path, run_record: Option<&Path>) -> CheckOutcome {
    let mut outcome = CheckOutcome::default();
    match fs::symlink_metadata(root) {
        Ok(metadata)
            if metadata.file_type().is_dir() && metadata.permissions().mode() & 0o777 == 0o700 => {}
        _ => {
            outcome.fail(
                CheckCode::MissingRecord,
                None,
                None,
                "receipt directory is not an owner-only directory",
            );
            return outcome;
        }
    }
    let index_bytes = match read_owner_only_file(&root.join(RECEIPT_FILE), MAX_INDEX_BYTES) {
        Ok(bytes) => bytes,
        Err(error) => {
            outcome.fail(
                CheckCode::MissingRecord,
                None,
                None,
                format!("{RECEIPT_FILE}: {error:#}"),
            );
            return outcome;
        }
    };
    let receipt_sha256 = sha256_hex(&index_bytes);
    outcome.receipt_sha256 = Some(receipt_sha256.clone());
    let index = match norito::json::from_slice::<QualificationReceiptV1>(&index_bytes)
        .wrap_err("decode receipt index")
        .and_then(|index| {
            ensure!(
                canonical_harness_json_bytes(&index)? == index_bytes,
                "receipt index is not canonical JSON"
            );
            Ok(index)
        }) {
        Ok(index) => index,
        Err(error) => {
            outcome.fail(CheckCode::Decode, None, None, format!("{error:#}"));
            return outcome;
        }
    };
    if let Some(run_record) = run_record {
        check_run_identity(&mut outcome, &index, &receipt_sha256, run_record);
        if !outcome.passed() {
            return outcome;
        }
    }
    let Some(records) = load_records(&mut outcome, root, &index) else {
        return outcome;
    };
    check_index_coverage(&mut outcome, root, &index);
    if !outcome.passed() {
        return outcome;
    }
    let Some(decoded) = decode_coverage(&mut outcome, &index, &records) else {
        return outcome;
    };
    let stages: [&dyn Fn(&mut CheckOutcome); 5] = [
        &|outcome| check_recompute(outcome, &decoded),
        &|outcome| check_leg_binding(outcome, &index, &decoded.settlements),
        &|outcome| check_revision_binding(outcome, &index, &decoded),
        &|outcome| check_pool_chain(outcome, &index, &decoded),
        &|outcome| check_reverify(outcome, &decoded),
    ];
    for stage in stages {
        stage(&mut outcome);
        if !outcome.passed() {
            break;
        }
    }
    outcome
}

#[derive(norito::JsonSerialize)]
struct CheckerIdentityV1 {
    commit: String,
    test_binary_sha256: String,
    test: String,
}

#[derive(norito::JsonSerialize)]
struct CheckFailureJsonV1 {
    code: String,
    settlement: Option<u8>,
    ordinal: Option<u8>,
    detail: String,
}

#[derive(norito::JsonSerialize)]
struct NotCheckedOfflineV1 {
    item: String,
    covered_by: String,
}

#[derive(norito::JsonSerialize)]
struct CheckReportV1 {
    receipt_sha256: Option<String>,
    checker: CheckerIdentityV1,
    result: String,
    failures: Vec<CheckFailureJsonV1>,
    availability_signature: String,
    availability_signature_verifier: String,
    availability_signature_keys: String,
    not_checked_offline: Vec<NotCheckedOfflineV1>,
}

fn checker_identity(function: &str) -> Result<CheckerIdentityV1> {
    let commit = std::env::var(COMMIT_ENV).wrap_err("missing APS_QUALIFICATION_COMMIT")?;
    ensure!(is_commit_hex(&commit), "malformed qualification commit");
    Ok(CheckerIdentityV1 {
        commit,
        test_binary_sha256: sha256_regular_file(&std::env::current_exe()?)?,
        test: qualification_test_name(function),
    })
}

/// The check binds itself to the receipt: it must run at the receipt's commit and be the very
/// test executable that wrote the receipt. Fails as `run_identity`.
fn check_checker_binding(outcome: &mut CheckOutcome, checker: &CheckerIdentityV1, root: &Path) {
    let index = match load_index(root) {
        Ok(index) => index,
        Err(error) => {
            outcome.fail(
                CheckCode::RunIdentity,
                None,
                None,
                format!("receipt index unreadable for the checker binding: {error:#}"),
            );
            return;
        }
    };
    let mut scope = Scope::new(outcome, CheckCode::RunIdentity);
    scope.require(
        checker.commit == index.commit,
        "the check runs at another commit than the receipt binds",
    );
    scope.require(
        checker.test_binary_sha256 == index.test_binary_sha256,
        "the check runs another test executable than the one that wrote the receipt",
    );
}

/// What a check entry point enforces: the receipt against its run record, then, once that
/// passes, the check's own identity against the receipt (so every failure keeps one stage).
fn check_receipt_as(checker: &CheckerIdentityV1, root: &Path, run_record: &Path) -> CheckOutcome {
    let mut outcome = check_qualification_receipt(root, Some(run_record));
    if outcome.passed() {
        check_checker_binding(&mut outcome, checker, root);
    }
    outcome
}

fn check_report_line(checker: CheckerIdentityV1, outcome: &CheckOutcome) -> Result<String> {
    let report = CheckReportV1 {
        receipt_sha256: outcome.receipt_sha256.clone(),
        checker,
        result: if outcome.passed() { "pass" } else { "fail" }.to_owned(),
        failures: outcome
            .failures
            .iter()
            .map(|failure| CheckFailureJsonV1 {
                code: failure.code.as_str().to_owned(),
                settlement: failure.settlement,
                ordinal: failure.ordinal,
                detail: failure.detail.clone(),
            })
            .collect(),
        availability_signature: OFFLINE_AVAILABILITY_SIGNATURE.to_owned(),
        availability_signature_verifier: AUDITOR_VIEW_VERIFIED_BY.to_owned(),
        availability_signature_keys: OFFLINE_AVAILABILITY_KEYS.to_owned(),
        not_checked_offline: NOT_CHECKED_OFFLINE
            .iter()
            .map(|(item, covered_by)| NotCheckedOfflineV1 {
                item: (*item).to_owned(),
                covered_by: (*covered_by).to_owned(),
            })
            .collect(),
    };
    Ok(format!(
        "APS_QUALIFICATION_CHECK_V1 {}",
        String::from_utf8(canonical_harness_json_bytes(&report)?)?
    ))
}

// ---------------------------------------------------------------------------------------------
// Mutations (unit negatives and the wrapper's self-test on copies of real receipts)
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mutation {
    /// N1: leg 1's approval and acknowledgement replaced by leg 0's, digests restated.
    BorrowedLeg,
    /// N2: leg 2's view replaced by leg 0's, digests restated.
    BorrowedView,
    /// N3: leg 1's certificate replaced by the same ordinal's from another run.
    BorrowedRun,
    /// N4: settlement 1's A1 view replaced by settlement 0's.
    BorrowedRevision,
    /// N5: ordinal 2 removed from the index and its files deleted.
    MissingLeg,
    /// N6: ordinal 1 listed twice.
    DuplicateLeg,
    /// N7: one listed file digest altered.
    ChangedDigest,
    /// N8: one byte of a signed record's frame changed, its listed file digest restated.
    ChangedRecordBytes,
    /// N8: one signature byte of a re-encoded signed record changed, its digests restated.
    ChangedRecordSignature,
    /// N9: a referenced record deleted.
    MissingFile,
    /// N10: the wrapper record names another test executable.
    WrongRunIdentity,
    /// N11: settlement 1 replaced by one that does not continue A1's head.
    BrokenChain,
    /// N12: settlement 1 replaced by one whose ordinal 1 is another, once-used pool.
    FreshPoolSubstitute,
    /// N13: the rotated cut's A1 epoch changed, its digests restated.
    AlteredHead,
    /// N14: one origin commitment changed in the activation and the index, digests restated.
    SubstitutedOrigin,
}

impl Mutation {
    const ALL: [Self; 15] = [
        Self::BorrowedLeg,
        Self::BorrowedView,
        Self::BorrowedRun,
        Self::BorrowedRevision,
        Self::MissingLeg,
        Self::DuplicateLeg,
        Self::ChangedDigest,
        Self::ChangedRecordBytes,
        Self::ChangedRecordSignature,
        Self::MissingFile,
        Self::WrongRunIdentity,
        Self::BrokenChain,
        Self::FreshPoolSubstitute,
        Self::AlteredHead,
        Self::SubstitutedOrigin,
    ];

    const fn name(self) -> &'static str {
        match self {
            Self::BorrowedLeg => "n1_borrowed_leg",
            Self::BorrowedView => "n2_borrowed_view",
            Self::BorrowedRun => "n3_borrowed_run",
            Self::BorrowedRevision => "n4_borrowed_revision",
            Self::MissingLeg => "n5_missing_leg",
            Self::DuplicateLeg => "n6_duplicate_leg",
            Self::ChangedDigest => "n7_changed_digest",
            Self::ChangedRecordBytes => "n8_changed_record_bytes",
            Self::ChangedRecordSignature => "n8_changed_record_signature",
            Self::MissingFile => "n9_missing_file",
            Self::WrongRunIdentity => "n10_wrong_run_identity",
            Self::BrokenChain => "n11_broken_chain",
            Self::FreshPoolSubstitute => "n12_fresh_pool_substitute",
            Self::AlteredHead => "n13_altered_head",
            Self::SubstitutedOrigin => "n14_substituted_origin",
        }
    }

    const fn rotation_only(self) -> bool {
        matches!(
            self,
            Self::BorrowedRevision
                | Self::BrokenChain
                | Self::FreshPoolSubstitute
                | Self::AlteredHead
                | Self::SubstitutedOrigin
        )
    }

    /// The one stage code a mutation must produce, when it does not depend on its source.
    const fn fixed_code(self) -> Option<CheckCode> {
        match self {
            Self::BorrowedLeg | Self::BorrowedView | Self::BorrowedRun | Self::BorrowedRevision => {
                Some(CheckCode::LegBinding)
            }
            Self::MissingLeg | Self::DuplicateLeg => Some(CheckCode::Coverage),
            Self::ChangedDigest => Some(CheckCode::FileDigest),
            Self::ChangedRecordBytes => Some(CheckCode::Decode),
            Self::ChangedRecordSignature => Some(CheckCode::Reverify),
            Self::MissingFile => Some(CheckCode::MissingRecord),
            Self::WrongRunIdentity => Some(CheckCode::RunIdentity),
            Self::AlteredHead | Self::SubstitutedOrigin => Some(CheckCode::PoolChain),
            Self::BrokenChain | Self::FreshPoolSubstitute => None,
        }
    }
}

/// Where a substituted settlement comes from: a receipt directory and the settlement's index.
#[derive(Clone, Copy)]
struct SettlementSource<'a> {
    root: &'a Path,
    settlement: u8,
}

/// Records the mutations borrow from other retained runs.
#[derive(Clone, Copy, Default)]
struct MutationSources<'a> {
    /// Another run of the same case (N3).
    other_run: Option<&'a Path>,
    /// Settlement 1 of a chain that does not continue this run's A1 head (N11).
    broken_chain: Option<SettlementSource<'a>>,
    /// A settlement whose ordinal 1 is a once-used pool other than A1 (N12).
    fresh_pool: Option<SettlementSource<'a>>,
}

/// One settlement of a source index, by its `index` field.
fn source_settlement(
    index: &QualificationReceiptV1,
    settlement: u8,
) -> Result<&QualificationSettlementIndexV1> {
    index
        .settlements
        .iter()
        .find(|candidate| candidate.index == settlement)
        .ok_or_else(|| eyre!("source has no settlement {settlement}"))
}

/// The exact stage code expected for a substitution, fixed from the indexes before checking.
///
/// A different network is refused at `leg_binding`; the same network with a different rotated
/// policy at `revision_binding`; otherwise only the chain differs, refused at `pool_chain`.
fn substitution_code(
    index: &QualificationReceiptV1,
    source: &QualificationSettlementIndexV1,
) -> CheckCode {
    let ordinal = usize::from(ROTATED_ORDINAL);
    let network = Some(&index.network.network_id);
    let rotated_policy = index
        .settlements
        .get(1)
        .and_then(|second| second.legs.get(ordinal))
        .map(|leg| (&leg.audit_policy_digest, leg.audit_policy_revision));
    let source_policy = source
        .legs
        .get(ordinal)
        .map(|leg| (&leg.audit_policy_digest, leg.audit_policy_revision));
    if network != Some(&source.network_id) {
        CheckCode::LegBinding
    } else if rotated_policy != source_policy {
        CheckCode::RevisionBinding
    } else {
        CheckCode::PoolChain
    }
}

/// Whether a checker outcome refused with exactly the expected stage code.
fn refused_with(outcome: &CheckOutcome, expected: CheckCode) -> bool {
    outcome.stage() == Some(expected)
}

/// A private copy of a receipt directory and its run record.
struct ReceiptCopy {
    _directory: tempfile::TempDir,
    root: PathBuf,
    run_record: PathBuf,
}

fn owner_only_tempdir() -> Result<(tempfile::TempDir, PathBuf)> {
    let directory = tempfile::tempdir()?;
    fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700))?;
    let root = directory.path().join("receipt");
    fs::create_dir(&root)?;
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700))?;
    Ok((directory, root))
}

fn copy_receipt(root: &Path, run_record: &Path) -> Result<ReceiptCopy> {
    let (directory, copy_root) = owner_only_tempdir()?;
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        ensure!(
            fs::symlink_metadata(entry.path())?.file_type().is_file(),
            "receipt directory holds a non-file"
        );
        let target = copy_root.join(entry.file_name());
        fs::copy(entry.path(), &target)?;
        fs::set_permissions(&target, fs::Permissions::from_mode(0o600))?;
    }
    let copy_run_record = directory.path().join("run.json");
    fs::copy(run_record, &copy_run_record)?;
    Ok(ReceiptCopy {
        _directory: directory,
        root: copy_root,
        run_record: copy_run_record,
    })
}

fn load_index(root: &Path) -> Result<QualificationReceiptV1> {
    Ok(norito::json::from_slice(&read_owner_only_file(
        &root.join(RECEIPT_FILE),
        MAX_INDEX_BYTES,
    )?)?)
}

/// Replace a file's bytes, keeping it owner-only.
fn overwrite(path: &Path, bytes: &[u8]) -> Result<()> {
    fs::write(path, bytes)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    Ok(())
}

/// Rewrite the index canonically and restate the run record's receipt digest to match.
fn store_index(copy: &ReceiptCopy, index: &QualificationReceiptV1) -> Result<()> {
    let bytes = canonical_harness_json_bytes(index)?;
    overwrite(&copy.root.join(RECEIPT_FILE), &bytes)?;
    let mut run: QualificationRunRecordV1 = norito::json::from_slice(&read_bounded_regular_file(
        &copy.run_record,
        MAX_INDEX_BYTES,
    )?)?;
    run.receipt_sha256 = sha256_hex(&bytes);
    fs::write(&copy.run_record, canonical_harness_json_bytes(&run)?)?;
    Ok(())
}

fn leg_index_mut(
    index: &mut QualificationReceiptV1,
    settlement: usize,
    ordinal: u8,
) -> Result<&mut QualificationLegIndexV1> {
    index
        .settlements
        .get_mut(settlement)
        .and_then(|settlement| {
            settlement
                .legs
                .iter_mut()
                .find(|leg| leg.ordinal == ordinal)
        })
        .ok_or_else(|| eyre!("receipt has no settlement {settlement} leg {ordinal}"))
}

fn leg_record_bytes(
    root: &Path,
    index: &QualificationReceiptV1,
    settlement: usize,
    ordinal: u8,
    kind: RecordKind,
) -> Result<Vec<u8>> {
    let leg = index
        .settlements
        .get(settlement)
        .and_then(|settlement| settlement.legs.iter().find(|leg| leg.ordinal == ordinal))
        .ok_or_else(|| eyre!("receipt has no settlement {settlement} leg {ordinal}"))?;
    let reference = leg
        .records
        .get(kind.name())
        .ok_or_else(|| eyre!("leg has no {} record", kind.name()))?;
    read_owner_only_file(&root.join(&reference.file), kind.byte_limit())
}

/// Replace one leg record's bytes and restate every digest the index lists for that record.
fn restate_leg_record(
    copy: &ReceiptCopy,
    index: &mut QualificationReceiptV1,
    settlement: usize,
    ordinal: u8,
    kind: RecordKind,
    bytes: &[u8],
) -> Result<()> {
    let leg = leg_index_mut(index, settlement, ordinal)?;
    let reference = leg
        .records
        .get_mut(kind.name())
        .ok_or_else(|| eyre!("leg has no {} record", kind.name()))?;
    overwrite(&copy.root.join(&reference.file), bytes)?;
    reference.sha256 = sha256_hex(bytes);
    reference.bytes = u64::try_from(bytes.len())?;
    match decode_record(kind, bytes)? {
        Record::Availability(certificate) => {
            leg.availability_certificate_digest = hash_hex(&certificate.digest()?);
        }
        Record::View(view) => leg.view_digest = hash_hex(&view.view_digest()?),
        Record::Approval(approval) => leg.approval_digest = hash_hex(&approval.digest()?),
        Record::Acknowledgement(acknowledgement) => {
            leg.acknowledgement_digest = hash_hex(&acknowledgement.acknowledgement_digest()?);
        }
        _ => return Err(eyre!("{} is not a leg record", kind.name())),
    }
    Ok(())
}

/// Replace one pool record's bytes and restate its listed digest, size and cut entry.
fn restate_pool_record(
    copy: &ReceiptCopy,
    index: &mut QualificationReceiptV1,
    kind: RecordKind,
    bytes: &[u8],
) -> Result<()> {
    let chain = index
        .pool_chain
        .as_mut()
        .ok_or_else(|| eyre!("receipt has no pool chain"))?;
    let reference = chain
        .records
        .get_mut(kind.name())
        .ok_or_else(|| eyre!("pool chain has no {} record", kind.name()))?;
    overwrite(&copy.root.join(&reference.file), bytes)?;
    reference.sha256 = sha256_hex(bytes);
    reference.bytes = u64::try_from(bytes.len())?;
    if let Some(position) = RecordKind::CONTEXTS
        .iter()
        .position(|context| *context == kind)
    {
        let cut = chain
            .cuts
            .get_mut(position)
            .ok_or_else(|| eyre!("pool chain has no cut {position}"))?;
        cut.sha256.clone_from(&reference.sha256);
        cut.bytes = reference.bytes;
    }
    Ok(())
}

fn pool_record_bytes(
    copy: &ReceiptCopy,
    index: &QualificationReceiptV1,
    kind: RecordKind,
) -> Result<Vec<u8>> {
    let reference = index
        .pool_chain
        .as_ref()
        .and_then(|chain| chain.records.get(kind.name()))
        .ok_or_else(|| eyre!("receipt has no {} record", kind.name()))?;
    read_owner_only_file(&copy.root.join(&reference.file), kind.byte_limit())
}

/// Replace settlement 1 with `source`'s settlement, its files renamed to settlement 1.
fn substitute_second_settlement(
    copy: &ReceiptCopy,
    index: &mut QualificationReceiptV1,
    source: SettlementSource<'_>,
) -> Result<()> {
    let source_index = load_index(source.root)?;
    let mut substitute = source_settlement(&source_index, source.settlement)?.clone();
    let target = index
        .settlements
        .get_mut(1)
        .ok_or_else(|| eyre!("receipt has no settlement 1"))?;
    for reference in target
        .records
        .values()
        .chain(target.legs.iter().flat_map(|leg| leg.records.values()))
    {
        fs::remove_file(copy.root.join(&reference.file))?;
    }
    substitute.index = 1;
    let rename = |place: RecordPlace,
                  records: &mut BTreeMap<String, QualificationRecordRefV1>|
     -> Result<()> {
        for (kind, reference) in records.iter_mut() {
            let kind = RecordKind::from_name(kind).ok_or_else(|| eyre!("unknown kind {kind}"))?;
            let bytes =
                read_owner_only_file(&source.root.join(&reference.file), kind.byte_limit())?;
            reference.file = place.file_name(kind);
            overwrite(&copy.root.join(&reference.file), &bytes)?;
        }
        Ok(())
    };
    rename(RecordPlace::Settlement(1), &mut substitute.records)?;
    for leg in &mut substitute.legs {
        rename(RecordPlace::Leg(1, leg.ordinal), &mut leg.records)?;
    }
    *target = substitute;
    Ok(())
}

#[allow(clippy::too_many_lines)]
fn apply_mutation(
    copy: &ReceiptCopy,
    mutation: Mutation,
    sources: MutationSources<'_>,
) -> Result<()> {
    let mut index = load_index(&copy.root)?;
    let rotated = ROTATED_ORDINAL;
    match mutation {
        Mutation::BorrowedLeg => {
            for kind in [RecordKind::Approval, RecordKind::Acknowledgement] {
                let bytes = leg_record_bytes(&copy.root, &index, 0, 0, kind)?;
                restate_leg_record(copy, &mut index, 0, 1, kind, &bytes)?;
            }
            store_index(copy, &index)
        }
        Mutation::BorrowedView => {
            let bytes = leg_record_bytes(&copy.root, &index, 0, 0, RecordKind::AuditorView)?;
            restate_leg_record(copy, &mut index, 0, 2, RecordKind::AuditorView, &bytes)?;
            store_index(copy, &index)
        }
        Mutation::BorrowedRun => {
            let other_root = sources
                .other_run
                .ok_or_else(|| eyre!("N3 needs another run's receipt"))?;
            let other = load_index(other_root)?;
            let bytes = leg_record_bytes(other_root, &other, 0, 1, RecordKind::Availability)?;
            restate_leg_record(copy, &mut index, 0, 1, RecordKind::Availability, &bytes)?;
            store_index(copy, &index)
        }
        Mutation::BorrowedRevision => {
            let bytes = leg_record_bytes(&copy.root, &index, 0, rotated, RecordKind::AuditorView)?;
            restate_leg_record(
                copy,
                &mut index,
                1,
                rotated,
                RecordKind::AuditorView,
                &bytes,
            )?;
            store_index(copy, &index)
        }
        Mutation::MissingLeg => {
            let settlement = index
                .settlements
                .first_mut()
                .ok_or_else(|| eyre!("receipt has no settlement"))?;
            let position = settlement
                .legs
                .iter()
                .position(|leg| leg.ordinal == 2)
                .ok_or_else(|| eyre!("receipt has no ordinal 2"))?;
            let removed = settlement.legs.remove(position);
            for reference in removed.records.values() {
                fs::remove_file(copy.root.join(&reference.file))?;
            }
            store_index(copy, &index)
        }
        Mutation::DuplicateLeg => {
            let settlement = index
                .settlements
                .first_mut()
                .ok_or_else(|| eyre!("receipt has no settlement"))?;
            let duplicate = settlement
                .legs
                .iter()
                .find(|leg| leg.ordinal == 1)
                .cloned()
                .ok_or_else(|| eyre!("receipt has no ordinal 1"))?;
            settlement.legs.insert(2, duplicate);
            store_index(copy, &index)
        }
        Mutation::ChangedDigest => {
            let reference = index
                .settlements
                .first_mut()
                .and_then(|settlement| settlement.records.get_mut(RecordKind::Manifest.name()))
                .ok_or_else(|| eyre!("receipt has no manifest record"))?;
            let mut digest = reference.sha256.clone().into_bytes();
            let last = digest
                .last_mut()
                .ok_or_else(|| eyre!("empty listed digest"))?;
            *last = if *last == b'0' { b'1' } else { b'0' };
            reference.sha256 = String::from_utf8(digest)?;
            store_index(copy, &index)
        }
        Mutation::ChangedRecordBytes => {
            let leg = leg_index_mut(&mut index, 0, 0)?;
            let reference = leg
                .records
                .get_mut(RecordKind::Approval.name())
                .ok_or_else(|| eyre!("leg has no approval record"))?;
            let path = copy.root.join(&reference.file);
            let mut bytes = read_owner_only_file(&path, MAX_RECORD_BYTES)?;
            let middle = bytes.len() / 2;
            bytes[middle] ^= 0x01;
            overwrite(&path, &bytes)?;
            reference.sha256 = sha256_hex(&bytes);
            store_index(copy, &index)
        }
        Mutation::ChangedRecordSignature => {
            let bytes = leg_record_bytes(&copy.root, &index, 0, 0, RecordKind::Acknowledgement)?;
            let mut acknowledgement =
                decode_exact::<PrivateSettlementAuditApprovalResponseV1>(&bytes)?;
            let signature = &mut acknowledgement.responder_attestation.signature;
            *signature = with_changed_last_byte(signature)?;
            let changed = norito::encode_canonical(&acknowledgement)?;
            restate_leg_record(
                copy,
                &mut index,
                0,
                0,
                RecordKind::Acknowledgement,
                &changed,
            )?;
            store_index(copy, &index)
        }
        Mutation::MissingFile => {
            let leg = leg_index_mut(&mut index, 0, 1)?;
            let reference = leg
                .records
                .get(RecordKind::Approval.name())
                .ok_or_else(|| eyre!("leg has no approval record"))?;
            fs::remove_file(copy.root.join(&reference.file))?;
            Ok(())
        }
        Mutation::WrongRunIdentity => {
            let mut run: QualificationRunRecordV1 = norito::json::from_slice(
                &read_bounded_regular_file(&copy.run_record, MAX_INDEX_BYTES)?,
            )?;
            run.test_binary_sha256_before = sha256_hex(b"another test executable");
            fs::write(&copy.run_record, canonical_harness_json_bytes(&run)?)?;
            Ok(())
        }
        Mutation::BrokenChain => {
            let source = sources
                .broken_chain
                .ok_or_else(|| eyre!("N11 needs a settlement that breaks A1's chain"))?;
            substitute_second_settlement(copy, &mut index, source)?;
            store_index(copy, &index)
        }
        Mutation::FreshPoolSubstitute => {
            let source = sources
                .fresh_pool
                .ok_or_else(|| eyre!("N12 needs a settlement on a once-used pool"))?;
            substitute_second_settlement(copy, &mut index, source)?;
            store_index(copy, &index)
        }
        Mutation::AlteredHead => {
            let kind = RecordKind::ContextRotated;
            let mut contexts = decode_contexts(&pool_record_bytes(copy, &index, kind)?)?;
            let context = contexts
                .contexts
                .first_mut()
                .ok_or_else(|| eyre!("rotated cut selects no pool"))?;
            context.pool.pool.epoch = context.pool.pool.epoch.wrapping_add(1);
            restate_pool_record(
                copy,
                &mut index,
                kind,
                &norito::encode_canonical(&contexts)?,
            )?;
            store_index(copy, &index)
        }
        Mutation::SubstitutedOrigin => {
            let kind = RecordKind::PoolActivation;
            let mut activation = decode_exact::<ActivatePrivateSettlementPoolV1>(
                &pool_record_bytes(copy, &index, kind)?,
            )?;
            let first = activation
                .initial_commitments
                .first_mut()
                .ok_or_else(|| eyre!("activation has no origin commitment"))?;
            let mut bytes = first.into_bytes();
            bytes[31] ^= 0x01;
            *first = PrivacyCommitmentV1::new(bytes);
            let commitments = activation
                .initial_commitments
                .iter()
                .copied()
                .map(commitment_hex)
                .collect::<Vec<_>>();
            restate_pool_record(
                copy,
                &mut index,
                kind,
                &norito::encode_canonical(&activation)?,
            )?;
            if let Some(chain) = index.pool_chain.as_mut() {
                chain.origin_commitments = commitments;
            }
            store_index(copy, &index)
        }
    }
}

/// One mutation's result in the self-test line.
#[derive(norito::JsonSerialize)]
struct SelfTestRowV1 {
    mutation: String,
    expected: String,
    observed: Vec<String>,
    refused: bool,
}

/// The exact stage code `mutation` must produce on this receipt with these sources.
fn expected_code(
    mutation: Mutation,
    index: &QualificationReceiptV1,
    sources: MutationSources<'_>,
) -> Result<CheckCode> {
    if let Some(code) = mutation.fixed_code() {
        return Ok(code);
    }
    let source = match mutation {
        Mutation::BrokenChain => sources.broken_chain,
        Mutation::FreshPoolSubstitute => sources.fresh_pool,
        _ => None,
    }
    .ok_or_else(|| eyre!("{} has no source", mutation.name()))?;
    let source_index = load_index(source.root)?;
    Ok(substitution_code(
        index,
        source_settlement(&source_index, source.settlement)?,
    ))
}

/// Apply every applicable mutation to a fresh copy and check that each copy is refused with
/// exactly its expected stage code, after the original passes, checker binding included.
fn run_mutation_self_test(
    root: &Path,
    run_record: &Path,
    checker: &CheckerIdentityV1,
    sources: MutationSources<'_>,
) -> Result<(bool, Vec<SelfTestRowV1>)> {
    let original = check_receipt_as(checker, root, run_record);
    ensure!(
        original.passed(),
        "original receipt does not pass: {}",
        describe_failures(&original.failures)
    );
    let index = load_index(root)?;
    let mut rows = Vec::new();
    for mutation in Mutation::ALL {
        if mutation.rotation_only() && index.case != CASE_ROTATION {
            continue;
        }
        let expected = expected_code(mutation, &index, sources)?;
        let copy = copy_receipt(root, run_record)?;
        apply_mutation(&copy, mutation, sources)?;
        let outcome = check_qualification_receipt(&copy.root, Some(&copy.run_record));
        let observed = outcome
            .failures
            .iter()
            .map(|failure| failure.code.as_str().to_owned())
            .collect::<BTreeSet<_>>();
        rows.push(SelfTestRowV1 {
            mutation: mutation.name().to_owned(),
            expected: expected.as_str().to_owned(),
            observed: observed.into_iter().collect(),
            refused: refused_with(&outcome, expected),
        });
    }
    Ok((rows.iter().all(|row| row.refused), rows))
}

// ---------------------------------------------------------------------------------------------
// Real-process cases (ignored; each starts sixteen validators)
// ---------------------------------------------------------------------------------------------

/// Base seed of the mixed-class case's network.
const MIXED_CLASS_NETWORK_SEED: &str = "aps-qualification:mixed-class:v1";
/// Base seed of the rotation case's network.
const ROTATION_NETWORK_SEED: &str = "aps-qualification:rotation:v1";
/// Capsule classes of the mixed-class settlement, in leg order.
const MIXED_CLASSES: [PrivateSettlementCapsulePaddingV1; LEG_COUNT] = [
    PrivateSettlementCapsulePaddingV1::KiB16,
    PrivateSettlementCapsulePaddingV1::KiB64,
    PrivateSettlementCapsulePaddingV1::KiB16,
];
/// Blocks from a case's privacy activation to the one expiry all of its settlements share.
const CASE_EXPIRY_BLOCKS: u64 = 1_000;
/// Value of A1's origin reserve note; settlement 1 pays all of it to the recipient.
const RESERVE_VALUE: u128 = 1;
/// Every sibling of the fresh virtual dummy's path. Its membership is not checked, and the
/// wallet refuses a zero sibling.
const DUMMY_PATH_SIBLING: [u8; 32] = [0xED; 32];
/// Offset of the fresh B pools' key, pool, salt and policy seeds, disjoint from the A pools'.
const FRESH_POOL_SEED_OFFSET: u8 = 8;
/// Seed of A1's revision-2 auditor signing key.
const ROTATED_AUDITOR_SEED: u8 = 0x3F;
/// Seed of the generator of A1's revision-2 hybrid key. Its ML-KEM half is hedged with live
/// entropy, so the key differs on every construction; it is generated once per case.
const ROTATED_ENCRYPTION_SEED: u8 = 0x4F;

/// The live network and clients one qualification case drives.
struct LiveCase<'a> {
    network: &'a Network,
    runtime: &'a tokio::runtime::Runtime,
    sponsor: &'a Client,
    committees: &'a [CommitteeEndpoints],
}

/// What every case establishes before its first pool activation.
struct CaseSetup {
    sponsor: Client,
    identity: QualificationIdentityV1,
    activated_height: u64,
    routes: Vec<PrivateSettlementRouteV1>,
    committees: Vec<CommitteeEndpoints>,
}

/// The sixteen-process N=3 topology every case runs.
fn qualification_shape() -> Result<TopologyShape> {
    let shape = TopologyShape::new(PARTICIPANT_COUNT);
    shape.validate()?;
    ensure!(
        PARTICIPANT_COUNT == LEG_COUNT
            && shape.global_validator_count() == 4
            && shape.participant_validator_count() == 12
            && shape.process_count() == 16,
        "qualification cases run four global and twelve participant validators"
    );
    Ok(shape)
}

/// Start one case's serialized network. From the moment this returns, the caller shuts it down
/// on every path.
fn start_qualification_network(
    seed: &str,
    context: &str,
) -> Result<(sandbox::SerializedNetwork, tokio::runtime::Runtime, Instant)> {
    // The identity reads the commit after startup; a missing one fails before any peer starts.
    ensure!(
        std::env::var(COMMIT_ENV).is_ok_and(|commit| is_commit_hex(&commit)),
        "missing or malformed APS_QUALIFICATION_COMMIT"
    );
    let started_at = Instant::now();
    let builder = n3_smoke_builder(qualification_shape()?).with_base_seed(seed);
    let started = sandbox::start_network_blocking_or_skip(builder, context)?;
    let Some((network, runtime)) = sandbox::enforce_network_start_requirement(started, context)?
    else {
        return Err(eyre!(
            "a qualification case cannot pass without its sixteen-process network"
        ));
    };
    Ok((network, runtime, started_at))
}

/// The launch directories as observed right after the network started, then readiness,
/// participant assets, the private-note profile and the case identity, in the happy-day order.
fn setup_case(
    network: &Network,
    runtime: &tokio::runtime::Runtime,
    function: &str,
    started_at: Instant,
) -> Result<CaseSetup> {
    // Before any client work: where the harness actually created this network's directory.
    let launch = observed_launch(network)?;
    let shape = qualification_shape()?;
    let deadline = started_at
        .checked_add(network.peer_startup_timeout())
        .ok_or_else(|| eyre!("qualification startup deadline exceeds the monotonic clock"))?;
    verify_controller_readiness(network, runtime, Some(deadline))?;
    let sponsor = network.client();
    prepare_participant_assets(network, shape)?;
    let activated_height = require_genesis_private_note_profile(&sponsor)?;
    let identity = qualification_identity(
        function,
        validator_binary_sha256(network, runtime)?,
        qualification_network(network)?,
        launch,
    )?;
    let routes = routes_from_network(network, shape)?;
    ensure!(
        routes.len() == LEG_COUNT,
        "a qualification case needs exactly three participant routes"
    );
    let committees = committees_from_network(network, shape, &routes)?;
    Ok(CaseSetup {
        sponsor,
        identity,
        activated_height,
        routes,
        committees,
    })
}

/// The sponsor peer's committed Global height.
fn committed_height(sponsor: &Client) -> Result<u64> {
    Ok(sponsor
        .client()
        .get_privacy_capabilities()?
        .committed_height)
}

/// A committee endpoint that had not committed the required height when the wait ended.
#[derive(Debug, Clone, PartialEq, Eq)]
struct EndpointHeightTimeout {
    endpoint: usize,
    url: String,
    /// The last committed height read from the endpoint; `None` if no read succeeded.
    observed: Option<u64>,
    required: u64,
}

impl std::fmt::Display for EndpointHeightTimeout {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self {
            endpoint,
            url,
            observed,
            required,
        } = self;
        let observed = observed
            .as_ref()
            .map_or_else(|| "unreadable".to_owned(), ToString::to_string);
        write!(
            formatter,
            "committee endpoint {endpoint} ({url}) is at height {observed}, below the required \
             {required} within {FINALITY_TIMEOUT:?}"
        )
    }
}

impl std::error::Error for EndpointHeightTimeout {}

/// The first endpoint, in order, whose last read height is missing or below `required`.
fn first_endpoint_below(heights: &[Option<u64>], required: u64) -> Option<(usize, Option<u64>)> {
    heights
        .iter()
        .enumerate()
        .find(|(_, height)| height.is_none_or(|height| height < required))
        .map(|(endpoint, height)| (endpoint, *height))
}

/// Wait until every endpoint has committed `required`, reading each endpoint's own committed
/// height through its peer's client, within the finality timeout; on timeout, fail with an
/// [`EndpointHeightTimeout`] naming the first endpoint still below.
fn wait_for_endpoint_heights(network: &Network, endpoints: &[Url], required: u64) -> Result<()> {
    let readers = endpoints
        .iter()
        .map(|url| {
            network
                .all_peers()
                .find(|peer| Url::parse(&peer.torii_url()).is_ok_and(|torii| &torii == url))
                .map(NetworkPeer::client)
                .ok_or_else(|| eyre!("no network peer serves committee endpoint {url}"))
        })
        .collect::<Result<Vec<_>>>()?;
    let started = Instant::now();
    loop {
        let heights = readers
            .iter()
            .map(|reader| {
                reader
                    .client()
                    .get_privacy_capabilities()
                    .ok()
                    .map(|manifest| manifest.committed_height)
            })
            .collect::<Vec<_>>();
        let Some((endpoint, observed)) = first_endpoint_below(&heights, required) else {
            return Ok(());
        };
        if started.elapsed() >= FINALITY_TIMEOUT {
            return Err(EndpointHeightTimeout {
                endpoint,
                url: endpoints[endpoint].to_string(),
                observed,
                required,
            }
            .into());
        }
        thread::sleep(POLL_INTERVAL);
    }
}

/// One sponsor transaction carrying `instruction` under the bounded Nexus fee.
fn sponsor_transaction(
    sponsor: &Client,
    instruction: impl Into<InstructionBox>,
) -> Result<SignedTransaction> {
    let account = sponsor.account_client();
    let instruction: InstructionBox = instruction.into();
    account
        .prepare_transaction(iroha::client::AccountTransactionDraft::new(
            [instruction],
            bounded_nexus_fee(),
            Metadata::default(),
        ))
        .and_then(|payload| account.sign_transaction(payload))
        .wrap_err("build a qualification sponsor transaction")
}

/// Submit one sponsor instruction and wait until it applies.
fn submit_sponsor_instruction(
    sponsor: &Client,
    instruction: impl Into<InstructionBox>,
) -> Result<()> {
    let transaction = sponsor_transaction(sponsor, instruction)?;
    sponsor.submit_transaction_and_wait(&transaction)?;
    Ok(())
}

/// The node's message for a transaction refused by an instruction's invariant; any other
/// failure (transport, timeout, fee, another category) is an error, not a refusal.
fn rotation_rejection_message(error: &eyre::Report) -> Result<String> {
    let Some(TransactionRejectionReason::Validation(ValidationFail::InstructionFailed(
        InstructionExecutionError::InvariantViolation(message),
    ))) = error.downcast_ref::<TransactionRejectionReason>()
    else {
        return Err(eyre!(
            "the rotation failed outside an instruction refusal: {error:?}"
        ));
    };
    Ok(message.to_string())
}

/// One Global finality proof, retried within the finality timeout until the peer serves it.
fn finality_proof(
    reader: &SdkClient,
    height: u64,
) -> Result<iroha_data_model::sumeragi_finality::SumeragiFinalityProof> {
    let height = NonZeroU64::new(height).ok_or_else(|| eyre!("finality starts at height one"))?;
    let started = Instant::now();
    loop {
        match reader.get_sumeragi_finality_proof(height, SumeragiRootScope::Global) {
            Ok(proof) => return Ok(proof),
            Err(error) if started.elapsed() >= FINALITY_TIMEOUT => {
                return Err(error.wrap_err(format!("no Global finality proof at height {height}")));
            }
            Err(_) => thread::sleep(POLL_INTERVAL),
        }
    }
}

/// Genesis-pinned Global finality over the live chain: the authenticated block at each cut
/// height, and the height of every external input on the authenticated prefix.
struct QualificationChain {
    verifier: SumeragiFinalityVerifier,
    network_id: NetworkId,
    chain_id: String,
    inputs: BTreeMap<HashOf<TransactionEntrypoint>, Vec<u64>>,
}

impl QualificationChain {
    /// Authenticate the network's signed genesis against its pins, as the prepared SDK flow
    /// does, and start the verifier there.
    fn new(network: &Network) -> Result<Self> {
        use sha2::Digest as _;
        let genesis = network.genesis().0;
        let wire = genesis.encode_wire()?;
        let mut roster = network
            .validators()
            .iter()
            .map(|peer| peer.id())
            .collect::<Vec<_>>();
        roster.sort();
        let pins = SignedGenesisPinsV1 {
            chain_id: network.chain_id().to_string(),
            network_id: network.network_id(),
            genesis_hash: genesis.hash(),
            signed_genesis_sha256: sha2::Sha256::digest(&wire).into(),
            genesis_public_key: iroha_test_samples::SAMPLE_GENESIS_ACCOUNT_KEYPAIR
                .public_key()
                .clone(),
            roster,
            mode: ConsensusMode::Npos,
        };
        let authenticated = authenticate_signed_genesis_v1(&wire, &pins)?;
        let verifier = SumeragiFinalityVerifier::new(
            authenticated.block(),
            &pins.chain_id,
            authenticated.validators().to_vec(),
        )?;
        Ok(Self {
            verifier,
            network_id: pins.network_id,
            chain_id: pins.chain_id,
            inputs: BTreeMap::new(),
        })
    }

    /// Authenticate every block through `height`, recording each block's external inputs.
    /// Returns the block at `height` when this call authenticated it.
    fn advance(
        &mut self,
        reader: &SdkClient,
        height: u64,
    ) -> Result<Option<VerifiedSumeragiBlock>> {
        let first = self
            .verifier
            .authenticated_height()
            .unwrap_or(0)
            .saturating_add(1);
        let mut last = None;
        for current in first..=height {
            let block = self.verifier.verify(&finality_proof(reader, current)?)?;
            ensure!(
                block.height() == current,
                "a finality proof answered another height"
            );
            for input in block.block().network_input_hashes() {
                self.inputs.entry(input).or_default().push(current);
            }
            last = Some(block);
        }
        Ok(last)
    }

    /// The authenticated Global block at `height`.
    fn block_at(&mut self, reader: &SdkClient, height: u64) -> Result<VerifiedSumeragiBlock> {
        ensure!(height > 1, "a cut needs a height after genesis");
        let block = match self.advance(reader, height)? {
            Some(block) => block,
            None => self
                .verifier
                .verify_retained_decision(&finality_proof(reader, height)?)?,
        };
        ensure!(
            block.height() == height,
            "the authenticated block is at another height"
        );
        block.verify_global_scope(self.network_id, &self.chain_id)?;
        Ok(block)
    }

    /// The one authenticated height whose block carries `input`, authenticating through `tip`.
    fn input_height(
        &mut self,
        reader: &SdkClient,
        tip: u64,
        input: HashOf<TransactionEntrypoint>,
    ) -> Result<u64> {
        self.advance(reader, tip)?;
        match self.inputs.get(&input).map(Vec::as_slice) {
            Some([height]) => Ok(*height),
            _ => Err(eyre!(
                "a submitted transaction is not on the authenticated prefix exactly once"
            )),
        }
    }
}

// The SDK honors a gateway Retry-After on an exact context read only with
// an explicit deadline. Bound all attempts together, including their sleeps.
fn context_read_budget(request_timeout: Duration) -> Duration {
    if request_timeout.is_zero() {
        iroha::config::DEFAULT_TORII_REQUEST_TIMEOUT
    } else {
        request_timeout
    }
    .min(FINALITY_TIMEOUT)
}

#[test]
fn context_read_respects_request_and_finality_limits() {
    let short = Duration::from_millis(200);
    assert_eq!(context_read_budget(short), short);
    assert_eq!(context_read_budget(Duration::MAX), FINALITY_TIMEOUT);
    assert_eq!(
        context_read_budget(Duration::ZERO),
        iroha::config::DEFAULT_TORII_REQUEST_TIMEOUT.min(FINALITY_TIMEOUT)
    );
}

/// A1's context at the committed tip, verified against the authenticated block at that height.
/// The context route serves only the current height, so the tip must not move meanwhile.
fn read_cut(
    case: &LiveCase<'_>,
    chain: &mut QualificationChain,
    key: PrivateSettlementPoolKeyV1,
) -> Result<(QualificationCutEvidenceV1, VerifiedSumeragiBlock)> {
    // Keep a single absolute budget for this cut. The SDK can honor a transient
    // gateway Retry-After only with an explicit deadline. It reuses the exact
    // signed selector and height, never a newer tip or a different pool.
    let deadline =
        Instant::now() + context_read_budget(case.sponsor.client().torii_request_timeout());
    let height = committed_height(case.sponsor)?;
    let block = chain.block_at(case.sponsor.client(), height)?;
    let request = PrivateSettlementContextRequestV1 { pools: vec![key] };
    let reader = case.sponsor.client().with_request_deadline(deadline);
    let contexts = case
        .runtime
        .block_on(reader.get_private_settlement_context_async(
            NonZeroU64::new(height).ok_or_else(|| eyre!("a cut needs a positive height"))?,
            request.clone(),
        ))?;
    contexts.verify(
        chain.network_id,
        native_world_schema_family_v1().as_slice(),
        &request,
        &block,
    )?;
    ensure!(
        committed_height(case.sponsor)? == height,
        "the committed tip moved while its cut was read"
    );
    Ok((
        QualificationCutEvidenceV1 {
            contexts,
            height,
            block_hash: Hash::from(block.header().hash()),
        },
        block,
    ))
}

/// The converged state baseline of one settlement, taken before its client work begins, as the
/// happy day does.
fn settlement_baseline(case: &LiveCase<'_>, label: &str) -> Result<FaultStateSnapshotV1> {
    let before = wait_for_converged_fault_state_snapshot(case.network, &format!("{label}-before"))?;
    ensure!(
        before.validators.len() == qualification_shape()?.process_count(),
        "the settlement baseline omitted a global or participant validator"
    );
    Ok(before)
}

/// Settle one prepared warm operation from `before`, approving every leg in-harness with its
/// governed auditor, and retain what the receipt records.
fn settle_and_retain(
    case: &LiveCase<'_>,
    before: &FaultStateSnapshotV1,
    operation: &N3SdkFlow,
    auditors: &[GovernedLeg],
    label: &str,
) -> Result<QualificationSettlementEvidenceV1> {
    let N3SdkFlow::Prepared { materials, .. } = operation else {
        return Err(eyre!(
            "qualification settlements use the warm prepared flow"
        ));
    };
    ensure!(
        auditors.len() == LEG_COUNT
            && case.committees.len() == LEG_COUNT
            && materials.len() == LEG_COUNT,
        "a qualification settlement has exactly three legs"
    );
    operation.interrupt_after(case.runtime, 0)?;
    let certificates = operation.round::<Vec<PrivateSettlementSidecarAvailabilityV1>>(0)?;
    let manifest = operation.availability_manifest()?;
    let sidecars = operation.original_sidecar_digests()?;
    let capsules = operation.original_capsule_digests()?;
    ensure!(
        certificates.len() == LEG_COUNT
            && sidecars.len() == LEG_COUNT
            && capsules.len() == LEG_COUNT
            && manifest.legs.len() == LEG_COUNT,
        "the availability round did not cover every leg"
    );
    operation.await_independent_audit(case.runtime)?;
    let client = case.sponsor.client();
    let mut legs = Vec::with_capacity(LEG_COUNT);
    let mut leg_checks = Vec::with_capacity(LEG_COUNT);
    for (position, ((auditor, committee), material)) in auditors
        .iter()
        .zip(case.committees)
        .zip(materials)
        .enumerate()
    {
        let payload_digest = manifest.legs[position].payload_digest;
        let signer = BorrowedKeyPairIdentityRequestSignerV1::new(&auditor.auditor_signing);
        let request = CapsuleRequest {
            audit_policy: auditor.policy.clone(),
        };
        let view = client.private_settlement_auditor_capsule_quorum_for_authority_v1(
            &committee.endpoints,
            &committee.authority,
            payload_digest,
            &request,
            &signer,
        )?;
        ensure!(
            view.lifecycle == Lifecycle::Collecting
                && view.manifest == manifest
                && view.audit_policy == auditor.policy
                && view.committee_authority == committee.authority
                && view.availability == certificates[position],
            "authenticated auditor view replaced original prepared material or availability"
        );
        operation.require_original_sidecar(
            position,
            &view.audit_policy,
            &view.committee_authority,
            &view.statement,
            &view.delta,
            &view.audit_capsule,
        )?;
        let sidecar = PrivateSettlementAuditorSidecarViewV1 {
            manifest: view.manifest.clone(),
            policy: view.audit_policy.clone(),
            authority: view.committee_authority.clone(),
            statement: view.statement.clone(),
            delta: view.delta.clone(),
            audit_capsule: view.audit_capsule.clone(),
            availability: view.availability.clone(),
            lifecycle: PrivateSettlementSidecarLifecycleV1::Collecting,
        };
        let approval = approve_private_settlement_leg_v1(
            &sidecar,
            &auditor.governance,
            view.authoritative_height,
            &governed_auditor_id(&auditor.policy, auditor.auditor_signing.public_key())?,
            auditor.auditor_encryption.secret(),
            &auditor.auditor_signing,
            &approve_all_audit_material,
        )?;
        let acknowledgement = client
            .submit_private_settlement_audit_approval_quorum_for_authority_v1(
                &committee.endpoints,
                &committee.authority,
                payload_digest,
                &signer,
                &ApprovalRequest {
                    audit_policy: auditor.policy.clone(),
                    approval: approval.clone(),
                },
            )?;
        ensure!(
            acknowledgement.lifecycle == Lifecycle::Audited,
            "the approval quorum was not durable"
        );
        let leg = QualificationLegEvidenceV1 {
            policy: auditor.policy.clone(),
            availability: certificates[position].clone(),
            view,
            approval,
            acknowledgement,
            original_sidecar_digest: sidecars[position],
            original_capsule_digest: capsules[position],
            capsule_norito_bytes: canonical_len(&material.audit_capsule)
                .ok_or_else(|| eyre!("the producer's capsule does not encode"))?,
            proof_bytes: u64::try_from(material.proof.len())?,
        };
        leg_checks.push(verify_leg_in_harness(
            &manifest,
            position,
            &committee.authority,
            &sidecar.availability,
            &leg,
        )?);
        legs.push(leg);
    }
    operation.interrupt_after(case.runtime, 1)?;
    let barrier = operation.barrier(manifest.clone(), case.committees)?;
    operation.interrupt_after(case.runtime, 2)?;
    // Sponsor Applied is local: wait for the exact replicated registration map before the
    // one-shot Commit vote collection, as the happy day does.
    wait_for_smoke_prepare_registration(case.network, before, LEG_COUNT)?;
    operation.interrupt_after(case.runtime, 3)?;
    let verified = operation.finish(case.runtime, case.sponsor, &barrier)?;
    let receipt = wait_for_identical_receipt(case.network, manifest.bundle_id)?;
    let after =
        wait_for_converged_fault_state_snapshot(case.network, &format!("{label}-finalized"))?;
    ensure_fault_state_finalized_once(before, &after, LEG_COUNT)?;
    let authorities = case
        .committees
        .iter()
        .map(|committee| committee.authority.clone())
        .collect::<Vec<_>>();
    let checks = QualificationSettlementChecksV1 {
        prepare_barrier: verify_prepare_barrier_in_harness(&manifest, &authorities, &barrier)?,
        receipt: verify_receipt_in_harness(&verified, &receipt)?,
    };
    Ok(QualificationSettlementEvidenceV1 {
        manifest,
        authorities,
        barrier,
        receipt,
        legs,
        leg_checks,
        checks,
    })
}

/// Prove `governed` through the happy day's warm flow at `height`, then settle it.
fn settle_governed(
    case: &LiveCase<'_>,
    governed: Vec<GovernedLeg>,
    height: u64,
    expiry_height: u64,
    label: &str,
) -> Result<QualificationSettlementEvidenceV1> {
    let intent = atomic_private_settlement_onecall::intent(
        case.network.network_id(),
        height,
        expiry_height,
        &governed,
    )?;
    let before = settlement_baseline(case, label)?;
    // The original auditor owners; their hybrid keys cannot be regenerated.
    let auditors = governed.clone();
    let operation = N3SdkFlow::new(
        false,
        case.network,
        case.sponsor,
        governed,
        case.committees,
        &intent,
    )?;
    settle_and_retain(case, &before, &operation, &auditors, label)
}

/// A1's revision-2 policy and auditor keys, made once for every rotation attempt.
struct RotatedAuditor {
    policy: PrivateSettlementAuditPolicyV1,
    signing: KeyPair,
    encryption: HybridKeyPair,
}

/// The stable identity of the auditor whose signing key is `signing_key` in `policy`.
///
/// Approvals and wrapped DEKs name an auditor by this governed id. A key rotation keeps it
/// (APS-T09: a successor-policy read requires the same stable auditor identity in the
/// historical policy and its wrapped-DEK set), so it is never derived from a signing key.
fn governed_auditor_id(
    policy: &PrivateSettlementAuditPolicyV1,
    signing_key: &PublicKey,
) -> Result<AccountId> {
    policy
        .body
        .auditors
        .iter()
        .find(|auditor| &auditor.signing_key == signing_key)
        .map(|auditor| auditor.auditor_id.clone())
        .ok_or_else(|| eyre!("the signing key is not an auditor of the governed policy"))
}

/// Revision 2 of `original`'s policy: the same policy id and the same stable auditor identity,
/// the next key epoch, class KiB64 and fresh signing and encryption keys for that auditor,
/// active from `activation_height` until `retirement_height`.
fn rotated_auditor(
    original: &GovernedLeg,
    activation_height: u64,
    retirement_height: u64,
) -> Result<RotatedAuditor> {
    let auditor_id = governed_auditor_id(&original.policy, original.auditor_signing.public_key())?;
    let signing = signing_key(ROTATED_AUDITOR_SEED);
    let mut rng = iroha_crypto::rng_from_seed_slice(&bytes(ROTATED_ENCRYPTION_SEED));
    let encryption = HybridKeyPair::generate(&mut rng)?;
    let body = &original.policy.body;
    let policy = PrivateSettlementAuditPolicyV1::new(PrivateSettlementAuditPolicyBodyV1 {
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        dataspace_id: body.dataspace_id,
        policy_id: body.policy_id,
        revision: body
            .revision
            .checked_add(1)
            .ok_or_else(|| eyre!("policy revision overflow"))?,
        key_epoch: body
            .key_epoch
            .checked_add(1)
            .ok_or_else(|| eyre!("policy key epoch overflow"))?,
        activation_height,
        retirement_height: Some(retirement_height),
        min_approvals: body.min_approvals,
        capsule_padding: PrivateSettlementCapsulePaddingV1::KiB64,
        auditors: vec![PrivateSettlementAuditorV1 {
            auditor_id,
            signing_key: signing.public_key().clone(),
            encryption_key: PrivateSettlementHybridPublicKeyV1::from_hybrid(encryption.public()),
        }],
    })?;
    Ok(RotatedAuditor {
        policy,
        signing,
        encryption,
    })
}

/// A1 under `auditor`'s policy from `activation_height`: the same route, pool, asset and salt
/// as `original`, at governance revision 2.
fn rotated_governed_leg(
    original: &GovernedLeg,
    auditor: &RotatedAuditor,
    activation_height: u64,
    retirement_height: u64,
) -> Result<GovernedLeg> {
    let body = &original.governance.body;
    let governance = PrivateSettlementPoolGovernanceV1::from_restricted_mapping(
        original.route,
        body.pool_id,
        body.asset_definition_id.clone(),
        body.asset_binding_salt,
        &auditor.policy,
        PrivateSettlementPoolGovernanceLifecycleV1 {
            governance_revision: ROTATED_GOVERNANCE_REVISION,
            activation_height,
            retirement_height: Some(retirement_height),
        },
    )?;
    Ok(GovernedLeg {
        route: original.route,
        policy: auditor.policy.clone(),
        governance,
        auditor_signing: auditor.signing.clone(),
        auditor_encryption: auditor.encryption.clone(),
    })
}

/// Rotate A1 to `auditor`'s revision, each attempt targeting the block after the committed
/// tip, and record every attempt with the authenticated height that applied or refused it.
fn rotate_a1(
    case: &LiveCase<'_>,
    chain: &mut QualificationChain,
    original: &GovernedLeg,
    auditor: &RotatedAuditor,
    retirement_height: u64,
) -> Result<(GovernedLeg, Vec<QualificationRotationAttemptV1>)> {
    let mut attempts = Vec::with_capacity(ROTATION_MAX_ATTEMPTS);
    while attempts.len() < ROTATION_MAX_ATTEMPTS {
        let target = committed_height(case.sponsor)?
            .checked_add(1)
            .ok_or_else(|| eyre!("rotation target height overflow"))?;
        let rotated = rotated_governed_leg(original, auditor, target, retirement_height)?;
        let transaction = sponsor_transaction(
            case.sponsor,
            RotatePrivateSettlementPoolPolicyV1::from_restricted(
                original.governance.governance_digest,
                &rotated.governance,
            )?,
        )?;
        let outcome = case.sponsor.submit_transaction_and_wait(&transaction);
        let tip = committed_height(case.sponsor)?;
        let executed_height =
            chain.input_height(case.sponsor.client(), tip, transaction.hash_as_entrypoint())?;
        match outcome {
            Ok(_) => {
                ensure!(
                    executed_height == target,
                    "the rotation applied at {executed_height}, away from its target {target}"
                );
                attempts.push(QualificationRotationAttemptV1 {
                    target_height: target,
                    executed_height,
                    outcome: ROTATION_APPLIED.to_owned(),
                    message: String::new(),
                });
                return Ok((rotated, attempts));
            }
            Err(error) => {
                let message = rotation_rejection_message(&error)?;
                ensure!(
                    executed_height != target && message == ROTATION_REJECTION_MESSAGE,
                    "the rotation was refused at {executed_height} for target {target}: {message}"
                );
                attempts.push(QualificationRotationAttemptV1 {
                    target_height: target,
                    executed_height,
                    outcome: ROTATION_REJECTED.to_owned(),
                    message,
                });
            }
        }
    }
    Err(eyre!(
        "the rotation did not apply within {ROTATION_MAX_ATTEMPTS} attempts"
    ))
}

/// Read settlement 0's A1 sidecar after the rotation: at every endpoint and by quorum under
/// revision 2's access policy and signer, each paired with the same call under revision 1's;
/// then open the capsule with revision 1's decryption key and try revision 2's.
///
/// Each Torii authorizes against its own committed height, so the read starts only once every
/// endpoint it uses has committed `rotation_height`, the rotation's inclusion height. Only
/// heights are polled; a capsule fetch is never retried, so a refusal is always reported.
fn historical_read(
    case: &LiveCase<'_>,
    first: &QualificationSettlementEvidenceV1,
    original: &GovernedLeg,
    rotated: &GovernedLeg,
    rotation_height: u64,
) -> Result<QualificationHistoricalEvidenceV1> {
    let position = usize::from(ROTATED_ORDINAL);
    let committee = &case.committees[position];
    wait_for_endpoint_heights(case.network, &committee.endpoints, rotation_height)?;
    let payload_digest = first.manifest.legs[position].payload_digest;
    let current_signer = BorrowedKeyPairIdentityRequestSignerV1::new(&rotated.auditor_signing);
    let stale_signer = BorrowedKeyPairIdentityRequestSignerV1::new(&original.auditor_signing);
    let current = CapsuleRequest {
        audit_policy: rotated.policy.clone(),
    };
    let stale = CapsuleRequest {
        audit_policy: original.policy.clone(),
    };
    let client = case.sponsor.client();
    let mut endpoint_views = Vec::with_capacity(committee.endpoints.len());
    let mut stale_refusals = Vec::with_capacity(committee.endpoints.len());
    for (endpoint, url) in committee.endpoints.iter().enumerate() {
        endpoint_views.push(client.private_settlement_auditor_capsule_from_v1(
            url,
            payload_digest,
            &current,
            &current_signer,
        )?);
        let refusal = match client.private_settlement_auditor_capsule_from_v1(
            url,
            payload_digest,
            &stale,
            &stale_signer,
        ) {
            Ok(_) => {
                return Err(eyre!(
                    "endpoint {endpoint} served the historical sidecar to revision 1's credentials"
                ));
            }
            Err(error) => endpoint_refusal(u8::try_from(endpoint)?, error.to_string()),
        };
        ensure!(
            refusal_is_stale_unavailable(&refusal, endpoint),
            "endpoint {endpoint} refused revision 1's credentials otherwise: {}",
            refusal.error_text
        );
        stale_refusals.push(refusal);
    }
    let view = client.private_settlement_auditor_capsule_quorum_for_authority_v1(
        &committee.endpoints,
        &committee.authority,
        payload_digest,
        &current,
        &current_signer,
    )?;
    let quorum_with_stale_policy_refused = client
        .private_settlement_auditor_capsule_quorum_for_authority_v1(
            &committee.endpoints,
            &committee.authority,
            payload_digest,
            &stale,
            &stale_signer,
        )
        .is_err();
    // The plaintext is dropped (and zeroized) at once; only the outcomes are kept.
    let original_auditor =
        governed_auditor_id(&original.policy, original.auditor_signing.public_key())?;
    let capsule_opened = open_private_settlement_audit_capsule_v1(
        &view.audit_capsule,
        &view.audit_policy,
        &original_auditor,
        original.auditor_encryption.secret(),
    )
    .is_ok();
    let current_revision_decryption_refused = open_private_settlement_audit_capsule_v1(
        &view.audit_capsule,
        &view.audit_policy,
        &original_auditor,
        rotated.auditor_encryption.secret(),
    )
    .is_err();
    Ok(QualificationHistoricalEvidenceV1 {
        view,
        endpoint_views,
        stale_refusals,
        quorum_with_stale_policy_refused,
        access_signing_key: rotated.auditor_signing.public_key().clone(),
        capsule_opened,
        current_revision_decryption_refused,
    })
}

/// A revision-1 KiB16 leg on a fresh pool at `ordinal`, disjoint from every A pool, active from
/// `activation_height` through `expiry_height`.
fn fresh_governed_leg(
    route: PrivateSettlementRouteV1,
    ordinal: usize,
    activation_height: u64,
    expiry_height: u64,
) -> Result<GovernedLeg> {
    let seed = u8::try_from(ordinal)?
        .checked_add(FRESH_POOL_SEED_OFFSET)
        .ok_or_else(|| eyre!("fresh pool seed overflow"))?;
    let retirement_height = expiry_height
        .checked_add(1)
        .ok_or_else(|| eyre!("fresh pool retirement overflow"))?;
    let auditor_signing = signing_key(0x30 + seed);
    let mut rng = iroha_crypto::rng_from_seed_slice(&bytes(0x40 + seed));
    let auditor_encryption = HybridKeyPair::generate(&mut rng)?;
    let policy = PrivateSettlementAuditPolicyV1::new(PrivateSettlementAuditPolicyBodyV1 {
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        dataspace_id: route.dataspace_id,
        policy_id: hash(0x50 + seed),
        revision: 1,
        key_epoch: 1,
        activation_height,
        retirement_height: Some(retirement_height),
        min_approvals: 1,
        capsule_padding: PrivateSettlementCapsulePaddingV1::KiB16,
        auditors: vec![PrivateSettlementAuditorV1 {
            auditor_id: AccountId::new(auditor_signing.public_key().clone()),
            signing_key: auditor_signing.public_key().clone(),
            encryption_key: PrivateSettlementHybridPublicKeyV1::from_hybrid(
                auditor_encryption.public(),
            ),
        }],
    })?;
    let governance = PrivateSettlementPoolGovernanceV1::from_restricted_mapping(
        route,
        PrivacyPoolIdV1::new(bytes(0x60 + seed)),
        cbdc_asset_definition_id(ordinal),
        bytes(0x70 + seed),
        &policy,
        PrivateSettlementPoolGovernanceLifecycleV1 {
            governance_revision: 1,
            activation_height,
            retirement_height: Some(retirement_height),
        },
    )?;
    Ok(GovernedLeg {
        route,
        policy,
        governance,
        auditor_signing,
        auditor_encryption,
    })
}

/// The activation of `leg`'s pool, funded as `prepare_leg` expects for `ordinal`.
fn fresh_pool_activation(
    network_id: NetworkId,
    leg: &GovernedLeg,
    ordinal: usize,
) -> Result<ActivatePrivateSettlementPoolV1> {
    let funding = private_settlement_funding(
        network_id,
        &leg.governance,
        ordinal,
        &default_private_settlement_leg_data(ordinal),
    )?;
    Ok(ActivatePrivateSettlementPoolV1::from_restricted(
        &leg.governance,
        funding.activation_commitments().to_vec(),
    )?)
}

/// Digest of the proof-managed note tree's empty leaf.
fn note_tree_empty_leaf() -> [u8; 32] {
    use sha2::Digest as _;
    sha2::Sha256::digest(b"iroha.privacy.proof-managed-note-tree.empty-leaf.v1").into()
}

/// Leaf digest of one commitment in a pool's proof-managed note tree.
fn note_tree_leaf(
    namespace: PrivacyRuntimeNamespaceV1,
    commitment: PrivacyCommitmentV1,
) -> Result<[u8; 32]> {
    use sha2::Digest as _;
    let encoded = namespace.canonical_wire_bytes_v1()?;
    let mut hasher = sha2::Sha256::new();
    hasher.update(b"iroha.privacy.proof-managed-note-tree.leaf.v1");
    hasher.update(u64::try_from(encoded.len())?.to_be_bytes());
    hasher.update(&encoded);
    hasher.update(commitment.as_bytes());
    Ok(hasher.finalize().into())
}

/// Digest of one interior node of the proof-managed note tree.
fn note_tree_node(level: u8, left: &[u8; 32], right: &[u8; 32]) -> [u8; 32] {
    use sha2::Digest as _;
    let mut hasher = sha2::Sha256::new();
    hasher.update(b"iroha.privacy.proof-managed-note-tree.node.v1");
    hasher.update([level]);
    hasher.update(left);
    hasher.update(right);
    hasher.finalize().into()
}

/// Root of the tree of `commitments` and the authentication path of `position`, built
/// test-locally from the accumulator's leaf, node and empty-leaf rules.
fn note_tree_path(
    namespace: PrivacyRuntimeNamespaceV1,
    commitments: &[PrivacyCommitmentV1],
    position: usize,
) -> Result<([u8; 32], [[u8; 32]; PRIVATE_NOTE_TREE_DEPTH_V1])> {
    ensure!(
        position < commitments.len(),
        "the path position is outside the tree"
    );
    let mut nodes = commitments
        .iter()
        .map(|commitment| note_tree_leaf(namespace, *commitment))
        .collect::<Result<Vec<_>>>()?;
    let mut empty = note_tree_empty_leaf();
    let mut index = position;
    let mut path = [[0; 32]; PRIVATE_NOTE_TREE_DEPTH_V1];
    for (level, sibling) in path.iter_mut().enumerate() {
        let level = u8::try_from(level)?;
        *sibling = nodes.get(index ^ 1).copied().unwrap_or(empty);
        nodes = nodes
            .chunks(2)
            .map(|pair| note_tree_node(level, &pair[0], pair.get(1).unwrap_or(&empty)))
            .collect();
        empty = note_tree_node(level, &empty, &empty);
        index >>= 1;
    }
    match nodes.as_slice() {
        [root] if index == 0 => Ok((*root, path)),
        _ => Err(eyre!("the tree exceeds its fixed depth")),
    }
}

/// The root that `path` proves for `commitment` at `position`.
fn note_tree_root_from_path(
    namespace: PrivacyRuntimeNamespaceV1,
    commitment: PrivacyCommitmentV1,
    position: u32,
    path: &[[u8; 32]; PRIVATE_NOTE_TREE_DEPTH_V1],
) -> Result<[u8; 32]> {
    let mut node = note_tree_leaf(namespace, commitment)?;
    let mut index = position;
    for (level, sibling) in path.iter().enumerate() {
        let level = u8::try_from(level)?;
        node = if index & 1 == 0 {
            note_tree_node(level, &node, sibling)
        } else {
            note_tree_node(level, sibling, &node)
        };
        index >>= 1;
    }
    Ok(node)
}

/// The reserve's leaf position and authentication path in A1's tree after settlement 0: the
/// activation's sorted origin, then settlement 0's A1 outputs in statement order.
fn continuation_reserve_path(
    namespace: PrivacyRuntimeNamespaceV1,
    origin: &[PrivacyCommitmentV1],
    reserve: PrivacyCommitmentV1,
    appended: &[PrivacyCommitmentV1],
) -> Result<(u32, [[u8; 32]; PRIVATE_NOTE_TREE_DEPTH_V1])> {
    let index = origin
        .iter()
        .position(|commitment| *commitment == reserve)
        .ok_or_else(|| eyre!("the reserve is not an origin commitment"))?;
    let leaves = origin.iter().chain(appended).copied().collect::<Vec<_>>();
    let (_, path) = note_tree_path(namespace, &leaves, index)?;
    Ok((u32::try_from(index)?, path))
}

/// Settlement 1's authorized A1 leg: the origin reserve as its active input, a fresh
/// bundle-bound virtual dummy as the other, and the reserve's whole value paid to the
/// recipient with an inactive change and an inactive reimbursement output.
///
/// The reserve opening is rebuilt from revision 1's funding material, which keyed the note at
/// activation, and must be the leaf `reserve_path` proves under `cut_root`; everything else is
/// keyed by settlement 1's bundle and revision 2.
fn continuation_wallet_leg(
    intent: &PrivateSettlementProofIntentV1,
    rotated: &GovernedLeg,
    original: &PrivateSettlementPoolGovernanceV1,
    reserve_position: u32,
    reserve_path: &[[u8; 32]; PRIVATE_NOTE_TREE_DEPTH_V1],
    cut_root: PrivacyRootV1,
) -> Result<AtomicPrivateSettlementAuthorizedWalletLegV1> {
    let ordinal = usize::from(ROTATED_ORDINAL);
    let governance = &rotated.governance;
    ensure!(
        governance.body.pool_id == original.body.pool_id,
        "the continuation spends another pool's reserve"
    );
    let data = PrivateSettlementLegPrivateData {
        amount: RESERVE_VALUE,
        ..default_private_settlement_leg_data(ordinal)
    };
    let funding =
        |field| private_settlement_funding_material(intent.network_id, original, ordinal, 1, field);
    let material = |index, purpose: &[u8]| {
        private_settlement_leg_private_material_for_bundle(
            intent.bundle_id,
            governance,
            ordinal,
            index,
            purpose,
        )
    };
    let note = |purpose: &[u8], index: usize, active, value, spending_authority| {
        let field = |offset| material(index * 6 + offset, purpose);
        PrivateSettlementAuditNoteOpeningV1 {
            active,
            // Private construction state; the canonical owner replaces the commitment.
            commitment: PrivacyCommitmentV1::new([0; 32]),
            value,
            spending_authority,
            rho: field(2),
            blinding: field(3),
            memo_digest: field(4),
            dummy_domain: (!active).then(|| Hash::prehashed(field(5))),
        }
    };
    let reserve_secret = funding(0);
    let mut reserve = PrivateSettlementAuditNoteOpeningV1 {
        active: true,
        commitment: PrivacyCommitmentV1::new([0; 32]),
        value: RESERVE_VALUE,
        spending_authority: derive_note_authority_v1(&reserve_secret)?,
        rho: funding(1),
        blinding: funding(2),
        memo_digest: funding(3),
        dummy_domain: None,
    };
    prepare_atomic_private_settlement_funding_note_v1(&mut reserve)?;
    let reserve_commitment = reserve.commitment;
    ensure!(
        PrivacyRootV1::new(note_tree_root_from_path(
            pool_namespace(original.body.pool_id)?,
            reserve_commitment,
            reserve_position,
            reserve_path,
        )?) == cut_root,
        "the rebuilt reserve is not the leaf its path proves under the cut root"
    );
    let dummy_secret = material(1, b"input-spending-secret");
    let spending_secrets = [reserve_secret, dummy_secret];
    let mut input_openings = vec![
        reserve,
        note(
            b"input-note",
            1,
            false,
            0,
            derive_note_authority_v1(&dummy_secret)?,
        ),
    ];
    let nullifiers = prepare_atomic_private_settlement_authorization_inputs_v1(
        intent,
        ROTATED_ORDINAL,
        &mut input_openings,
        &spending_secrets,
    )?;
    ensure!(
        input_openings[0].commitment == reserve_commitment,
        "preparation replaced the funded reserve"
    );
    let payer = AccountId::new(data.payer.public_key().clone());
    let recipient = AccountId::new(data.recipient.public_key().clone());
    let payer_body = PrivateSettlementAuditPayerAuthorizationBodyV1::from_openings(
        intent.network_id,
        intent.bundle_id,
        ROTATED_ORDINAL,
        governance.body.route,
        &payer,
        intent.expiry_height,
        &input_openings,
        &nullifiers,
    )?;
    let payer_authorization = PrivateSettlementAuditPayerAuthorizationV1::new(
        payer_body.clone(),
        vec![PrivateSettlementAuditPayerSignatureV1::new(
            data.payer.public_key().clone(),
            SignatureOf::try_new(data.payer.private_key(), &payer_body)?,
        )],
        None,
    );
    ensure!(
        intent.reimbursement_leg_ordinal != ROTATED_ORDINAL,
        "A1 is not the reimbursement leg"
    );
    let mut outputs = Vec::with_capacity(3);
    for (index, (signer, active, amount, role)) in [
        (
            &data.recipient,
            true,
            RESERVE_VALUE,
            PrivateSettlementAuditOutputRoleV1::SettlementRecipient,
        ),
        (
            &data.payer,
            false,
            0,
            PrivateSettlementAuditOutputRoleV1::PayerChange,
        ),
        (
            &*ALICE_KEYPAIR,
            false,
            0,
            PrivateSettlementAuditOutputRoleV1::SponsorReimbursement,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let opening = note(
            b"output-note",
            index,
            active,
            amount,
            derive_note_authority_v1(&material(index, b"output-spending-secret"))?,
        );
        let view = ivm_private_hybrid_recipient_public_key_v1(&hybrid_view_secret(
            material(index, b"output-view-secret"),
            material(index, b"output-view-kem-seed"),
        ))?;
        let body = PrivateSettlementAuditViewKeyAuthorizationBodyV1::from_output(
            intent.network_id,
            intent.bundle_id,
            ROTATED_ORDINAL,
            governance.body.route,
            intent.expiry_height,
            &recipient,
            &payer,
            intent.sponsor(),
            index,
            view.clone(),
            &opening,
        )?;
        outputs.push(PrivateSettlementAuditOutputV1 {
            role,
            recipient_view_key: view,
            view_key_authorization: PrivateSettlementAuditViewKeyAuthorizationV1::new(
                body.clone(),
                vec![PrivateSettlementAuditViewKeySignatureV1::new(
                    signer.public_key().clone(),
                    SignatureOf::try_new(signer.private_key(), &body)?,
                )],
                None,
            ),
            encryption_opening: PrivateSettlementAuditEncryptionOpeningV1 {
                ephemeral_secret: material(index, b"output-ephemeral-secret"),
                ml_kem_seed: material(index, b"output-ml-kem-seed"),
            },
            note: opening,
        });
    }
    let plaintext = PrivateSettlementAuditPlaintextV1 {
        account_batch: None,
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        network_id: intent.network_id,
        bundle_id: intent.bundle_id,
        leg_ordinal: ROTATED_ORDINAL,
        route: governance.body.route,
        pool_id: governance.body.pool_id,
        payer,
        payer_authorization,
        recipient,
        sponsor: intent.sponsor().clone(),
        asset_definition_id: governance.body.asset_definition_id.clone(),
        asset_binding_salt: governance.body.asset_binding_salt,
        amount: RESERVE_VALUE,
        sponsor_reimbursement_amount: 0,
        fee_intent_digest: intent.fee_intent_digest,
        settlement_expiry_height: intent.expiry_height,
        reimbursement_terms_salt: private_settlement_reimbursement_terms_salt_for_terms(
            intent.network_id,
            intent.authority_context_height,
            intent.expiry_height,
            intent.fee_intent_digest,
            governance,
        ),
        memo: data.memo.clone(),
        policy_references: vec![governance.governance_digest],
        inputs: input_openings,
        outputs,
    };
    let inputs = [
        AtomicPrivateSettlementInputSecretV1::new(reserve_secret, reserve_position, reserve_path)?,
        AtomicPrivateSettlementInputSecretV1::new(
            dummy_secret,
            reserve_position ^ 1,
            &[DUMMY_PATH_SIBLING; PRIVATE_NOTE_TREE_DEPTH_V1],
        )?,
    ];
    Ok(AtomicPrivateSettlementAuthorizedWalletLegV1::new(
        plaintext, inputs,
    ))
}

/// Settlement 1 through the warm flow, and how its A1 input was supplied.
struct ContinuationOperation {
    operation: N3SdkFlow,
    reserve_position: u32,
    path_root_equals_current_root: bool,
}

/// Prepare settlement 1 at `cut`: A1 continues from the verified cut by spending its origin
/// reserve under revision 2; B0 and B2 bootstrap their fresh pools as settlement 0's legs did.
fn continuation_operation(
    case: &LiveCase<'_>,
    governed: &[GovernedLeg],
    cut: &QualificationCutEvidenceV1,
    block: &VerifiedSumeragiBlock,
    original: &GovernedLeg,
    first: &QualificationSettlementEvidenceV1,
    expiry_height: u64,
) -> Result<ContinuationOperation> {
    ensure!(
        governed.len() == LEG_COUNT && case.committees.len() == LEG_COUNT,
        "settlement 1 has exactly three legs"
    );
    let network_id = case.network.network_id();
    let position = usize::from(ROTATED_ORDINAL);
    let rotated = &governed[position];
    let intent =
        atomic_private_settlement_onecall::intent(network_id, cut.height, expiry_height, governed)?;
    let manifest = proof_manifest(network_id, cut.height, expiry_height, governed)?;
    ensure!(
        manifest.proof_intent() == intent,
        "the continuation manifest and intent projections differ"
    );
    let first_a1 = &first
        .receipt
        .legs
        .get(position)
        .ok_or_else(|| eyre!("settlement 0 has no A1 leg"))?
        .delta;
    ensure!(
        first_a1.leg_ordinal == ROTATED_ORDINAL
            && first_a1.pool_id == original.governance.body.pool_id,
        "settlement 0's receipt leg at A1's position is another pool's"
    );
    let funded = private_settlement_funding(
        network_id,
        &original.governance,
        position,
        &default_private_settlement_leg_data(position),
    )?;
    let namespace = pool_namespace(original.governance.body.pool_id)?;
    let reserve = funded.input_commitments[1];
    let (reserve_position, path) = continuation_reserve_path(
        namespace,
        &funded.activation_commitments(),
        reserve,
        &first_a1.output_commitments,
    )?;
    let key = PrivateSettlementPoolKeyV1 {
        route: rotated.route,
        pool_id: rotated.governance.body.pool_id,
    };
    let selected = cut
        .contexts
        .contexts
        .first()
        .ok_or_else(|| eyre!("the s1 cut selects no pool"))?
        .verify(
            network_id,
            native_world_schema_family_v1().as_slice(),
            key,
            block,
        )?;
    let path_root_equals_current_root = PrivacyRootV1::new(note_tree_root_from_path(
        namespace,
        reserve,
        reserve_position,
        &path,
    )?) == selected.pool_cut().pool().root;
    ensure!(
        path_root_equals_current_root,
        "the test-local reserve path does not prove the s1 cut's root"
    );
    selected.verify_intent(&intent, ROTATED_ORDINAL)?;
    let openings = selected.verify_openings(
        &rotated.governance,
        &rotated.policy,
        &rotated.governance.body.asset_definition_id,
        rotated.governance.body.asset_binding_salt,
        expiry_height,
    )?;
    let wallet = continuation_wallet_leg(
        &intent,
        rotated,
        &original.governance,
        reserve_position,
        &path,
        selected.pool_cut().pool().root,
    )?;
    // The native validation staging runs (intent binding, rederived nullifiers, every
    // signature), before the proof.
    inspect_atomic_private_settlement_authorized_leg_v1(&intent, ROTATED_ORDINAL, &wallet)?;
    let a1 = PreparedLeg {
        governed: rotated.clone(),
        prepared: prepare_atomic_private_settlement_leg_v1(
            &intent,
            ROTATED_ORDINAL,
            &openings,
            wallet,
        )?,
    };
    let b0 = prepare_leg(
        0,
        governed[0].clone(),
        &manifest,
        case.committees[0].authority.digest()?,
    )?;
    let b2 = prepare_leg(
        2,
        governed[2].clone(),
        &manifest,
        case.committees[2].authority.digest()?,
    )?;
    let materials = provisional_materials(manifest, &[b0, a1, b2], case.committees)?;
    let directory = tempfile::tempdir_in(case.network.env_dir())?.keep();
    PrivateDirectory::open_or_create(&directory)?;
    let flow = prepared_operation::PreparedSdkFlow::new(
        case.network,
        case.sponsor,
        &materials,
        case.committees
            .iter()
            .map(|committee| committee.endpoints.clone())
            .collect(),
        &directory.join("prepared-settlement"),
    )?;
    Ok(ContinuationOperation {
        operation: N3SdkFlow::Prepared { flow, materials },
        reserve_position,
        path_root_equals_current_root,
    })
}

/// Run one case on the happy day's stack size and print its one success line.
fn run_qualification_case(name: &str, case: fn() -> Result<String>) -> Result<()> {
    let handle = thread::Builder::new()
        .name(name.to_owned())
        .stack_size(TEST_STACK_BYTES)
        .spawn(case)?;
    let receipt_sha256 = match handle.join() {
        Ok(result) => result?,
        Err(panic) => std::panic::resume_unwind(panic),
    };
    println!("{}", receipt_line(&receipt_sha256)?);
    Ok(())
}

/// The mixed-class case: one settlement whose legs carry classes KiB16, KiB64 and KiB16.
fn run_mixed_class_case() -> Result<String> {
    let root = qualification_receipt_root()?;
    let (network, runtime, started_at) =
        start_qualification_network(MIXED_CLASS_NETWORK_SEED, MIXED_CLASS_TEST_FN)?;
    let result = (|| {
        let setup = setup_case(&network, &runtime, MIXED_CLASS_TEST_FN, started_at)?;
        let case = LiveCase {
            network: &network,
            runtime: &runtime,
            sponsor: &setup.sponsor,
            committees: &setup.committees,
        };
        let expiry_height = setup.activated_height + CASE_EXPIRY_BLOCKS;
        let governed = governed_legs_with_classes(
            &setup.routes,
            setup.activated_height,
            expiry_height,
            &MIXED_CLASSES,
        )?;
        let private_data = (0..LEG_COUNT)
            .map(default_private_settlement_leg_data)
            .collect::<Vec<_>>();
        let height = activate_governed_private_pools(
            &setup.sponsor,
            network.network_id(),
            &governed,
            &private_data,
            expiry_height,
        )?;
        let settlement = settle_governed(&case, governed, height, expiry_height, "mixed")?;
        write_qualification_receipt(
            &root,
            &setup.identity,
            &QualificationCaseEvidenceV1::MixedClass(&settlement),
        )
    })();
    runtime.block_on(network.shutdown());
    result
}

/// The rotation case: settlement 0 on A pools at revision 1, A1's rotation to revision 2 with
/// the historical read, then settlement 1 continuing A1 beside two fresh B pools.
fn run_rotation_case() -> Result<String> {
    let root = qualification_receipt_root()?;
    let (network, runtime, started_at) =
        start_qualification_network(ROTATION_NETWORK_SEED, ROTATION_TEST_FN)?;
    let result = (|| {
        let setup = setup_case(&network, &runtime, ROTATION_TEST_FN, started_at)?;
        let case = LiveCase {
            network: &network,
            runtime: &runtime,
            sponsor: &setup.sponsor,
            committees: &setup.committees,
        };
        let network_id = network.network_id();
        let mut chain = QualificationChain::new(&network)?;
        let expiry_height = setup.activated_height + CASE_EXPIRY_BLOCKS;
        let position = usize::from(ROTATED_ORDINAL);

        // Settlement 0 on the A pools, every leg revision 1 KiB16.
        let governed = governed_legs(&setup.routes, setup.activated_height, expiry_height)?;
        let private_data = (0..LEG_COUNT)
            .map(default_private_settlement_leg_data)
            .collect::<Vec<_>>();
        let activation =
            governed_pool_activation_instructions(network_id, &governed, &private_data)?
                .into_iter()
                .nth(position)
                .ok_or_else(|| eyre!("no A1 activation"))?;
        let first_height = activate_governed_private_pools(
            &setup.sponsor,
            network_id,
            &governed,
            &private_data,
            expiry_height,
        )?;
        let original = governed[position].clone();
        let key = PrivateSettlementPoolKeyV1 {
            route: original.route,
            pool_id: original.governance.body.pool_id,
        };
        let (s0_cut, _) = read_cut(&case, &mut chain, key)?;
        ensure!(
            s0_cut.height == first_height,
            "the s0 cut is not settlement 0's authority height"
        );
        let first = settle_governed(&case, governed, first_height, expiry_height, "s0")?;

        // A1 to revision 2, class KiB64, then the historical read of settlement 0's sidecar.
        let retirement_height = expiry_height + 1;
        let auditor = rotated_auditor(
            &original,
            committed_height(&setup.sponsor)?,
            retirement_height,
        )?;
        let (rotated, attempts) =
            rotate_a1(&case, &mut chain, &original, &auditor, retirement_height)?;
        let (rotated_cut, _) = read_cut(&case, &mut chain, key)?;
        // `rotate_a1` returns only after an attempt applied at its own target height.
        let rotation_height = attempts
            .last()
            .filter(|attempt| attempt.outcome == ROTATION_APPLIED)
            .map(|attempt| attempt.executed_height)
            .ok_or_else(|| eyre!("the rotation has no applied attempt"))?;
        let historical = historical_read(&case, &first, &original, &rotated, rotation_height)?;

        // Fresh B pools for legs 0 and 2, then settlement 1's cut.
        let fresh_height = committed_height(&setup.sponsor)?;
        let fresh = [0, 2]
            .into_iter()
            .map(|ordinal| {
                fresh_governed_leg(setup.routes[ordinal], ordinal, fresh_height, expiry_height)
            })
            .collect::<Result<Vec<_>>>()?;
        for (ordinal, leg) in [0, 2].into_iter().zip(&fresh) {
            submit_sponsor_instruction(
                &setup.sponsor,
                fresh_pool_activation(network_id, leg, ordinal)?,
            )?;
        }
        let (s1_cut, s1_block) = read_cut(&case, &mut chain, key)?;
        validate_pool_activation_context(&fresh, s1_cut.height, expiry_height)?;
        let [b0, b2]: [GovernedLeg; 2] = fresh
            .try_into()
            .map_err(|_| eyre!("exactly two fresh legs"))?;
        let second_governed = vec![b0, rotated, b2];
        let before = settlement_baseline(&case, "s1")?;
        let continuation = continuation_operation(
            &case,
            &second_governed,
            &s1_cut,
            &s1_block,
            &original,
            &first,
            expiry_height,
        )?;
        let second = settle_and_retain(
            &case,
            &before,
            &continuation.operation,
            &second_governed,
            "s1",
        )?;
        let (s1_final, _) = read_cut(&case, &mut chain, key)?;

        let pool_chain = QualificationPoolChainEvidenceV1 {
            activation,
            cuts: [s0_cut, rotated_cut, s1_cut, s1_final],
            second_input_leaf_position: continuation.reserve_position,
            path_root_equals_current_root: continuation.path_root_equals_current_root,
        };
        write_qualification_receipt(
            &root,
            &setup.identity,
            &QualificationCaseEvidenceV1::Rotation(QualificationRotationCaseEvidenceV1 {
                first: &first,
                second: &second,
                attempts: &attempts,
                historical: &historical,
                pool_chain: &pool_chain,
            }),
        )
    })();
    runtime.block_on(network.shutdown());
    result
}

#[test]
#[ignore = "release-only qualification: starts 16 real validators and settles mixed capsule classes; set APS_QUALIFICATION_RECEIPT_DIR and APS_QUALIFICATION_COMMIT"]
fn aps_qualification_mixed_class_settlement() -> Result<()> {
    run_qualification_case("aps-qualification-mixed-class", run_mixed_class_case)
}

#[test]
#[ignore = "release-only qualification: starts 16 real validators, settles twice across A1's policy rotation and reads the historical sidecar; set APS_QUALIFICATION_RECEIPT_DIR and APS_QUALIFICATION_COMMIT"]
fn aps_qualification_rotation_historical_read() -> Result<()> {
    run_qualification_case("aps-qualification-rotation", run_rotation_case)
}

// ---------------------------------------------------------------------------------------------
// Ignored offline checker and self-test (start no peers)
// ---------------------------------------------------------------------------------------------

#[test]
#[ignore = "qualification receipt check; set APS_QUALIFICATION_RECEIPT_DIR, APS_QUALIFICATION_RUN_RECORD and APS_QUALIFICATION_COMMIT"]
fn aps_qualification_receipt_check() -> Result<()> {
    let root = PathBuf::from(std::env::var(RECEIPT_DIR_ENV).wrap_err("missing receipt directory")?);
    let run_record =
        PathBuf::from(std::env::var(RUN_RECORD_ENV).wrap_err("missing run record path")?);
    let checker = checker_identity(CHECK_TEST_FN)?;
    let outcome = check_receipt_as(&checker, &root, &run_record);
    println!("{}", check_report_line(checker, &outcome)?);
    ensure!(
        outcome.passed(),
        "qualification receipt check failed: {}",
        describe_failures(&outcome.failures)
    );
    Ok(())
}

#[derive(norito::JsonSerialize)]
struct SelfTestReportV1 {
    receipt_sha256: Option<String>,
    checker: CheckerIdentityV1,
    result: String,
    rows: Vec<SelfTestRowV1>,
}

#[test]
#[ignore = "qualification receipt mutation self-test; also set APS_QUALIFICATION_OTHER_RECEIPT_DIR, and for a rotation receipt APS_QUALIFICATION_MIXED_RECEIPT_DIR"]
fn aps_qualification_receipt_mutation_self_test() -> Result<()> {
    let root = PathBuf::from(std::env::var(RECEIPT_DIR_ENV).wrap_err("missing receipt directory")?);
    let run_record =
        PathBuf::from(std::env::var(RUN_RECORD_ENV).wrap_err("missing run record path")?);
    let other_root = PathBuf::from(
        std::env::var(OTHER_RECEIPT_DIR_ENV).wrap_err("missing other receipt directory")?,
    );
    let mixed_root = std::env::var(MIXED_RECEIPT_DIR_ENV).ok().map(PathBuf::from);
    let checker = checker_identity(SELF_TEST_FN)?;
    let sources = MutationSources {
        other_run: Some(&other_root),
        broken_chain: Some(SettlementSource {
            root: &other_root,
            settlement: 1,
        }),
        fresh_pool: mixed_root.as_deref().map(|root| SettlementSource {
            root,
            settlement: 0,
        }),
    };
    let (all_refused, rows) = run_mutation_self_test(&root, &run_record, &checker, sources)?;
    let report = SelfTestReportV1 {
        receipt_sha256: Some(sha256_hex(&read_owner_only_file(
            &root.join(RECEIPT_FILE),
            MAX_INDEX_BYTES,
        )?)),
        checker,
        result: if all_refused { "pass" } else { "fail" }.to_owned(),
        rows,
    };
    println!(
        "APS_QUALIFICATION_SELF_TEST_V1 {}",
        String::from_utf8(canonical_harness_json_bytes(&report)?)?
    );
    ensure!(
        all_refused,
        "a mutated receipt copy was not refused with its exact code"
    );
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// In-memory fixture: consistent receipts with genuine committee, auditor and responder
// signatures over structural material, and a genuine A1 frontier chain. No proof, opening,
// network or authenticated World is involved; the fixture's context frames are structural.
// ---------------------------------------------------------------------------------------------

struct FixtureCommittee {
    authority: PrivateSettlementCommitteeAuthorityV1,
    keys: Vec<KeyPair>,
}

#[derive(Clone, Copy)]
struct FixtureHeights {
    authority_context: u64,
    expiry: u64,
    view: u64,
    acknowledgement: u64,
    finalized: u64,
}

const FIXTURE_FIRST: FixtureHeights = FixtureHeights {
    authority_context: 10,
    expiry: 100,
    view: 12,
    acknowledgement: 13,
    finalized: 20,
};
const FIXTURE_SECOND: FixtureHeights = FixtureHeights {
    authority_context: 40,
    expiry: 130,
    view: 42,
    acknowledgement: 43,
    finalized: 50,
};
const FIXTURE_ROTATION_HEIGHT: u64 = 31;
const FIXTURE_HISTORICAL_READ_HEIGHT: u64 = 55;
const FIXTURE_CUT_HEIGHTS: [u64; 4] = [10, 32, 40, 51];

/// One leg's pool, asset binding and policy in a fixture settlement.
#[derive(Clone)]
struct FixtureLegSpec {
    pool_id: PrivacyPoolIdV1,
    asset_binding_commitment: Hash,
    policy: PrivateSettlementAuditPolicyV1,
    auditor: KeyPair,
}

/// The A1 frontier a fixture spend starts from.
struct FixtureChainStart {
    frontier: ProofManagedFrontierPartsV1,
    epoch: u64,
}

/// Public sidecar parts of one fixture leg.
struct FixtureSidecar {
    statement: PrivateSettlementProofStatementV1,
    delta: PrivateSettlementDeltaV1,
    capsule: PrivateSettlementAuditCapsuleV1,
    availability: PrivateSettlementSidecarAvailabilityV1,
}

/// Deterministic fixture bytes for `label` and `parts`.
fn fixture_bytes(label: &[u8], parts: &[u8]) -> [u8; 32] {
    let mut digest = Sha256::new();
    digest.update(b"aps-qualification-fixture:");
    digest.update(label);
    digest.update(b":");
    digest.update(parts);
    digest.finalize().into()
}

fn fixture_member_signature(
    key: &KeyPair,
    preimage: &[u8],
) -> Result<iroha::data_model::nexus::PrivateSettlementMemberSignatureV1> {
    iroha::data_model::nexus::PrivateSettlementMemberSignatureV1::sign(key, preimage)
        .map_err(|error| eyre!("fixture member signature: {error:?}"))
}

/// Exact three-of-four quorum signature by validators 0, 1 and 2.
fn fixture_quorum_signature(
    keys: &[KeyPair],
    preimage: &[u8],
) -> Result<(
    u8,
    iroha::data_model::nexus::PrivateSettlementQuorumSignatureV1,
)> {
    let quorum = iroha::data_model::nexus::PrivateSettlementQuorumSignatureV1::sign_by_members(
        [&keys[0], &keys[1], &keys[2]],
        preimage,
    )
    .map_err(|error| eyre!("fixture quorum signature: {error:?}"))?;
    Ok((0b0111, quorum))
}

fn fixture_policy(
    route: PrivateSettlementRouteV1,
    ordinal: u8,
    revision: u64,
    class: PrivateSettlementCapsulePaddingV1,
    activation_height: u64,
    auditor: &KeyPair,
    auditor_id: AccountId,
) -> Result<PrivateSettlementAuditPolicyV1> {
    let mut rng = iroha_crypto::rng_from_seed_slice(
        format!("aps-qualification-fixture-hybrid-{ordinal}-{revision}").as_bytes(),
    );
    let hybrid = HybridKeyPair::generate(&mut rng)
        .map_err(|error| eyre!("fixture hybrid key: {error:?}"))?;
    PrivateSettlementAuditPolicyV1::new(PrivateSettlementAuditPolicyBodyV1 {
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        dataspace_id: route.dataspace_id,
        policy_id: Hash::new(format!("aps-qualification-fixture-policy-{ordinal}")),
        revision,
        key_epoch: revision,
        activation_height,
        retirement_height: None,
        min_approvals: 1,
        capsule_padding: class,
        auditors: vec![PrivateSettlementAuditorV1 {
            auditor_id,
            signing_key: auditor.public_key().clone(),
            encryption_key: PrivateSettlementHybridPublicKeyV1::from_hybrid(hybrid.public()),
        }],
    })
    .map_err(|error| eyre!("fixture policy: {error:?}"))
}

fn fixture_auditor(ordinal: u8, revision: u8) -> KeyPair {
    KeyPair::from_seed(
        vec![0xA0_u8 + ordinal + 0x10 * revision; 32],
        Algorithm::Ed25519,
    )
}

/// The restricted governance of one fixture pool.
fn fixture_governance(
    route: PrivateSettlementRouteV1,
    pool_id: PrivacyPoolIdV1,
    position: usize,
    policy: &PrivateSettlementAuditPolicyV1,
    revision: u64,
    activation_height: u64,
) -> Result<PrivateSettlementPoolGovernanceV1> {
    PrivateSettlementPoolGovernanceV1::from_restricted_mapping(
        route,
        pool_id,
        cbdc_asset_definition_id(position),
        fixture_bytes(b"asset-salt", pool_id.as_bytes()),
        policy,
        PrivateSettlementPoolGovernanceLifecycleV1 {
            governance_revision: revision,
            activation_height,
            retirement_height: None,
        },
    )
    .map_err(|error| eyre!("fixture governance: {error:?}"))
}

/// Fresh nullifiers, outputs and one-time recipients for one fixture delta. `finalization_delta_v1`
/// derives them from the leg index alone, so every settlement must replace them.
fn fixture_refresh_outputs(delta: &mut PrivateSettlementDeltaV1, seed: u8, ordinal: u8) {
    delta.nullifiers = (0_u8..2)
        .map(|slot| PrivacyNullifierV1::new(fixture_bytes(b"nullifier", &[seed, ordinal, slot])))
        .collect();
    for (slot, (commitment, output)) in (0_u8..).zip(
        delta
            .output_commitments
            .iter_mut()
            .zip(delta.encrypted_outputs.iter_mut()),
    ) {
        *commitment = PrivacyCommitmentV1::new(fixture_bytes(b"output", &[seed, ordinal, slot]));
        output.commitment = *commitment;
        output.recipient =
            PrivacyRecipientIdV1::new(fixture_bytes(b"recipient", &[seed, ordinal, slot]));
        output.ephemeral_public_key =
            PrivacyEncryptionKeyV1::new(fixture_bytes(b"ephemeral", &[seed, ordinal, slot]));
    }
}

/// Structural sidecar parts of one leg, fixed into `manifest`'s commitments. A chained leg
/// spends from `chain`; its roots are the genuine ordered append.
#[allow(clippy::too_many_lines)]
fn fixture_sidecar(
    manifest: &mut AtomicPrivateSettlementV1,
    position: usize,
    spec: &FixtureLegSpec,
    committee: &FixtureCommittee,
    seed: u8,
    chain: Option<&FixtureChainStart>,
) -> Result<FixtureSidecar> {
    let ordinal = u8::try_from(position)?;
    let policy = &spec.policy;
    let route = committee.authority.route;
    let authority_digest = committee.authority.digest()?;
    let mut delta =
        iroha_test_samples::private_settlement::finalization_delta_v1(manifest, position);
    delta.audit_key_epoch = policy.body.key_epoch;
    fixture_refresh_outputs(&mut delta, seed, ordinal);
    if let Some(chain) = chain {
        delta.anchor_root = chain.frontier.root;
        delta.anchor_epoch = chain.epoch;
    }
    let padding = policy.body.capsule_padding;
    let plaintext_commitment = Hash::new(fixture_bytes(b"plaintext", &[seed, ordinal]));
    let capsule = PrivateSettlementAuditCapsuleV1 {
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        aad: PrivateSettlementAuditAadV1 {
            network_id: manifest.network_id,
            bundle_id: manifest.bundle_id,
            leg_ordinal: ordinal,
            route,
            authority_digest,
            authority_context_height: manifest.authority_context_height,
            audit_policy_digest: policy.policy_digest,
            audit_key_epoch: policy.body.key_epoch,
            plaintext_commitment,
        },
        padding,
        nonce: [0xE2; 24],
        ciphertext: vec![0xE3; padding.ciphertext_bytes()],
        wrapped_deks: vec![PrivateSettlementWrappedDekV1 {
            auditor_id: governed_auditor_id(policy, spec.auditor.public_key())?,
            ephemeral_x25519: [0xE4; 32],
            ml_kem_ciphertext: vec![0xE5; PRIVATE_SETTLEMENT_ML_KEM_768_CIPHERTEXT_BYTES_V1],
            nonce: [0xE6; 24],
            wrapped_dek: vec![0xE7; PRIVATE_SETTLEMENT_WRAPPED_DEK_BYTES_V1],
        }],
    };
    let profile = PrivateSettlementProofProfileV1::IvmPrivateNoteFixed2In3OutMaskedQuotient;
    let statement = PrivateSettlementProofStatementV1 {
        account_funding: None,
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        profile,
        proof_profile_digest: profile.digest(),
        network_id: manifest.network_id,
        bundle_id: manifest.bundle_id,
        leg_ordinal: ordinal,
        route,
        authority_context_height: manifest.authority_context_height,
        pool_id: delta.pool_id,
        asset_binding_commitment: delta.asset_binding_commitment,
        anchor_root: delta.anchor_root,
        anchor_epoch: delta.anchor_epoch,
        nullifiers: delta.nullifiers.clone(),
        output_commitments: delta.output_commitments.clone(),
        encrypted_outputs: delta.encrypted_outputs.clone(),
        audit_plaintext_commitment: plaintext_commitment,
        audit_input_commitment: [0xE8; 32],
        audit_capsule_digest: capsule.digest()?,
        audit_policy_digest: policy.policy_digest,
        audit_key_epoch: policy.body.key_epoch,
        fee_intent_digest: manifest.fee_intent_digest,
        reimbursement_terms_commitment: manifest.reimbursement_terms_commitment,
        reimbursement_leg_ordinal: manifest.reimbursement_leg_ordinal,
        expiry_height: manifest.expiry_height,
    };
    let proof = fixture_bytes(b"proof", &[seed, ordinal]).to_vec();
    delta.statement_digest = statement.digest()?;
    delta.proof_digest = private_settlement_proof_digest_v1(&proof);
    delta.capsule_digest = statement.audit_capsule_digest;
    manifest.legs[position].delta_digest = delta.digest()?;
    let payload_digest =
        private_settlement_sidecar_material_digest_v1(&statement, &proof, &delta, &capsule)?;
    manifest.legs[position].payload_digest = payload_digest;
    let body = PrivateSettlementSidecarAvailabilityBodyV1 {
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        network_id: manifest.network_id,
        bundle_id: manifest.bundle_id,
        leg_ordinal: ordinal,
        route,
        authority_digest,
        authority_context_height: manifest.authority_context_height,
        payload_digest,
        payload_bytes: u32::try_from(private_settlement_sidecar_material_bytes_len_v1(
            &statement, &proof, &delta, &capsule,
        )?)?,
        retention_until_height: manifest.expiry_height + 4096,
    };
    let (signers_bitmap, quorum_signature) =
        fixture_quorum_signature(&committee.keys, &body.signature_preimage()?)?;
    let availability = PrivateSettlementSidecarAvailabilityV1 {
        body,
        signers_bitmap,
        quorum_signature,
    };
    manifest.legs[position].availability_certificate_digest = availability.digest()?;
    Ok(FixtureSidecar {
        statement,
        delta,
        capsule,
        availability,
    })
}

fn fixture_phase_certificate(
    manifest: &AtomicPrivateSettlementV1,
    position: usize,
    committee: &FixtureCommittee,
    phase: PrivateSettlementPhaseV1,
    prepared_bundle_digest: Hash,
) -> Result<PrivateSettlementPhaseCertificateV1> {
    let body = phase_body(
        manifest,
        position,
        &committee.authority,
        phase,
        prepared_bundle_digest,
    )?;
    let (signers_bitmap, quorum_signature) =
        fixture_quorum_signature(&committee.keys, &body.signature_preimage()?)?;
    Ok(PrivateSettlementPhaseCertificateV1 {
        body,
        authority_catalog_index: u8::try_from(position)?,
        signers_bitmap,
        quorum_signature,
    })
}

/// The all-zero signature an attestation holds until its complete body is signed.
fn unsigned_attestation() -> iroha::data_model::nexus::PrivateSettlementMemberSignatureV1 {
    iroha::data_model::nexus::PrivateSettlementMemberSignatureV1::BlsNormal(
        [0; iroha::data_model::nexus::PRIVATE_SETTLEMENT_BLS_BYTES_V1].into(),
    )
}

/// `signature` with one bit of its last byte flipped, in the same suite and of the same width.
fn with_changed_last_byte(
    signature: &iroha::data_model::nexus::PrivateSettlementMemberSignatureV1,
) -> Result<iroha::data_model::nexus::PrivateSettlementMemberSignatureV1> {
    use iroha::data_model::nexus::{
        PrivateSettlementBlsSignatureV1, PrivateSettlementMemberSignatureV1,
        PrivateSettlementMlDsa65SignatureV1,
    };

    let mut bytes = signature.as_bytes().to_vec();
    *bytes
        .last_mut()
        .ok_or_else(|| eyre!("attestation has no signature"))? ^= 0x01;
    Ok(match signature {
        PrivateSettlementMemberSignatureV1::BlsNormal(_) => {
            PrivateSettlementMemberSignatureV1::BlsNormal(
                PrivateSettlementBlsSignatureV1::try_from_slice(&bytes)?,
            )
        }
        PrivateSettlementMemberSignatureV1::MlDsa65(_) => {
            PrivateSettlementMemberSignatureV1::MlDsa65(
                PrivateSettlementMlDsa65SignatureV1::try_from_slice(&bytes)?,
            )
        }
    })
}

/// Sign a view's attestation as committee validator 0.
fn sign_fixture_view(
    view: &mut PrivateSettlementAuditorCapsuleResponseV1,
    payload_digest: Hash,
    key: &KeyPair,
) -> Result<()> {
    view.responder_attestation = PrivateSettlementAuditorViewAttestationV1 {
        body: PrivateSettlementAuditorViewAttestationBodyV1 {
            version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
            network_id: view.manifest.network_id,
            payload_digest,
            view_digest: reserved_prepared_bundle_digest(),
            authority_digest: view.committee_authority.digest()?,
            lifecycle_code: view.lifecycle.attestation_code(),
            authoritative_height: view.authoritative_height,
            responder: PeerId::from(key.public_key().clone()),
        },
        signature: unsigned_attestation(),
    };
    view.responder_attestation.body.view_digest = view.view_digest()?;
    view.responder_attestation.signature =
        fixture_member_signature(key, &view.responder_attestation.body.signature_preimage()?)?;
    Ok(())
}

fn fixture_view(
    manifest: &AtomicPrivateSettlementV1,
    position: usize,
    policy: &PrivateSettlementAuditPolicyV1,
    committee: &FixtureCommittee,
    sidecar: FixtureSidecar,
    height: u64,
) -> Result<PrivateSettlementAuditorCapsuleResponseV1> {
    let payload_digest = manifest.legs[position].payload_digest;
    let placeholder = PrivateSettlementAuditorViewAttestationV1 {
        body: PrivateSettlementAuditorViewAttestationBodyV1 {
            version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
            network_id: manifest.network_id,
            payload_digest,
            view_digest: reserved_prepared_bundle_digest(),
            authority_digest: committee.authority.digest()?,
            lifecycle_code: Lifecycle::Collecting.attestation_code(),
            authoritative_height: height,
            responder: PeerId::from(committee.keys[0].public_key().clone()),
        },
        signature: unsigned_attestation(),
    };
    let mut view = PrivateSettlementAuditorCapsuleResponseV1 {
        authoritative_height: height,
        manifest: manifest.clone(),
        audit_policy: policy.clone(),
        access_audit_policy: policy.clone(),
        committee_authority: committee.authority.clone(),
        statement: sidecar.statement,
        delta: sidecar.delta,
        audit_capsule: sidecar.capsule,
        availability: sidecar.availability,
        lifecycle: Lifecycle::Collecting,
        responder_attestation: placeholder,
    };
    sign_fixture_view(&mut view, payload_digest, &committee.keys[0])?;
    Ok(view)
}

fn fixture_acknowledgement(
    manifest: &AtomicPrivateSettlementV1,
    position: usize,
    committee: &FixtureCommittee,
    approval: &PrivateSettlementAuditApprovalV1,
    height: u64,
) -> Result<PrivateSettlementAuditApprovalResponseV1> {
    let leg = &manifest.legs[position];
    let lifecycle = Lifecycle::Audited;
    let mut response = PrivateSettlementAuditApprovalResponseV1 {
        authoritative_height: height,
        bundle_id: manifest.bundle_id,
        payload_digest: leg.payload_digest,
        leg_ordinal: leg.ordinal,
        committee_authority: committee.authority.clone(),
        collected: 1,
        required: 1,
        newly_recorded: true,
        lifecycle,
        responder_attestation: PrivateSettlementAuditApprovalAcknowledgementAttestationV1 {
            body: PrivateSettlementAuditApprovalAcknowledgementAttestationBodyV1 {
                version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
                network_id: manifest.network_id,
                payload_digest: leg.payload_digest,
                approval_digest: approval.digest()?,
                acknowledgement_digest: reserved_prepared_bundle_digest(),
                authority_digest: committee.authority.digest()?,
                lifecycle_code: lifecycle.attestation_code(),
                authoritative_height: height,
                responder: PeerId::from(committee.keys[0].public_key().clone()),
            },
            signature: unsigned_attestation(),
        },
    };
    response.responder_attestation.body.acknowledgement_digest =
        response.acknowledgement_digest()?;
    response.responder_attestation.signature = fixture_member_signature(
        &committee.keys[0],
        &response.responder_attestation.body.signature_preimage()?,
    )?;
    Ok(response)
}

/// The fixed fixture network and its three route committees.
struct FixtureNetwork {
    chain_id: String,
    genesis_block_hash: Hash,
    network_id: NetworkId,
    committees: Vec<FixtureCommittee>,
}

impl FixtureNetwork {
    fn record(&self) -> Result<QualificationNetworkV1> {
        network_record(
            self.chain_id.clone(),
            self.genesis_block_hash,
            self.network_id,
        )
    }
}

fn fixture_network(tag: u8) -> Result<FixtureNetwork> {
    let genesis_block_hash = Hash::new(format!("aps-qualification-fixture-genesis-{tag}"));
    let network_id = network_id_of_genesis(genesis_block_hash);
    let committees = (0..LEG_COUNT)
        .map(|position| {
            let route = iroha_test_samples::private_settlement::finalization_route_v1(position);
            let (authority, keys) =
                iroha_test_samples::private_settlement::finalization_authority_v1(
                    route,
                    u8::try_from(position)?,
                );
            Ok(FixtureCommittee { authority, keys })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(FixtureNetwork {
        chain_id: format!("aps-qualification-fixture-chain-{tag}"),
        genesis_block_hash,
        network_id,
        committees,
    })
}

/// One complete fixture settlement, its in-harness checks run for real where they can be.
#[allow(clippy::too_many_lines)]
fn fixture_settlement(
    network: &FixtureNetwork,
    specs: &[FixtureLegSpec; LEG_COUNT],
    seed: u8,
    heights: FixtureHeights,
    chain: Option<&FixtureChainStart>,
) -> Result<QualificationSettlementEvidenceV1> {
    let reserved = reserved_prepared_bundle_digest();
    let legs = (0..LEG_COUNT)
        .map(|position| {
            let ordinal = u8::try_from(position)?;
            Ok(PrivateSettlementLegCommitmentV1 {
                ordinal,
                route: network.committees[position].authority.route,
                pool_id: specs[position].pool_id,
                asset_binding_commitment: specs[position].asset_binding_commitment,
                audit_policy_digest: specs[position].policy.policy_digest,
                payload_digest: Hash::new(fixture_bytes(b"payload", &[seed, ordinal])),
                availability_certificate_digest: reserved,
                delta_digest: Hash::new(fixture_bytes(b"delta", &[seed, ordinal])),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let mut manifest = AtomicPrivateSettlementV1::new(
        ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        network.network_id,
        reserved,
        heights.authority_context,
        heights.expiry,
        ALICE_ID.clone(),
        None,
        bounded_nexus_fee(),
        reserved,
        Hash::new(fixture_bytes(b"reimbursement", &[seed])),
        0,
        legs,
    );
    manifest.fee_intent_digest = manifest.computed_fee_intent_digest()?;
    manifest.bundle_id = manifest.computed_bundle_id()?;
    let sidecars = (0..LEG_COUNT)
        .map(|position| {
            let leg_chain = chain.filter(|_| position == usize::from(ROTATED_ORDINAL));
            fixture_sidecar(
                &mut manifest,
                position,
                &specs[position],
                &network.committees[position],
                seed,
                leg_chain,
            )
        })
        .collect::<Result<Vec<_>>>()?;
    manifest
        .validate()
        .map_err(|error| eyre!("fixture manifest: {error:?}"))?;
    let authorities = network
        .committees
        .iter()
        .map(|committee| committee.authority.clone())
        .collect::<Vec<_>>();
    let deltas = sidecars
        .iter()
        .map(|sidecar| sidecar.delta.clone())
        .collect::<Vec<_>>();
    let prepares = (0..LEG_COUNT)
        .map(|position| {
            fixture_phase_certificate(
                &manifest,
                position,
                &network.committees[position],
                PrivateSettlementPhaseV1::Prepare,
                reserved,
            )
        })
        .collect::<Result<Vec<_>>>()?;
    let barrier = SdkClient::build_private_settlement_prepare_barrier_v1(
        manifest.clone(),
        &authorities,
        deltas.clone(),
        prepares.clone(),
    )?;
    let commits = (0..LEG_COUNT)
        .map(|position| {
            fixture_phase_certificate(
                &manifest,
                position,
                &network.committees[position],
                PrivateSettlementPhaseV1::Commit,
                barrier.prepared_bundle_digest,
            )
        })
        .collect::<Result<Vec<_>>>()?;
    let receipt = PrivateSettlementReceiptV1 {
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        manifest: manifest.clone(),
        authority_catalog: barrier.authority_catalog.clone(),
        legs: deltas
            .into_iter()
            .zip(prepares)
            .zip(commits)
            .map(|((delta, prepare), commit)| PrivateSettlementLegReceiptV1 {
                delta,
                prepare,
                commit,
            })
            .collect(),
        finalized_height: heights.finalized,
    };
    let mut legs = Vec::new();
    let mut leg_checks = Vec::new();
    for (position, sidecar) in sidecars.into_iter().enumerate() {
        let committee = &network.committees[position];
        let spec = &specs[position];
        let availability = sidecar.availability.clone();
        let view = fixture_view(
            &manifest,
            position,
            &spec.policy,
            committee,
            sidecar,
            heights.view,
        )?;
        let approval = PrivateSettlementAuditApprovalV1::sign(
            PrivateSettlementAuditApprovalBodyV1 {
                version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
                network_id: manifest.network_id,
                bundle_id: manifest.bundle_id,
                leg_ordinal: u8::try_from(position)?,
                route: committee.authority.route,
                auditor_id: governed_auditor_id(&spec.policy, spec.auditor.public_key())?,
                audit_policy_digest: spec.policy.policy_digest,
                audit_key_epoch: spec.policy.body.key_epoch,
                statement_digest: view.statement.digest()?,
                proof_digest: view.delta.proof_digest,
                capsule_digest: view.audit_capsule.digest()?,
                delta_digest: view.delta.digest()?,
                anchor_root: view.delta.anchor_root,
                authority_digest: committee.authority.digest()?,
                authority_context_height: manifest.authority_context_height,
                expiry_height: manifest.expiry_height,
            },
            spec.auditor.private_key(),
        )
        .map_err(|error| eyre!("fixture approval: {error:?}"))?;
        let acknowledgement = fixture_acknowledgement(
            &manifest,
            position,
            committee,
            &approval,
            heights.acknowledgement,
        )?;
        let leg = QualificationLegEvidenceV1 {
            policy: spec.policy.clone(),
            availability: availability.clone(),
            original_sidecar_digest: view_sidecar_digest(&view)?,
            original_capsule_digest: view.audit_capsule.digest()?,
            capsule_norito_bytes: canonical_len(&view.audit_capsule)
                .ok_or_else(|| eyre!("fixture capsule length"))?,
            proof_bytes: GENUINE_PROOF_BYTES,
            view,
            approval,
            acknowledgement,
        };
        // Fixture stand-in: no approve path runs here, so `approved` is the retained certificate.
        leg_checks.push(verify_leg_in_harness(
            &manifest,
            position,
            &committee.authority,
            &availability,
            &leg,
        )?);
        legs.push(leg);
    }
    let checks = QualificationSettlementChecksV1 {
        prepare_barrier: verify_prepare_barrier_in_harness(&manifest, &authorities, &barrier)?,
        // Fixture stand-in: no block exists, so the SDK receipt verification cannot run here.
        receipt: verifier_check(RECEIPT_VERIFIED_BY),
    };
    Ok(QualificationSettlementEvidenceV1 {
        manifest,
        authorities,
        barrier,
        receipt,
        legs,
        leg_checks,
        checks,
    })
}

/// A fixture receipt directory and its run record.
struct FixtureReceipt {
    _directory: tempfile::TempDir,
    root: PathBuf,
    run_record: PathBuf,
}

/// A directory holding one fixture settlement as a substitution source.
struct FixtureSource {
    _directory: tempfile::TempDir,
    root: PathBuf,
}

fn fixture_identity(case: &str, network: &FixtureNetwork) -> Result<QualificationIdentityV1> {
    Ok(QualificationIdentityV1 {
        test: qualification_test_name(if case == CASE_ROTATION {
            ROTATION_TEST_FN
        } else {
            MIXED_CLASS_TEST_FN
        }),
        commit: "1".repeat(40),
        test_binary_sha256: sha256_hex(b"fixture test executable"),
        validator_binary_sha256: sha256_hex(b"fixture validator executable"),
        network: network.record()?,
        launch: fixture_launch(),
    })
}

/// A governed launch: TMPDIR bound, no override, the network directly under TMPDIR.
fn fixture_launch() -> QualificationLaunchV1 {
    QualificationLaunchV1 {
        tmpdir: "/fixture/tmp".to_owned(),
        network_tmp_dir: None,
        network_dir: format!("/fixture/tmp/{NETWORK_DIR_PREFIX}fixture"),
    }
}

/// The identity of a check run by the executable that wrote `root`, at its commit.
fn fixture_checker(root: &Path, function: &str) -> CheckerIdentityV1 {
    let index = load_index(root).expect("fixture index");
    CheckerIdentityV1 {
        commit: index.commit,
        test_binary_sha256: index.test_binary_sha256,
        test: qualification_test_name(function),
    }
}

fn fixture_run_record(
    identity: &QualificationIdentityV1,
    receipt_sha256: &str,
) -> QualificationRunRecordV1 {
    QualificationRunRecordV1 {
        version: RUN_RECORD_VERSION,
        test: identity.test.clone(),
        commit: identity.commit.clone(),
        tree_clean: true,
        tmpdir: identity.launch.tmpdir.clone(),
        test_binary_sha256_before: identity.test_binary_sha256.clone(),
        validator_binary_sha256_before: identity.validator_binary_sha256.clone(),
        test_binary_sha256_after: identity.test_binary_sha256.clone(),
        validator_binary_sha256_after: identity.validator_binary_sha256.clone(),
        command: vec![
            "nexus_and_streaming".to_owned(),
            "--exact".to_owned(),
            identity.test.clone(),
            "--ignored".to_owned(),
            "--nocapture".to_owned(),
            "--test-threads=1".to_owned(),
        ],
        started_utc: "2026-12-09T00:00:00Z".to_owned(),
        ended_utc: "2026-12-09T00:10:00Z".to_owned(),
        exit_code: 0,
        libtest_results: vec![
            "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out".to_owned(),
        ],
        receipt_sha256: receipt_sha256.to_owned(),
    }
}

/// Write `case` through the real writer into a fresh owner-only directory.
fn write_fixture_receipt(
    identity: &QualificationIdentityV1,
    case: &QualificationCaseEvidenceV1<'_>,
) -> Result<FixtureReceipt> {
    let (directory, root) = owner_only_tempdir()?;
    let receipt_sha256 = write_qualification_receipt(&root, identity, case)?;
    let run_record = directory.path().join("run.json");
    fs::write(
        &run_record,
        canonical_harness_json_bytes(&fixture_run_record(identity, &receipt_sha256))?,
    )?;
    Ok(FixtureReceipt {
        _directory: directory,
        root,
        run_record,
    })
}

fn fixture_spec(
    network: &FixtureNetwork,
    position: usize,
    pool_tag: u8,
    class: PrivateSettlementCapsulePaddingV1,
) -> Result<FixtureLegSpec> {
    let ordinal = u8::try_from(position)?;
    let route = network.committees[position].authority.route;
    let auditor = fixture_auditor(ordinal, 0);
    let policy = fixture_policy(
        route,
        ordinal,
        1,
        class,
        FIXTURE_FIRST.authority_context,
        &auditor,
        AccountId::new(auditor.public_key().clone()),
    )?;
    Ok(FixtureLegSpec {
        pool_id: PrivacyPoolIdV1::new(fixture_bytes(b"pool", &[pool_tag, ordinal])),
        asset_binding_commitment: Hash::new(fixture_bytes(b"asset", &[pool_tag, ordinal])),
        policy,
        auditor,
    })
}

fn fixture_specs(
    network: &FixtureNetwork,
    pool_tag: u8,
    classes: [PrivateSettlementCapsulePaddingV1; LEG_COUNT],
) -> Result<[FixtureLegSpec; LEG_COUNT]> {
    Ok([
        fixture_spec(network, 0, pool_tag, classes[0])?,
        fixture_spec(network, 1, pool_tag, classes[1])?,
        fixture_spec(network, 2, pool_tag, classes[2])?,
    ])
}

/// A mixed-class fixture receipt `[KiB16, KiB64, KiB16]`.
fn mixed_fixture_receipt(tag: u8) -> Result<FixtureReceipt> {
    let network = fixture_network(tag)?;
    let specs = fixture_specs(
        &network,
        tag,
        [
            PrivateSettlementCapsulePaddingV1::KiB16,
            PrivateSettlementCapsulePaddingV1::KiB64,
            PrivateSettlementCapsulePaddingV1::KiB16,
        ],
    )?;
    let settlement = fixture_settlement(&network, &specs, tag, FIXTURE_FIRST, None)?;
    write_fixture_receipt(
        &fixture_identity(CASE_MIXED_CLASS, &network)?,
        &QualificationCaseEvidenceV1::MixedClass(&settlement),
    )
}

/// Which settlement 1 a rotation fixture produces.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RotationVariant {
    /// A1 reused, but spending from a head settlement 0 did not leave (N11 source).
    BrokenChain,
    /// Ordinal 1 on another, once-used pool under the rotated policy (N12 source).
    FreshPool,
}

/// One rotation-case fixture world: one network, A1's two revisions and its activation. The
/// hybrid key generation is hedged, so every variant of a case must come from one world.
struct RotationFixture {
    network: FixtureNetwork,
    first_specs: [FixtureLegSpec; LEG_COUNT],
    rotated_spec: FixtureLegSpec,
    fresh_specs: [FixtureLegSpec; 2],
    activation: ActivatePrivateSettlementPoolV1,
    rotation: RotatePrivateSettlementPoolPolicyV1,
    origin: ProofManagedFrontierPartsV1,
    reserve_position: u32,
    tag: u8,
}

impl RotationFixture {
    /// The fixture world of `tag`, whose revision 2 keeps revision 1's auditor identity.
    fn new(tag: u8) -> Result<Self> {
        Self::build(tag, true)
    }

    /// The fixture world of `tag`. Revision 2 keeps revision 1's stable auditor identity when
    /// `keep_identity` holds, and otherwise names its auditor by the rotated signing key, as the
    /// harness did before the APS-T09 fix.
    fn build(tag: u8, keep_identity: bool) -> Result<Self> {
        let network = fixture_network(tag)?;
        let kib16 = PrivateSettlementCapsulePaddingV1::KiB16;
        let mut first_specs = fixture_specs(&network, tag, [kib16; LEG_COUNT])?;
        let position = usize::from(ROTATED_ORDINAL);
        let route = network.committees[position].authority.route;
        let pool_id = first_specs[position].pool_id;
        let governance = fixture_governance(
            route,
            pool_id,
            position,
            &first_specs[position].policy,
            1,
            FIXTURE_FIRST.authority_context,
        )?;
        let reserve = PrivacyCommitmentV1::new(fixture_bytes(b"origin-reserve", &[tag]));
        let mut origin_commitments = vec![
            PrivacyCommitmentV1::new(fixture_bytes(b"origin-spent", &[tag])),
            reserve,
        ];
        origin_commitments.sort_unstable();
        let reserve_position = u32::try_from(
            origin_commitments
                .iter()
                .position(|commitment| *commitment == reserve)
                .ok_or_else(|| eyre!("fixture reserve vanished"))?,
        )?;
        let activation =
            ActivatePrivateSettlementPoolV1::from_restricted(&governance, origin_commitments)
                .map_err(|error| eyre!("fixture activation: {error:?}"))?;
        first_specs[position].asset_binding_commitment = activation.asset_binding_commitment;
        let rotated_auditor = fixture_auditor(ROTATED_ORDINAL, 1);
        let rotated_auditor_id = if keep_identity {
            governed_auditor_id(
                &first_specs[position].policy,
                first_specs[position].auditor.public_key(),
            )?
        } else {
            AccountId::new(rotated_auditor.public_key().clone())
        };
        let rotated_policy = fixture_policy(
            route,
            ROTATED_ORDINAL,
            ROTATED_GOVERNANCE_REVISION,
            PrivateSettlementCapsulePaddingV1::KiB64,
            FIXTURE_ROTATION_HEIGHT,
            &rotated_auditor,
            rotated_auditor_id,
        )?;
        let rotated_governance = fixture_governance(
            route,
            pool_id,
            position,
            &rotated_policy,
            ROTATED_GOVERNANCE_REVISION,
            FIXTURE_ROTATION_HEIGHT,
        )?;
        let rotation = RotatePrivateSettlementPoolPolicyV1::from_restricted(
            activation.governance_digest,
            &rotated_governance,
        )
        .map_err(|error| eyre!("fixture rotation: {error:?}"))?;
        let origin = build_proof_managed_frontier_v1(
            pool_namespace(pool_id)?,
            &activation.initial_commitments,
        )?;
        let rotated_spec = FixtureLegSpec {
            pool_id,
            asset_binding_commitment: activation.asset_binding_commitment,
            policy: rotated_policy,
            auditor: rotated_auditor,
        };
        let fresh_tag = tag.wrapping_add(0x40);
        let fresh_specs = [
            fixture_spec(&network, 0, fresh_tag, kib16)?,
            fixture_spec(&network, 2, fresh_tag, kib16)?,
        ];
        Ok(Self {
            network,
            first_specs,
            rotated_spec,
            fresh_specs,
            activation,
            rotation,
            origin,
            reserve_position,
            tag,
        })
    }

    /// The public governance projection a cut carries before or after the rotation.
    fn projection(&self, rotated: bool) -> PrivateSettlementPoolGovernanceProjectionV1 {
        let original = &self.activation;
        if rotated {
            let rotation = &self.rotation;
            PrivateSettlementPoolGovernanceProjectionV1 {
                version: rotation.version,
                route: rotation.route,
                pool_id: rotation.pool_id,
                asset_binding_commitment: rotation.asset_binding_commitment,
                audit_policy_digest: rotation.audit_policy_digest,
                audit_key_epoch: rotation.audit_key_epoch,
                lifecycle: rotation.lifecycle,
                governance_digest: rotation.governance_digest,
                prior_revisions: vec![PrivateSettlementPoolGovernanceRevisionV1 {
                    audit_policy_digest: original.audit_policy_digest,
                    audit_key_epoch: original.audit_key_epoch,
                    lifecycle: original.lifecycle,
                    governance_digest: original.governance_digest,
                }],
            }
        } else {
            PrivateSettlementPoolGovernanceProjectionV1 {
                version: original.version,
                route: original.route,
                pool_id: original.pool_id,
                asset_binding_commitment: original.asset_binding_commitment,
                audit_policy_digest: original.audit_policy_digest,
                audit_key_epoch: original.audit_key_epoch,
                lifecycle: original.lifecycle,
                governance_digest: original.governance_digest,
                prior_revisions: Vec::new(),
            }
        }
    }

    /// A structural context frame selecting A1 at `frontier`.
    fn cut(
        &self,
        frontier: &ProofManagedFrontierPartsV1,
        epoch: u64,
        rotated: bool,
        height: u64,
    ) -> Result<QualificationCutEvidenceV1> {
        let mut context = iroha_test_samples::private_settlement::context_fixture(
            &self.network.network_id,
            &ALICE_ID,
        );
        context.pool.governance = self.projection(rotated);
        context.pool.pool = PrivateSettlementPoolStateV1 {
            version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
            route: self.activation.route,
            pool_id: self.activation.pool_id,
            restricted_pool_policy_digest: context.pool.governance.governance_digest,
            epoch,
            root: frontier.root,
            tree_size: frontier.tree_size,
            leaf: frontier.leaf,
            ommers: frontier.ommers.clone(),
        };
        Ok(QualificationCutEvidenceV1 {
            contexts: PrivateSettlementContextsProofV1 {
                contexts: vec![context],
            },
            height,
            block_hash: Hash::new(fixture_bytes(b"block", &height.to_le_bytes())),
        })
    }

    fn first_settlement(&self) -> Result<QualificationSettlementEvidenceV1> {
        let start = FixtureChainStart {
            frontier: self.origin.clone(),
            epoch: POOL_CHAIN_EPOCHS[0],
        };
        fixture_settlement(
            &self.network,
            &self.first_specs,
            self.tag,
            FIXTURE_FIRST,
            Some(&start),
        )
    }

    fn second_settlement(
        &self,
        specs: &[FixtureLegSpec; LEG_COUNT],
        start: &FixtureChainStart,
    ) -> Result<QualificationSettlementEvidenceV1> {
        fixture_settlement(
            &self.network,
            specs,
            self.tag.wrapping_add(0x20),
            FIXTURE_SECOND,
            Some(start),
        )
    }

    fn second_specs(&self) -> [FixtureLegSpec; LEG_COUNT] {
        [
            self.fresh_specs[0].clone(),
            self.rotated_spec.clone(),
            self.fresh_specs[1].clone(),
        ]
    }

    /// The consistent rotation receipt.
    #[allow(clippy::too_many_lines)]
    fn write(&self) -> Result<FixtureReceipt> {
        let position = usize::from(ROTATED_ORDINAL);
        let namespace = pool_namespace(self.activation.pool_id)?;
        let first = self.first_settlement()?;
        let after_first = append_outputs(
            namespace,
            &self.origin,
            &first.receipt.legs[position].delta.output_commitments,
        )?;
        let second = self.second_settlement(
            &self.second_specs(),
            &FixtureChainStart {
                frontier: after_first.clone(),
                epoch: POOL_CHAIN_EPOCHS[1],
            },
        )?;
        let after_second = append_outputs(
            namespace,
            &after_first,
            &second.receipt.legs[position].delta.output_commitments,
        )?;
        let keys = &self.network.committees[position].keys;
        let historical_view = |key: &KeyPair| {
            let mut view = first.legs[position].view.clone();
            view.access_audit_policy = self.rotated_spec.policy.clone();
            view.lifecycle = Lifecycle::Finalized;
            view.authoritative_height = FIXTURE_HISTORICAL_READ_HEIGHT;
            sign_fixture_view(&mut view, first.manifest.legs[position].payload_digest, key)?;
            Ok::<_, eyre::Report>(view)
        };
        // Fixture stand-in: no capsule is sealed and no endpoint answers, so the opening flags
        // and the refusals restate the design with the client's exact refusal text.
        let historical = QualificationHistoricalEvidenceV1 {
            view: historical_view(&keys[0])?,
            endpoint_views: keys.iter().map(&historical_view).collect::<Result<_>>()?,
            stale_refusals: (0..u8::try_from(keys.len())?)
                .map(|endpoint| endpoint_refusal(endpoint, STALE_POLICY_ERROR_TEXT.to_owned()))
                .collect(),
            quorum_with_stale_policy_refused: true,
            access_signing_key: self.rotated_spec.auditor.public_key().clone(),
            capsule_opened: true,
            current_revision_decryption_refused: true,
        };
        let attempts = [
            QualificationRotationAttemptV1 {
                target_height: FIXTURE_ROTATION_HEIGHT - 2,
                executed_height: FIXTURE_ROTATION_HEIGHT - 1,
                outcome: ROTATION_REJECTED.to_owned(),
                message: ROTATION_REJECTION_MESSAGE.to_owned(),
            },
            QualificationRotationAttemptV1 {
                target_height: FIXTURE_ROTATION_HEIGHT,
                executed_height: FIXTURE_ROTATION_HEIGHT,
                outcome: ROTATION_APPLIED.to_owned(),
                message: String::new(),
            },
        ];
        let [h0, h1, h2, h3] = FIXTURE_CUT_HEIGHTS;
        let pool_chain = QualificationPoolChainEvidenceV1 {
            activation: self.activation.clone(),
            cuts: [
                self.cut(&self.origin, POOL_CHAIN_EPOCHS[0], false, h0)?,
                self.cut(&after_first, POOL_CHAIN_EPOCHS[1], true, h1)?,
                self.cut(&after_first, POOL_CHAIN_EPOCHS[1], true, h2)?,
                self.cut(&after_second, POOL_CHAIN_EPOCHS[2], true, h3)?,
            ],
            second_input_leaf_position: self.reserve_position,
            path_root_equals_current_root: true,
        };
        write_fixture_receipt(
            &fixture_identity(CASE_ROTATION, &self.network)?,
            &QualificationCaseEvidenceV1::Rotation(QualificationRotationCaseEvidenceV1 {
                first: &first,
                second: &second,
                attempts: &attempts,
                historical: &historical,
                pool_chain: &pool_chain,
            }),
        )
    }

    /// A settlement 1 that violates only A1's chain, written as settlement 1 of a source index.
    fn write_variant(&self, variant: RotationVariant) -> Result<FixtureSource> {
        let position = usize::from(ROTATED_ORDINAL);
        let mut specs = self.second_specs();
        let start = match variant {
            RotationVariant::BrokenChain => FixtureChainStart {
                frontier: append_outputs(
                    pool_namespace(self.activation.pool_id)?,
                    &self.origin,
                    &[PrivacyCommitmentV1::new(fixture_bytes(
                        b"elsewhere",
                        &[self.tag],
                    ))],
                )?,
                epoch: POOL_CHAIN_EPOCHS[1],
            },
            RotationVariant::FreshPool => {
                specs[position].pool_id =
                    PrivacyPoolIdV1::new(fixture_bytes(b"fresh-pool", &[self.tag]));
                FixtureChainStart {
                    frontier: build_proof_managed_frontier_v1(
                        pool_namespace(specs[position].pool_id)?,
                        &[PrivacyCommitmentV1::new(fixture_bytes(
                            b"fresh-origin",
                            &[self.tag],
                        ))],
                    )?,
                    epoch: POOL_CHAIN_EPOCHS[0],
                }
            }
        };
        let second = self.second_settlement(&specs, &start)?;
        let (directory, root) = owner_only_tempdir()?;
        let identity = fixture_identity(CASE_ROTATION, &self.network)?;
        let source = QualificationReceiptV1 {
            version: RECEIPT_VERSION,
            test: identity.test,
            case: CASE_ROTATION.to_owned(),
            commit: identity.commit,
            test_binary_sha256: identity.test_binary_sha256,
            validator_binary_sha256: identity.validator_binary_sha256,
            network: identity.network,
            launch: identity.launch,
            settlements: vec![write_settlement_records(&root, 1, &second)?],
            rotation: None,
            historical_read: None,
            pool_chain: None,
        };
        write_smoke_evidence(&root, RECEIPT_FILE, &source)?;
        Ok(FixtureSource {
            _directory: directory,
            root,
        })
    }
}

/// The outcome of `mutation` on a fresh fixture of its case, with its exact expected code.
fn mutated_fixture_outcome(mutation: Mutation) -> Result<(CheckCode, CheckOutcome)> {
    let run = |receipt: &FixtureReceipt, sources: MutationSources<'_>| {
        let index = load_index(&receipt.root)?;
        let expected = expected_code(mutation, &index, sources)?;
        let copy = copy_receipt(&receipt.root, &receipt.run_record)?;
        apply_mutation(&copy, mutation, sources)?;
        Ok::<_, eyre::Report>((
            expected,
            check_qualification_receipt(&copy.root, Some(&copy.run_record)),
        ))
    };
    if mutation.rotation_only() {
        let fixture = RotationFixture::new(0x10)?;
        let receipt = fixture.write()?;
        let broken = fixture.write_variant(RotationVariant::BrokenChain)?;
        let fresh = fixture.write_variant(RotationVariant::FreshPool)?;
        return run(
            &receipt,
            MutationSources {
                other_run: None,
                broken_chain: Some(SettlementSource {
                    root: &broken.root,
                    settlement: 1,
                }),
                fresh_pool: Some(SettlementSource {
                    root: &fresh.root,
                    settlement: 1,
                }),
            },
        );
    }
    let receipt = mixed_fixture_receipt(0x10)?;
    let other = mixed_fixture_receipt(0x20)?;
    run(
        &receipt,
        MutationSources {
            other_run: Some(&other.root),
            ..MutationSources::default()
        },
    )
}

fn assert_mutation_refused(mutation: Mutation, code: CheckCode) {
    let (expected, outcome) = mutated_fixture_outcome(mutation).expect("mutated fixture");
    assert_eq!(expected, code, "{} expects another stage", mutation.name());
    assert!(
        refused_with(&outcome, code),
        "{} was not refused with exactly {}: {}",
        mutation.name(),
        code.as_str(),
        describe_failures(&outcome.failures)
    );
}

/// The outcome of the rotation fixture after `edit` changes its index (run record restated).
fn edited_rotation_outcome(edit: impl FnOnce(&mut QualificationReceiptV1)) -> CheckOutcome {
    let fixture = RotationFixture::new(0x18).expect("rotation fixture");
    let receipt = fixture.write().expect("rotation fixture receipt");
    let copy = copy_receipt(&receipt.root, &receipt.run_record).expect("copy");
    let mut index = load_index(&copy.root).expect("index");
    edit(&mut index);
    store_index(&copy, &index).expect("store index");
    check_qualification_receipt(&copy.root, Some(&copy.run_record))
}

// ---------------------------------------------------------------------------------------------
// Unit tests (no network)
// ---------------------------------------------------------------------------------------------

#[test]
fn record_names_are_canonical_flat_basenames() {
    let places = [
        RecordPlace::Settlement(0),
        RecordPlace::Leg(1, 2),
        RecordPlace::Pool,
    ];
    for kind in RecordKind::ALL {
        assert_eq!(RecordKind::from_name(kind.name()), Some(kind));
        for place in places {
            let name = place.file_name(kind);
            assert!(name.ends_with(RECORD_EXTENSION));
            assert!(name.bytes().all(|byte| byte.is_ascii_lowercase()
                || byte.is_ascii_digit()
                || matches!(byte, b'-' | b'.')));
            assert!(!name.starts_with('.'));
        }
    }
    assert_eq!(
        RecordPlace::Leg(0, 1).file_name(RecordKind::AuditorView),
        "s0-l1-auditor-view.norito"
    );
    assert_eq!(
        RecordPlace::Settlement(1).file_name(RecordKind::PrepareBarrier),
        "s1-prepare-barrier.norito"
    );
    assert_eq!(
        RecordPlace::Pool.file_name(RecordKind::ContextRotated),
        "a1-context-rotated.norito"
    );
    assert_eq!(RecordPlace::Pool.ordinal(), Some(ROTATED_ORDINAL));
    assert_eq!(RecordPlace::Pool.settlement(), None);
    assert_eq!(RecordKind::from_name("auditor_view"), None);
    assert_eq!(
        RecordKind::ContextS1Final.byte_limit(),
        MAX_WORLD_STATE_SNAPSHOT_BYTES_V1
    );
    assert_eq!(RecordKind::Receipt.byte_limit(), MAX_RECORD_BYTES);
}

#[test]
fn capsule_size_reference_derives_from_the_shared_frame_capacity() {
    assert_eq!(
        expected_capsule_norito_bytes(PrivateSettlementCapsulePaddingV1::KiB16),
        Some(KIB16_CAPSULE_NORITO_BYTES)
    );
    assert_eq!(
        expected_capsule_norito_bytes(PrivateSettlementCapsulePaddingV1::KiB64),
        Some(KIB64_CAPSULE_NORITO_BYTES)
    );
    assert_eq!(
        expected_capsule_norito_bytes(PrivateSettlementCapsulePaddingV1::KiB256),
        Some(KIB256_CAPSULE_NORITO_BYTES)
    );
    assert_eq!(
        expected_capsule_norito_bytes(PrivateSettlementCapsulePaddingV1::KiB4),
        None
    );
    // The capacity difference is the ciphertext difference: only the padded frame grows.
    assert_eq!(
        PrivateSettlementCapsulePaddingV1::KiB64.ciphertext_bytes()
            - PrivateSettlementCapsulePaddingV1::KiB16.ciphertext_bytes(),
        49_152
    );
}

#[test]
fn class_names_are_exact_and_distinct() {
    let names = [
        PrivateSettlementCapsulePaddingV1::KiB4,
        PrivateSettlementCapsulePaddingV1::KiB16,
        PrivateSettlementCapsulePaddingV1::KiB64,
        PrivateSettlementCapsulePaddingV1::KiB256,
    ]
    .map(class_name);
    assert_eq!(names, ["KiB4", "KiB16", "KiB64", "KiB256"]);
}

#[test]
fn qualification_test_names_are_libtest_paths() {
    assert_eq!(
        qualification_test_name(CHECK_TEST_FN),
        "nexus::atomic_private_settlement_localnet::atomic_private_settlement_padding_class_cases::aps_qualification_receipt_check"
    );
}

#[test]
fn stamps_commits_and_digests_are_strictly_shaped() {
    assert!(is_utc_stamp("2026-12-09T02:00:05Z"));
    for stamp in [
        "2026-12-09 02:00:05Z",
        "2026-12-09T02:00:05",
        "2026-12-09T02:00:0xZ",
    ] {
        assert!(!is_utc_stamp(stamp));
    }
    assert!(is_commit_hex(&"a".repeat(40)) && is_commit_hex(&"b".repeat(64)));
    assert!(!is_commit_hex(&"A".repeat(40)) && !is_commit_hex(&"a".repeat(39)));
    assert!(is_sha256_hex(&sha256_hex(b"x")) && !is_sha256_hex(&"a".repeat(40)));
}

#[test]
fn identity_binds_the_named_executable_and_a_well_formed_commit() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let binary = directory.path().join("test-binary");
    fs::write(&binary, b"executable bytes").unwrap();
    let validator = sha256_hex(b"validator");
    let network = fixture_network(0x31)
        .and_then(|network| network.record())
        .expect("network record");
    let identity = identity_of(
        CHECK_TEST_FN,
        "c".repeat(40),
        &binary,
        validator.clone(),
        network.clone(),
        fixture_launch(),
    )
    .expect("identity");
    assert_eq!(identity.test_binary_sha256, sha256_hex(b"executable bytes"));
    assert_eq!(identity.validator_binary_sha256, validator);
    assert_eq!(identity.test, qualification_test_name(CHECK_TEST_FN));
    assert_eq!(identity.network, network);
    assert_eq!(identity.launch, fixture_launch());
    let identity_with = |commit: String, validator: String, network: QualificationNetworkV1| {
        identity_of(
            CHECK_TEST_FN,
            commit,
            &binary,
            validator,
            network,
            fixture_launch(),
        )
    };
    assert!(identity_with("C".repeat(40), validator.clone(), network.clone()).is_err());
    assert!(identity_with("c".repeat(40), "x".repeat(64), network.clone()).is_err());
    let mut unrelated = network;
    unrelated.network_id = network_hex(&network_id_of_genesis(Hash::new(b"another genesis")));
    assert!(identity_with("c".repeat(40), validator, unrelated).is_err());
}

#[test]
fn network_record_recomputes_its_identifier_from_the_genesis_hash() {
    let genesis = Hash::new(b"aps-qualification-genesis");
    let network_id = network_id_of_genesis(genesis);
    assert_eq!(
        network_id,
        NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(genesis))
    );
    let record = network_record("chain".to_owned(), genesis, network_id).expect("record");
    assert_eq!(record.genesis_block_hash, hash_hex(&genesis));
    assert_eq!(record.network_id, network_hex(&network_id));
    assert!(network_record_recomputes(&record));
    let other = network_id_of_genesis(Hash::new(b"another genesis"));
    assert!(network_record("chain".to_owned(), genesis, other).is_err());
    assert!(network_record(String::new(), genesis, network_id).is_err());
    let edits: [fn(&mut QualificationNetworkV1); 4] = [
        |record| record.chain_id.clear(),
        |record| record.network_id = "0".repeat(64),
        |record| record.genesis_block_hash = record.genesis_block_hash.to_uppercase(),
        // An unmarked hash is not an Iroha hash, whatever it would derive.
        |record| record.genesis_block_hash.replace_range(62..64, "00"),
    ];
    for edit in edits {
        let mut edited = record.clone();
        edit(&mut edited);
        assert!(!network_record_recomputes(&edited), "{edited:?}");
    }
}

#[test]
fn sdk_error_status_reads_only_the_exact_fetch_failure_text() {
    assert_eq!(sdk_error_status(STALE_POLICY_ERROR_TEXT), Some(404));
    let text = |status: &str| {
        format!("{CAPSULE_FETCH_STATUS_PREFIX}{status}{CAPSULE_FETCH_STATUS_SUFFIX}")
    };
    assert_eq!(sdk_error_status(&text("403 Forbidden")), Some(403));
    assert_eq!(sdk_error_status(&text("401 Unauthorized")), Some(401));
    assert_eq!(sdk_error_status(&text("503")), Some(503));
    for malformed in [
        text("40 Not Found"),
        text("4040 Not Found"),
        text("x04 Not Found"),
        text(""),
        format!("other: {}", text("404 Not Found")),
        text("404 Not Found").replace("; expected 200 OK", "; expected 202 Accepted"),
        "private-settlement auditor capsule fetch failed: invalid JSON response".to_owned(),
    ] {
        assert_eq!(sdk_error_status(&malformed), None, "{malformed}");
    }
    let refusal = endpoint_refusal(2, STALE_POLICY_ERROR_TEXT.to_owned());
    assert!(refusal.refused && refusal.status == STALE_POLICY_STATUS);
    assert_eq!(refusal.status_source, STALE_POLICY_STATUS_SOURCE);
    assert!(refusal_is_stale_unavailable(&refusal, 2));
    assert!(!refusal_is_stale_unavailable(&refusal, 1));
    let signature_refusal = endpoint_refusal(2, text("403 Forbidden"));
    assert_eq!(signature_refusal.status, 403);
    assert!(!refusal_is_stale_unavailable(&signature_refusal, 2));
    let unparsed = endpoint_refusal(0, "transport error".to_owned());
    assert_eq!(unparsed.status, 0);
    assert!(!refusal_is_stale_unavailable(&unparsed, 0));
}

#[test]
fn receipt_root_is_created_owner_only_and_must_start_empty() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let root = directory.path().join("receipt");
    prepare_receipt_root(&root).expect("fresh root");
    assert_eq!(
        fs::metadata(&root).unwrap().permissions().mode() & 0o777,
        0o700
    );
    prepare_receipt_root(&root).expect("empty root is reusable");
    fs::write(root.join("left-over.json"), b"{}").unwrap();
    assert!(prepare_receipt_root(&root).is_err());
}

#[test]
fn writer_requires_a_fresh_owner_only_directory() {
    let directory = tempfile::tempdir().expect("temporary directory");
    fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o755)).unwrap();
    assert!(require_fresh_receipt_root(directory.path()).is_err());
    fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();
    assert!(require_fresh_receipt_root(directory.path()).is_ok());
    fs::write(directory.path().join("left-over.json"), b"{}").unwrap();
    assert!(require_fresh_receipt_root(directory.path()).is_err());
}

#[test]
fn pool_frontier_helpers_follow_the_core_namespace() {
    let pool_id = PrivacyPoolIdV1::new(fixture_bytes(b"pool", &[0x77]));
    let namespace = pool_namespace(pool_id).expect("namespace");
    let origin = [
        PrivacyCommitmentV1::new(fixture_bytes(b"a", &[])),
        PrivacyCommitmentV1::new(fixture_bytes(b"b", &[])),
    ];
    let frontier = build_proof_managed_frontier_v1(namespace, &origin).expect("origin frontier");
    let outputs = [PrivacyCommitmentV1::new(fixture_bytes(b"c", &[]))];
    let after = append_outputs(namespace, &frontier, &outputs).expect("append");
    assert_eq!((frontier.tree_size, after.tree_size), (2, 3));
    assert_ne!(after.root, frontier.root);
    let row = PrivateSettlementPoolStateV1 {
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        route: iroha_test_samples::private_settlement::finalization_route_v1(1),
        pool_id,
        restricted_pool_policy_digest: Hash::new(b"governance"),
        epoch: 2,
        root: after.root,
        tree_size: after.tree_size,
        leaf: after.leaf,
        ommers: after.ommers.clone(),
    };
    assert!(row_matches(&row, &after, 2));
    assert!(!row_matches(&row, &after, 3));
    assert!(!row_matches(&row, &frontier, 2));
    let other_pool = pool_namespace(PrivacyPoolIdV1::new(fixture_bytes(b"pool", &[0x78])))
        .expect("other namespace");
    let elsewhere = build_proof_managed_frontier_v1(other_pool, &origin).expect("other frontier");
    assert_ne!(elsewhere.root, frontier.root);
    assert_eq!(
        route_hex(&row.route).expect("route hex"),
        hex::encode(norito::encode_canonical(&row.route).unwrap())
    );
}

#[test]
fn fixture_capsules_have_the_measured_canonical_lengths() {
    let receipt = mixed_fixture_receipt(0x30).expect("fixture receipt");
    let index = load_index(&receipt.root).expect("fixture index");
    let lengths = index.settlements[0]
        .legs
        .iter()
        .map(|leg| leg.capsule_norito_bytes)
        .collect::<Vec<_>>();
    assert_eq!(
        lengths,
        [
            KIB16_CAPSULE_NORITO_BYTES,
            KIB64_CAPSULE_NORITO_BYTES,
            KIB16_CAPSULE_NORITO_BYTES
        ]
    );
}

/// Check the synthetic view against the actual hybrid sealer for each pinned class.
/// Seal a wallet-authorized opening on the fixture routes. This checks the wire
/// length independently of proof generation or the outcome of a settlement.
#[test]
fn fixture_capsules_match_sealed_canonical_frames_for_every_pinned_class() -> Result<()> {
    use PrivateSettlementCapsulePaddingV1::{KiB16, KiB64, KiB256};

    let network = fixture_network(0x30)?;
    let classes = [KiB16, KiB64, KiB256];
    let specs = fixture_specs(&network, 0x30, classes)?;
    let routes: Vec<_> = network
        .committees
        .iter()
        .map(|c| c.authority.route)
        .collect();
    let governed = governed_legs_with_classes(
        &routes,
        FIXTURE_FIRST.authority_context,
        FIXTURE_FIRST.expiry,
        &classes,
    )?;
    let manifest = proof_manifest(
        network.network_id,
        FIXTURE_FIRST.authority_context,
        FIXTURE_FIRST.expiry,
        &governed,
    )?;
    let settlement = fixture_settlement(&network, &specs, 0x30, FIXTURE_FIRST, None)?;
    assert_eq!(settlement.legs.len(), LEG_COUNT);
    for (index, (leg, expected)) in settlement
        .legs
        .iter()
        .zip([
            KIB16_CAPSULE_NORITO_BYTES,
            KIB64_CAPSULE_NORITO_BYTES,
            KIB256_CAPSULE_NORITO_BYTES,
        ])
        .enumerate()
    {
        let fixture = &leg.view.audit_capsule;
        fixture.validate_against(&leg.policy)?;
        assert_eq!(canonical_len(&fixture.wrapped_deks[0].auditor_id), Some(98));
        let owner = &governed[index];
        let data = default_private_settlement_leg_data(index);
        let staged = stage_leg_with_private_data(
            index,
            owner.clone(),
            &manifest,
            network.committees[index].authority.digest()?,
            &data,
        )?;
        let mut sealed = staged.capsule;
        sealed.validate_against(&owner.policy)?;
        assert_eq!(
            sealed.ciphertext.len(),
            leg.policy.body.capsule_padding.ciphertext_bytes()
        );
        assert_eq!(canonical_len(&sealed), Some(expected));
        assert_eq!(canonical_len(fixture), Some(expected));
        assert_eq!(capsule_size_reference(&leg.policy), Some(expected));

        assert!(sealed.ciphertext.pop().is_some());
        assert!(sealed.validate_against(&owner.policy).is_err());
        assert_ne!(canonical_len(&sealed), Some(expected));
    }
    Ok(())
}

#[test]
fn mixed_class_fixture_receipt_passes_every_check() {
    let receipt = mixed_fixture_receipt(0x10).expect("fixture receipt");
    let outcome = check_qualification_receipt(&receipt.root, Some(&receipt.run_record));
    assert!(outcome.passed(), "{}", describe_failures(&outcome.failures));
    let index = load_index(&receipt.root).expect("fixture index");
    let classes = index.settlements[0]
        .legs
        .iter()
        .map(|leg| leg.class.as_str())
        .collect::<Vec<_>>();
    assert_eq!(classes, ["KiB16", "KiB64", "KiB16"]);
    let line = check_report_line(
        CheckerIdentityV1 {
            commit: "1".repeat(40),
            test_binary_sha256: sha256_hex(b"checker"),
            test: qualification_test_name(CHECK_TEST_FN),
        },
        &outcome,
    )
    .expect("report line");
    assert!(line.starts_with("APS_QUALIFICATION_CHECK_V1 {"));
    assert!(line.contains("\"result\":\"pass\""));
    assert!(line.contains(OFFLINE_AVAILABILITY_SIGNATURE));
    for (item, _) in NOT_CHECKED_OFFLINE {
        assert!(line.contains(item), "{item} missing from the report");
    }
}

#[test]
fn rotation_fixture_receipt_passes_every_check() {
    let fixture = RotationFixture::new(0x10).expect("rotation fixture");
    let receipt = fixture.write().expect("fixture receipt");
    let outcome = check_qualification_receipt(&receipt.root, Some(&receipt.run_record));
    assert!(outcome.passed(), "{}", describe_failures(&outcome.failures));
    let index = load_index(&receipt.root).expect("fixture index");
    assert!(network_record_recomputes(&index.network));
    assert!(
        index
            .settlements
            .iter()
            .all(|settlement| settlement.network_id == index.network.network_id)
    );
    let read = index.historical_read.expect("historical read");
    assert_ne!(read.historical_policy_digest, read.access_policy_digest);
    assert_eq!(
        read.access_with_current_policy
            .iter()
            .map(|view| view.endpoint)
            .collect::<Vec<_>>(),
        [0, 1, 2, 3]
    );
    assert!(
        read.access_with_stale_policy
            .iter()
            .enumerate()
            .all(|(endpoint, refusal)| refusal_is_stale_unavailable(refusal, endpoint))
    );
    assert!(read.quorum_with_stale_policy_refused);
    assert_eq!(
        read.records
            .keys()
            .map(String::as_str)
            .collect::<BTreeSet<_>>(),
        RecordKind::HISTORICAL
            .iter()
            .map(|kind| kind.name())
            .collect::<BTreeSet<_>>()
    );
    let chain = index.pool_chain.expect("pool chain");
    let spends = chain
        .spends
        .iter()
        .map(|spend| {
            (
                spend.anchor_epoch,
                spend.tree_size_before,
                spend.tree_size_after,
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(spends, [(1, 2, 5), (2, 5, 8)]);
    assert_eq!(chain.spends[0].anchor_root, chain.origin_root);
    assert_eq!(chain.head_after_rotation.epoch, 2);
    assert_eq!(chain.spends[1].anchor_root, chain.head_after_rotation.root);
    assert_eq!(chain.committed_frontier_after.epoch, 3);
    assert!(chain.fresh_nullifiers && chain.one_time_recipient_identifiers);
    assert_eq!(
        chain
            .cuts
            .iter()
            .map(|cut| cut.point.as_str())
            .collect::<Vec<_>>(),
        CUT_POINTS
    );
}

#[test]
fn receipt_line_is_one_canonical_json_object() {
    let digest = sha256_hex(b"receipt");
    assert_eq!(
        receipt_line(&digest).expect("receipt line"),
        format!("APS_QUALIFICATION_RECEIPT_V1 {{\"receipt_sha256\":\"{digest}\"}}")
    );
}

#[test]
fn record_check_without_a_run_record_skips_only_run_identity() {
    let receipt = mixed_fixture_receipt(0x10).expect("fixture receipt");
    let copy = copy_receipt(&receipt.root, &receipt.run_record).expect("copy");
    apply_mutation(
        &copy,
        Mutation::WrongRunIdentity,
        MutationSources::default(),
    )
    .expect("mutation");
    assert!(check_qualification_receipt(&copy.root, None).passed());
    let outcome = check_qualification_receipt(&copy.root, Some(&copy.run_record));
    assert!(refused_with(&outcome, CheckCode::RunIdentity));
}

/// Two directories standing in for TMPDIR and its override. Each holds a harness-named network
/// directory and a foreign one; TMPDIR's network directory holds a nested harness-named one.
struct LaunchDirs {
    _tmpdir: tempfile::TempDir,
    _other: tempfile::TempDir,
    tmpdir: PathBuf,
    other: PathBuf,
}

fn launch_dirs() -> LaunchDirs {
    let tmpdir = tempfile::tempdir().expect("TMPDIR stand-in");
    let other = tempfile::tempdir().expect("override stand-in");
    for base in [tmpdir.path(), other.path()] {
        fs::create_dir(base.join(format!("{NETWORK_DIR_PREFIX}a"))).expect("network directory");
        fs::create_dir(base.join("foreign")).expect("foreign directory");
    }
    fs::create_dir(
        tmpdir
            .path()
            .join(format!("{NETWORK_DIR_PREFIX}a"))
            .join(format!("{NETWORK_DIR_PREFIX}b")),
    )
    .expect("nested network directory");
    LaunchDirs {
        tmpdir: tmpdir.path().to_path_buf(),
        other: other.path().to_path_buf(),
        _tmpdir: tmpdir,
        _other: other,
    }
}

fn canonical_string(path: &Path) -> String {
    fs::canonicalize(path)
        .expect("canonical path")
        .into_os_string()
        .into_string()
        .expect("UTF-8 path")
}

#[test]
fn network_dir_rule_is_an_exact_direct_child_string() {
    let child = format!("/base/{NETWORK_DIR_PREFIX}x");
    assert!(is_network_dir_under("/base", &child));
    assert!(!is_network_dir_under("/base/", &child));
    assert!(!is_network_dir_under(
        "base",
        &format!("base/{NETWORK_DIR_PREFIX}x")
    ));
    assert!(!is_network_dir_under(
        "/base",
        &format!("/base/{NETWORK_DIR_PREFIX}")
    ));
    assert!(!is_network_dir_under(
        "/base",
        &format!("/base/{NETWORK_DIR_PREFIX}x/")
    ));
    assert!(!is_network_dir_under(
        "/base",
        &format!("/base/a/{NETWORK_DIR_PREFIX}x")
    ));
    assert!(!is_network_dir_under(
        "/base",
        &format!("/base2/{NETWORK_DIR_PREFIX}x")
    ));
    assert!(!is_network_dir_under("/base", "/base/foreign"));
    // A path prefix alone admits nested paths; the rule refuses a network directory inside one.
    assert!(!is_network_dir_under(
        "/base",
        &format!("/base/{NETWORK_DIR_PREFIX}x/{NETWORK_DIR_PREFIX}y")
    ));
}

#[test]
fn launch_record_accepts_a_harness_child_of_tmpdir_or_of_its_override() {
    let dirs = launch_dirs();
    let network = format!("{NETWORK_DIR_PREFIX}a");
    let launch = launch_record(&dirs.tmpdir, None, &dirs.tmpdir.join(&network))
        .expect("a network directory under TMPDIR");
    assert_eq!(
        launch,
        QualificationLaunchV1 {
            tmpdir: canonical_string(&dirs.tmpdir),
            network_tmp_dir: None,
            network_dir: canonical_string(&dirs.tmpdir.join(&network)),
        }
    );
    let launch = launch_record(&dirs.tmpdir, Some(&dirs.other), &dirs.other.join(&network))
        .expect("a network directory under the override");
    assert_eq!(launch.network_tmp_dir, Some(canonical_string(&dirs.other)));
    let json = String::from_utf8(canonical_harness_json_bytes(&fixture_launch()).expect("JSON"))
        .expect("UTF-8 JSON");
    assert!(json.contains("\"network_tmp_dir\":null"), "{json}");
}

#[test]
fn launch_record_refuses_a_network_directory_outside_its_base() {
    let dirs = launch_dirs();
    let network = format!("{NETWORK_DIR_PREFIX}a");
    assert!(launch_record(&dirs.tmpdir, None, &dirs.other.join(&network)).is_err());
    let nested = dirs
        .tmpdir
        .join(&network)
        .join(format!("{NETWORK_DIR_PREFIX}b"));
    assert!(launch_record(&dirs.tmpdir, None, &nested).is_err());
}

#[test]
fn launch_record_refuses_a_directory_without_the_harness_prefix() {
    let dirs = launch_dirs();
    assert!(launch_record(&dirs.tmpdir, None, &dirs.tmpdir.join("foreign")).is_err());
}

#[test]
fn launch_record_refuses_tmpdir_as_the_base_when_the_override_is_set() {
    let dirs = launch_dirs();
    let under_tmpdir = dirs.tmpdir.join(format!("{NETWORK_DIR_PREFIX}a"));
    assert!(launch_record(&dirs.tmpdir, Some(&dirs.other), &under_tmpdir).is_err());
}

/// The check of a copy of the governed mixed fixture after `change` rewrote the copy's run
/// record or index (the run record's receipt digest is restated).
fn launch_changed_outcome(
    change: impl FnOnce(&ReceiptCopy, &mut QualificationReceiptV1) -> Result<()>,
) -> CheckOutcome {
    let receipt = mixed_fixture_receipt(0x10).expect("fixture receipt");
    let copy = copy_receipt(&receipt.root, &receipt.run_record).expect("copy");
    let mut index = load_index(&copy.root).expect("fixture index");
    change(&copy, &mut index).expect("change");
    store_index(&copy, &index).expect("restated index");
    check_qualification_receipt(&copy.root, Some(&copy.run_record))
}

#[test]
fn run_identity_refuses_a_run_record_with_another_tmpdir() {
    let unchanged = launch_changed_outcome(|_, _| Ok(()));
    assert!(
        unchanged.passed(),
        "{}",
        describe_failures(&unchanged.failures)
    );
    let outcome = launch_changed_outcome(|copy, _| {
        let mut run: QualificationRunRecordV1 = norito::json::from_slice(
            &read_bounded_regular_file(&copy.run_record, MAX_INDEX_BYTES)?,
        )?;
        run.tmpdir = "/fixture/other-tmp".to_owned();
        fs::write(&copy.run_record, canonical_harness_json_bytes(&run)?)?;
        Ok(())
    });
    assert!(
        refused_with(&outcome, CheckCode::RunIdentity),
        "{}",
        describe_failures(&outcome.failures)
    );
}

#[test]
fn run_identity_refuses_a_network_base_moved_by_the_override() {
    let outcome = launch_changed_outcome(|_, index| {
        index.launch.network_tmp_dir = Some(index.launch.tmpdir.clone());
        Ok(())
    });
    assert!(
        refused_with(&outcome, CheckCode::RunIdentity),
        "{}",
        describe_failures(&outcome.failures)
    );
}

#[test]
fn run_identity_refuses_a_network_directory_outside_tmpdir() {
    let outcome = launch_changed_outcome(|_, index| {
        index.launch.network_dir = format!("/fixture/elsewhere/{NETWORK_DIR_PREFIX}fixture");
        Ok(())
    });
    assert!(
        refused_with(&outcome, CheckCode::RunIdentity),
        "{}",
        describe_failures(&outcome.failures)
    );
}

#[test]
fn run_identity_refuses_a_network_directory_nested_below_tmpdir() {
    let outcome = launch_changed_outcome(|_, index| {
        index.launch.network_dir = format!(
            "{}/{NETWORK_DIR_PREFIX}fixture/{NETWORK_DIR_PREFIX}nested",
            index.launch.tmpdir
        );
        Ok(())
    });
    assert!(
        refused_with(&outcome, CheckCode::RunIdentity),
        "{}",
        describe_failures(&outcome.failures)
    );
}

#[test]
fn check_refuses_a_checker_at_another_commit() {
    let receipt = mixed_fixture_receipt(0x10).expect("fixture receipt");
    let matching = fixture_checker(&receipt.root, CHECK_TEST_FN);
    let passed = check_receipt_as(&matching, &receipt.root, &receipt.run_record);
    assert!(passed.passed(), "{}", describe_failures(&passed.failures));
    let other = CheckerIdentityV1 {
        commit: "2".repeat(40),
        ..matching
    };
    let outcome = check_receipt_as(&other, &receipt.root, &receipt.run_record);
    assert!(
        refused_with(&outcome, CheckCode::RunIdentity),
        "{}",
        describe_failures(&outcome.failures)
    );
}

#[test]
fn check_refuses_a_checker_of_another_test_executable() {
    let receipt = mixed_fixture_receipt(0x10).expect("fixture receipt");
    let other = CheckerIdentityV1 {
        test_binary_sha256: sha256_hex(b"another checker executable"),
        ..fixture_checker(&receipt.root, CHECK_TEST_FN)
    };
    let outcome = check_receipt_as(&other, &receipt.root, &receipt.run_record);
    assert!(
        refused_with(&outcome, CheckCode::RunIdentity),
        "{}",
        describe_failures(&outcome.failures)
    );
}

#[test]
fn in_harness_leg_verification_refuses_a_substituted_certificate() {
    let network = fixture_network(0x50).expect("network");
    let specs = fixture_specs(
        &network,
        0x50,
        [PrivateSettlementCapsulePaddingV1::KiB16; 3],
    )
    .expect("specs");
    let settlement =
        fixture_settlement(&network, &specs, 0x50, FIXTURE_FIRST, None).expect("settlement");
    let leg = &settlement.legs[0];
    let other = &settlement.legs[1].availability;
    assert!(
        verify_leg_in_harness(
            &settlement.manifest,
            0,
            &settlement.authorities[0],
            other,
            leg
        )
        .is_err()
    );
    assert!(
        verify_leg_in_harness(
            &settlement.manifest,
            0,
            &settlement.authorities[1],
            &leg.availability,
            leg
        )
        .is_err()
    );
    assert!(
        verify_prepare_barrier_in_harness(
            &settlement.manifest,
            &settlement.authorities,
            &settlement.barrier
        )
        .is_ok()
    );
}

#[test]
fn substitution_codes_follow_network_then_policy_then_chain() {
    let fixture = RotationFixture::new(0x60).expect("rotation fixture");
    let receipt = fixture.write().expect("fixture receipt");
    let index = load_index(&receipt.root).expect("index");
    let mut source = index.settlements[1].clone();
    assert_eq!(substitution_code(&index, &source), CheckCode::PoolChain);
    source.legs[1].audit_policy_digest = "0".repeat(64);
    assert_eq!(
        substitution_code(&index, &source),
        CheckCode::RevisionBinding
    );
    source.network_id = "f".repeat(64);
    assert_eq!(substitution_code(&index, &source), CheckCode::LegBinding);
    assert!(source_settlement(&index, 1).is_ok() && source_settlement(&index, 2).is_err());
}

#[test]
fn chain_freshness_refuses_a_repeated_nullifier_or_recipient() {
    let fixture = RotationFixture::new(0x70).expect("rotation fixture");
    let receipt = fixture.write().expect("fixture receipt");
    let index = load_index(&receipt.root).expect("index");
    let read = |settlement: usize| {
        let reference = &index.settlements[settlement].records[RecordKind::Receipt.name()];
        decode_exact::<PrivateSettlementReceiptV1>(
            &fs::read(receipt.root.join(&reference.file)).unwrap(),
        )
        .unwrap()
    };
    let (first, second) = (read(0), read(1));
    assert_eq!(chain_freshness(&first, &second), (true, true));
    let mut replayed = second.clone();
    replayed.legs[1].delta.nullifiers[0] = first.legs[1].delta.nullifiers[0];
    assert!(!chain_freshness(&first, &replayed).0);
    let mut repeated = second;
    repeated.legs[0].delta.encrypted_outputs[0].recipient =
        first.legs[2].delta.encrypted_outputs[0].recipient;
    assert!(!chain_freshness(&first, &repeated).1);
}

#[test]
fn rotation_attempts_outside_the_rules_fail_revision_binding() {
    let edits: [fn(&mut Vec<QualificationRotationAttemptV1>); 5] = [
        |attempts| {
            let first = attempts[0].clone();
            attempts.splice(0..0, std::iter::repeat_n(first, ROTATION_MAX_ATTEMPTS));
        },
        |attempts| attempts[1].executed_height += 1,
        |attempts| attempts[0].executed_height = attempts[0].target_height,
        |attempts| attempts[0].message = "another message".to_owned(),
        |attempts| attempts.swap(0, 1),
    ];
    for edit in edits {
        let outcome = edited_rotation_outcome(|index| {
            edit(&mut index.rotation.as_mut().expect("rotation").attempts);
        });
        assert!(
            refused_with(&outcome, CheckCode::RevisionBinding),
            "{}",
            describe_failures(&outcome.failures)
        );
    }
}

#[test]
fn historical_read_without_every_paired_refusal_is_refused_at_its_stage() {
    let forbidden =
        format!("{CAPSULE_FETCH_STATUS_PREFIX}403 Forbidden{CAPSULE_FETCH_STATUS_SUFFIX}");
    let edits: [(fn(&mut QualificationHistoricalReadIndexV1), CheckCode); 9] = [
        (
            |read| {
                read.access_with_stale_policy.pop();
            },
            CheckCode::Coverage,
        ),
        (
            |read| {
                read.access_with_current_policy.pop();
            },
            CheckCode::Coverage,
        ),
        (
            |read| read.access_with_current_policy.swap(0, 1),
            CheckCode::Recompute,
        ),
        (
            |read| read.access_with_stale_policy.swap(0, 1),
            CheckCode::RevisionBinding,
        ),
        (
            |read| read.access_with_stale_policy[2].refused = false,
            CheckCode::RevisionBinding,
        ),
        (
            |read| read.access_with_stale_policy[1].status_source = "reject_code".to_owned(),
            CheckCode::RevisionBinding,
        ),
        (
            |read| read.quorum_with_stale_policy_refused = false,
            CheckCode::RevisionBinding,
        ),
        (
            |read| read.decryption_key.current_revision_decryption_refused = false,
            CheckCode::RevisionBinding,
        ),
        (
            |read| read.access_with_stale_policy[3].error_text.push(' '),
            CheckCode::RevisionBinding,
        ),
    ];
    for (edit, code) in edits {
        let outcome = edited_rotation_outcome(|index| {
            edit(index.historical_read.as_mut().expect("historical read"));
        });
        assert!(
            refused_with(&outcome, code),
            "expected {}: {}",
            code.as_str(),
            describe_failures(&outcome.failures)
        );
    }
    // A signature refusal (401 or 403) is another cause than the stale access policy.
    let outcome = edited_rotation_outcome(|index| {
        let refusal = &mut index
            .historical_read
            .as_mut()
            .expect("historical read")
            .access_with_stale_policy[0];
        *refusal = endpoint_refusal(refusal.endpoint, forbidden.clone());
    });
    assert!(refused_with(&outcome, CheckCode::RevisionBinding));
}

#[test]
fn receipt_network_other_than_the_settlements_fails_leg_binding() {
    let edits: [fn(&mut QualificationNetworkV1); 3] = [
        |network| {
            network.network_id = network_hex(&network_id_of_genesis(Hash::new(b"another genesis")));
        },
        |network| {
            let genesis = Hash::new(b"another genesis");
            network.genesis_block_hash = hash_hex(&genesis);
            network.network_id = network_hex(&network_id_of_genesis(genesis));
        },
        |network| network.chain_id.clear(),
    ];
    for edit in edits {
        let outcome = edited_rotation_outcome(|index| edit(&mut index.network));
        assert!(
            refused_with(&outcome, CheckCode::LegBinding),
            "{}",
            describe_failures(&outcome.failures)
        );
    }
}

#[test]
fn rotation_applied_away_from_its_activation_height_fails_pool_chain() {
    let outcome = edited_rotation_outcome(|index| {
        let attempts = &mut index.rotation.as_mut().expect("rotation").attempts;
        let applied = attempts.last_mut().expect("applied attempt");
        applied.target_height -= 1;
        applied.executed_height -= 1;
    });
    assert!(
        refused_with(&outcome, CheckCode::PoolChain),
        "{}",
        describe_failures(&outcome.failures)
    );
}

#[test]
fn endpoint_views_must_come_from_their_roster_position() {
    let fixture = RotationFixture::new(0x24).expect("rotation fixture");
    let position = usize::from(ROTATED_ORDINAL);
    let committee = &fixture.network.committees[position];
    let first = fixture.first_settlement().expect("first settlement");
    let mut view = first.legs[position].view.clone();
    for (endpoint, key) in committee.keys.iter().enumerate() {
        sign_fixture_view(&mut view, first.manifest.legs[position].payload_digest, key)
            .expect("signed view");
        for candidate in 0..committee.keys.len() {
            assert_eq!(
                responder_is_endpoint(&view, &committee.authority, candidate),
                candidate == endpoint
            );
        }
    }
    assert!(!responder_is_endpoint(
        &view,
        &committee.authority,
        committee.keys.len()
    ));
}

#[test]
fn misordered_cut_heights_and_second_input_fail_pool_chain() {
    let edits: [fn(&mut QualificationPoolChainIndexV1); 4] = [
        |chain| chain.cuts[1].height = FIXTURE_ROTATION_HEIGHT - 1,
        |chain| chain.cuts[0].height += 1,
        |chain| chain.cuts[2].cut_verification.height += 1,
        |chain| chain.second_input.path_root_equals_current_root = false,
    ];
    for edit in edits {
        let outcome = edited_rotation_outcome(|index| {
            edit(index.pool_chain.as_mut().expect("pool chain"));
        });
        assert!(
            refused_with(&outcome, CheckCode::PoolChain),
            "{}",
            describe_failures(&outcome.failures)
        );
    }
}

#[test]
fn n1_borrowed_leg_approval_and_acknowledgement_fail_leg_binding() {
    assert_mutation_refused(Mutation::BorrowedLeg, CheckCode::LegBinding);
}

#[test]
fn n2_borrowed_leg_view_fails_leg_binding() {
    assert_mutation_refused(Mutation::BorrowedView, CheckCode::LegBinding);
}

#[test]
fn n3_borrowed_run_certificate_fails_leg_binding() {
    assert_mutation_refused(Mutation::BorrowedRun, CheckCode::LegBinding);
}

#[test]
fn n4_borrowed_revision_view_fails_leg_binding() {
    assert_mutation_refused(Mutation::BorrowedRevision, CheckCode::LegBinding);
}

#[test]
fn n5_missing_leg_fails_coverage() {
    assert_mutation_refused(Mutation::MissingLeg, CheckCode::Coverage);
}

#[test]
fn n6_duplicate_leg_fails_coverage() {
    assert_mutation_refused(Mutation::DuplicateLeg, CheckCode::Coverage);
}

#[test]
fn n7_changed_listed_digest_fails_file_digest() {
    assert_mutation_refused(Mutation::ChangedDigest, CheckCode::FileDigest);
}

#[test]
fn n8_changed_record_byte_fails_decode() {
    assert_mutation_refused(Mutation::ChangedRecordBytes, CheckCode::Decode);
}

#[test]
fn n8_changed_record_signature_fails_reverify() {
    assert_mutation_refused(Mutation::ChangedRecordSignature, CheckCode::Reverify);
}

#[test]
fn n9_missing_file_fails_missing_record() {
    assert_mutation_refused(Mutation::MissingFile, CheckCode::MissingRecord);
}

#[test]
fn n10_wrong_run_identity_fails_run_identity() {
    assert_mutation_refused(Mutation::WrongRunIdentity, CheckCode::RunIdentity);
}

#[test]
fn n11_broken_chain_fails_pool_chain() {
    assert_mutation_refused(Mutation::BrokenChain, CheckCode::PoolChain);
}

#[test]
fn n12_fresh_pool_substitute_fails_pool_chain() {
    assert_mutation_refused(Mutation::FreshPoolSubstitute, CheckCode::PoolChain);
}

#[test]
fn n13_altered_head_fails_pool_chain() {
    assert_mutation_refused(Mutation::AlteredHead, CheckCode::PoolChain);
}

#[test]
fn n14_substituted_origin_fails_pool_chain() {
    assert_mutation_refused(Mutation::SubstitutedOrigin, CheckCode::PoolChain);
}

#[test]
fn mutation_self_test_refuses_every_mutation_of_both_cases() {
    let mixed = mixed_fixture_receipt(0x10).expect("mixed fixture");
    let other_mixed = mixed_fixture_receipt(0x20).expect("other mixed fixture");
    let (all_refused, rows) = run_mutation_self_test(
        &mixed.root,
        &mixed.run_record,
        &fixture_checker(&mixed.root, SELF_TEST_FN),
        MutationSources {
            other_run: Some(&other_mixed.root),
            ..MutationSources::default()
        },
    )
    .expect("mixed self-test");
    let failed = |rows: &[SelfTestRowV1]| {
        rows.iter()
            .filter(|row| !row.refused)
            .map(|row| row.mutation.clone())
            .collect::<Vec<_>>()
    };
    assert!(all_refused, "mixed: {:?}", failed(&rows));
    assert_eq!(
        rows.len(),
        Mutation::ALL
            .iter()
            .filter(|mutation| !mutation.rotation_only())
            .count()
    );

    // The real-run shape: another rotation run (here on another network) and a mixed-class run.
    let rotation = RotationFixture::new(0x10)
        .and_then(|fixture| fixture.write())
        .expect("rotation fixture receipt");
    let other_rotation = RotationFixture::new(0x20)
        .and_then(|fixture| fixture.write())
        .expect("other rotation fixture");
    let sources = MutationSources {
        other_run: Some(&other_rotation.root),
        broken_chain: Some(SettlementSource {
            root: &other_rotation.root,
            settlement: 1,
        }),
        fresh_pool: Some(SettlementSource {
            root: &mixed.root,
            settlement: 0,
        }),
    };
    let index = load_index(&rotation.root).expect("rotation index");
    assert_eq!(
        expected_code(Mutation::BrokenChain, &index, sources).expect("N11 code"),
        CheckCode::LegBinding
    );
    assert_eq!(
        expected_code(Mutation::FreshPoolSubstitute, &index, sources).expect("N12 code"),
        CheckCode::RevisionBinding
    );
    let (all_refused, rows) = run_mutation_self_test(
        &rotation.root,
        &rotation.run_record,
        &fixture_checker(&rotation.root, SELF_TEST_FN),
        sources,
    )
    .expect("rotation self-test");
    assert!(all_refused, "rotation: {:?}", failed(&rows));
    assert_eq!(rows.len(), Mutation::ALL.len());
}

/// Three synthetic participant routes for the helper tests, as the parent's tests build them.
fn synthetic_routes() -> Vec<PrivateSettlementRouteV1> {
    (1..=3_u32)
        .map(|id| PrivateSettlementRouteV1 {
            dataspace_id: DataSpaceId::new(u64::from(id)),
            lane_id: LaneId::new(id),
            lane_incarnation: hash(u8::try_from(id).expect("route seed fits u8")),
        })
        .collect()
}

/// The synthetic network identifier of the parent's tests.
fn synthetic_network_id() -> NetworkId {
    NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(hash(0xF8)))
}

#[test]
fn synthetic_helpers_are_three_distinct_routes_on_one_network() {
    let routes = synthetic_routes();
    assert_eq!(routes.len(), LEG_COUNT);
    assert!(routes.windows(2).all(|pair| pair[0] != pair[1]));
    assert_eq!(synthetic_network_id(), synthetic_network_id());
}

#[test]
fn qualification_shape_is_the_sixteen_process_n3_topology() {
    let shape = qualification_shape().expect("shape");
    assert_eq!(shape.process_count(), 16);
    assert_eq!(shape.global_validator_count(), 4);
    assert_eq!(shape.participant_validator_count(), 12);
}

#[test]
fn mixed_classes_put_the_large_class_on_the_middle_leg_only() {
    assert_eq!(MIXED_CLASSES.len(), LEG_COUNT);
    for (ordinal, class) in MIXED_CLASSES.iter().enumerate() {
        let expected = if ordinal == usize::from(ROTATED_ORDINAL) {
            PrivateSettlementCapsulePaddingV1::KiB64
        } else {
            PrivateSettlementCapsulePaddingV1::KiB16
        };
        assert_eq!(*class, expected);
    }
}

#[test]
fn rotation_rejection_message_reads_only_an_invariant_refusal() {
    let refusal = |message: &str| {
        eyre::Report::new(TransactionRejectionReason::Validation(
            ValidationFail::InstructionFailed(InstructionExecutionError::InvariantViolation(
                message.into(),
            )),
        ))
        .wrap_err("transaction rejected")
    };
    assert_eq!(
        rotation_rejection_message(&refusal(ROTATION_REJECTION_MESSAGE)).expect("refusal"),
        ROTATION_REJECTION_MESSAGE
    );
    assert_eq!(
        rotation_rejection_message(&refusal("another invariant")).expect("refusal"),
        "another invariant"
    );
    assert!(rotation_rejection_message(&eyre!("transport timeout")).is_err());
    assert!(
        rotation_rejection_message(&eyre::Report::new(TransactionRejectionReason::Validation(
            ValidationFail::NotPermitted("not permitted".to_owned()),
        )))
        .is_err()
    );
}

#[test]
fn note_tree_path_proves_the_accumulator_root_at_every_position() {
    let namespace = pool_namespace(PrivacyPoolIdV1::new(bytes(0x61))).expect("namespace");
    let commitments = (1..=9_u8)
        .map(|seed| PrivacyCommitmentV1::new(bytes(0x90 + seed)))
        .collect::<Vec<_>>();
    assert_ne!(note_tree_empty_leaf(), [0; 32]);
    assert_ne!(
        note_tree_node(0, &[1; 32], &[2; 32]),
        note_tree_node(1, &[1; 32], &[2; 32])
    );
    assert_ne!(
        note_tree_leaf(namespace, commitments[0]).expect("leaf"),
        note_tree_leaf(namespace, commitments[1]).expect("leaf")
    );
    for size in 1..=commitments.len() {
        let leaves = &commitments[..size];
        let frontier = build_proof_managed_frontier_v1(namespace, leaves).expect("frontier");
        for index in 0..size {
            let (root, path) = note_tree_path(namespace, leaves, index).expect("path");
            assert_eq!(PrivacyRootV1::new(root), frontier.root, "size {size}");
            let position = u32::try_from(index).expect("position");
            let commitment = leaves[index];
            assert_eq!(
                note_tree_root_from_path(namespace, commitment, position, &path).expect("root"),
                root
            );
            let mut flipped = path;
            flipped[0][0] ^= 1;
            assert_ne!(
                note_tree_root_from_path(namespace, commitment, position, &flipped).expect("root"),
                root
            );
            assert_ne!(
                note_tree_root_from_path(namespace, commitment, position ^ 1, &path).expect("root"),
                root
            );
        }
        assert!(note_tree_path(namespace, leaves, size).is_err());
    }
}

#[test]
fn rotated_revision_keeps_the_pool_and_advances_policy_epoch_and_class() {
    let expiry = 1_301;
    let governed = governed_legs(&synthetic_routes(), 301, expiry).expect("governance");
    let original = &governed[usize::from(ROTATED_ORDINAL)];
    let auditor = rotated_auditor(original, 340, expiry + 1).expect("auditor");
    let (new, old) = (&auditor.policy.body, &original.policy.body);
    assert_eq!(new.policy_id, old.policy_id);
    assert_eq!(new.dataspace_id, old.dataspace_id);
    assert_eq!(new.revision, old.revision + 1);
    assert!(new.key_epoch > old.key_epoch);
    assert_eq!(
        new.capsule_padding,
        PrivateSettlementCapsulePaddingV1::KiB64
    );
    assert_eq!(
        old.capsule_padding,
        PrivateSettlementCapsulePaddingV1::KiB16
    );
    assert_eq!(
        (new.activation_height, new.retirement_height),
        (340, Some(expiry + 1))
    );
    assert_ne!(auditor.policy.policy_digest, original.policy.policy_digest);
    assert_ne!(
        auditor.signing.public_key(),
        original.auditor_signing.public_key()
    );
    // APS-T09: a successor read needs the same stable auditor identity, so revision 2 keeps
    // revision 1's auditor ids and rotates both of each auditor's keys.
    let (new_auditors, old_auditors) = (&new.auditors, &old.auditors);
    assert_eq!(
        new_auditors
            .iter()
            .map(|auditor| &auditor.auditor_id)
            .collect::<Vec<_>>(),
        old_auditors
            .iter()
            .map(|auditor| &auditor.auditor_id)
            .collect::<Vec<_>>(),
        "revision 2 must keep revision 1's stable auditor identities"
    );
    for (new_auditor, old_auditor) in new_auditors.iter().zip(old_auditors) {
        assert_ne!(new_auditor.signing_key, old_auditor.signing_key);
        assert_ne!(new_auditor.encryption_key, old_auditor.encryption_key);
    }
    let rotated = rotated_governed_leg(original, &auditor, 345, expiry + 1).expect("rotated");
    let (new, old) = (&rotated.governance.body, &original.governance.body);
    assert_eq!(
        (
            new.route,
            new.pool_id,
            &new.asset_definition_id,
            new.asset_binding_salt,
            new.asset_binding_commitment
        ),
        (
            old.route,
            old.pool_id,
            &old.asset_definition_id,
            old.asset_binding_salt,
            old.asset_binding_commitment
        )
    );
    assert_eq!(rotated.route, original.route);
    assert_eq!(
        new.lifecycle.governance_revision,
        ROTATED_GOVERNANCE_REVISION
    );
    assert_eq!(
        (
            new.lifecycle.activation_height,
            new.lifecycle.retirement_height
        ),
        (345, Some(expiry + 1))
    );
    assert_eq!(new.audit_policy_digest, auditor.policy.policy_digest);
    assert_eq!(rotated.policy, auditor.policy);
    assert!(
        RotatePrivateSettlementPoolPolicyV1::from_restricted(
            original.governance.governance_digest,
            &rotated.governance,
        )
        .is_ok()
    );
    // The pool lifecycle cannot begin before its policy does.
    assert!(rotated_governed_leg(original, &auditor, 339, expiry + 1).is_err());
}

#[test]
fn governed_auditor_id_is_the_policy_entry_of_the_signing_key() {
    let expiry = 1_301;
    let governed = governed_legs(&synthetic_routes(), 301, expiry).expect("governance");
    let original = &governed[usize::from(ROTATED_ORDINAL)];
    let auditor = rotated_auditor(original, 340, expiry + 1).expect("auditor");
    let original_id = governed_auditor_id(&original.policy, original.auditor_signing.public_key())
        .expect("revision 1 auditor");
    assert_eq!(original_id, original.policy.body.auditors[0].auditor_id);
    let rotated_id = governed_auditor_id(&auditor.policy, auditor.signing.public_key())
        .expect("revision 2 auditor");
    assert_eq!(rotated_id, original_id);
    assert_ne!(
        rotated_id,
        AccountId::new(auditor.signing.public_key().clone())
    );
    // The retired key is no auditor of revision 2, and the new key none of revision 1.
    assert!(governed_auditor_id(&auditor.policy, original.auditor_signing.public_key()).is_err());
    assert!(governed_auditor_id(&original.policy, auditor.signing.public_key()).is_err());
}

#[test]
fn first_endpoint_below_names_the_first_unread_or_lagging_endpoint() {
    assert_eq!(first_endpoint_below(&[Some(7), Some(9), Some(7)], 7), None);
    assert_eq!(first_endpoint_below(&[], 7), None);
    assert_eq!(
        first_endpoint_below(&[Some(7), Some(6), None], 7),
        Some((1, Some(6)))
    );
    assert_eq!(
        first_endpoint_below(&[Some(8), None, Some(6)], 7),
        Some((1, None))
    );
}

#[test]
fn endpoint_height_timeout_names_the_endpoint_and_both_heights() {
    let lagging = EndpointHeightTimeout {
        endpoint: 2,
        url: "http://127.0.0.1:8082/".to_owned(),
        observed: Some(41),
        required: 42,
    };
    assert_eq!(
        lagging.to_string(),
        format!(
            "committee endpoint 2 (http://127.0.0.1:8082/) is at height 41, below the required 42 \
             within {FINALITY_TIMEOUT:?}"
        )
    );
    let unread = EndpointHeightTimeout {
        observed: None,
        ..lagging
    };
    assert!(
        unread
            .to_string()
            .contains("is at height unreadable, below")
    );
    let error = eyre::Report::from(unread.clone());
    assert_eq!(error.downcast_ref::<EndpointHeightTimeout>(), Some(&unread));
}

#[test]
fn changed_attestation_signatures_keep_their_suite_and_width_and_fail_verification() {
    // The settlement ML-DSA signer refuses anything but a framed settlement preimage.
    let body = [0x42; 40];
    let framed = [
        b"iroha:nexus:private-settlement:auditor-view-attestation:v1\0".as_slice(),
        &(body.len() as u64).to_le_bytes(),
        &body,
    ]
    .concat();
    let preimage = framed.as_slice();
    let ml_dsa = KeyPair::random_with_algorithm(iroha_crypto::Algorithm::MlDsa);
    assert!(fixture_member_signature(&ml_dsa, &body).is_err());
    for algorithm in [
        iroha_crypto::Algorithm::BlsNormal,
        iroha_crypto::Algorithm::MlDsa,
    ] {
        let key = KeyPair::random_with_algorithm(algorithm);
        let signature = fixture_member_signature(&key, preimage).expect("signature");
        signature
            .verify(key.public_key(), preimage)
            .expect("signed by key");

        let changed = with_changed_last_byte(&signature).expect("changed signature");
        assert_eq!(changed.suite(), signature.suite());
        assert_eq!(changed.as_bytes().len(), signature.as_bytes().len());
        assert_ne!(changed, signature);
        assert!(changed.verify(key.public_key(), preimage).is_err());
        assert_eq!(
            with_changed_last_byte(&changed).expect("restored signature"),
            signature
        );
    }
    let key = KeyPair::random_with_algorithm(iroha_crypto::Algorithm::BlsNormal);
    assert!(
        unsigned_attestation()
            .verify(key.public_key(), preimage)
            .is_err()
    );
}

#[test]
fn successor_policy_with_another_auditor_identity_fails_revision_binding() {
    // The writer runs `check_qualification_receipt` over every stage after run identity on the
    // receipt it has just written, so this receipt is refused there, and stage 6's APS-T09
    // refusal is its one failure.
    let fixture = RotationFixture::build(0x28, false).expect("rotation fixture");
    let Err(error) = fixture.write() else {
        panic!("a successor policy with another auditor identity must be refused");
    };
    assert_eq!(
        error.to_string(),
        format!(
            "qualification receipt failed its own record checks: {} s=None \
             l=Some({ROTATED_ORDINAL}): {SUCCESSOR_AUDITOR_IDENTITY_REFUSAL}",
            CheckCode::RevisionBinding.as_str()
        )
    );
}

#[test]
fn fresh_pools_are_disjoint_revision_one_kib16_and_fund_their_true_ordinal() {
    let routes = synthetic_routes();
    let network_id = synthetic_network_id();
    let expiry = 1_301;
    let a_legs = governed_legs(&routes, 301, expiry).expect("governance");
    let mut fresh_pools = Vec::new();
    for ordinal in [0, 2] {
        let leg = fresh_governed_leg(routes[ordinal], ordinal, 360, expiry).expect("fresh leg");
        let body = &leg.governance.body;
        assert_eq!(body.route, routes[ordinal]);
        assert!(a_legs.iter().all(|a| {
            a.governance.body.pool_id != body.pool_id
                && a.policy.body.policy_id != leg.policy.body.policy_id
                && a.auditor_signing.public_key() != leg.auditor_signing.public_key()
        }));
        assert_eq!(
            body.asset_definition_id,
            a_legs[ordinal].governance.body.asset_definition_id
        );
        assert_eq!(
            (
                leg.policy.body.revision,
                leg.policy.body.key_epoch,
                leg.policy.body.capsule_padding
            ),
            (1, 1, PrivateSettlementCapsulePaddingV1::KiB16)
        );
        assert_eq!(body.lifecycle.governance_revision, 1);
        assert_eq!(
            (
                body.lifecycle.activation_height,
                body.lifecycle.retirement_height
            ),
            (360, Some(expiry + 1))
        );
        let activation = fresh_pool_activation(network_id, &leg, ordinal).expect("activation");
        let funded = private_settlement_funding(
            network_id,
            &leg.governance,
            ordinal,
            &default_private_settlement_leg_data(ordinal),
        )
        .expect("funding");
        assert_eq!(
            activation.initial_commitments,
            funded.activation_commitments().to_vec()
        );
        assert_eq!(
            activation.governance_digest,
            leg.governance.governance_digest
        );
        assert_eq!(activation.pool_id, body.pool_id);
        fresh_pools.push(body.pool_id);
    }
    assert_ne!(fresh_pools[0], fresh_pools[1]);
    // No fresh auditor shares A1's revision-2 auditor key.
    let rotated = rotated_auditor(&a_legs[usize::from(ROTATED_ORDINAL)], 340, expiry + 1)
        .expect("rotated auditor");
    for ordinal in [0, 2] {
        let leg = fresh_governed_leg(routes[ordinal], ordinal, 360, expiry).expect("fresh leg");
        assert_ne!(
            leg.auditor_signing.public_key(),
            rotated.signing.public_key()
        );
    }
}

#[test]
fn continuation_wallet_leg_spends_the_funded_reserve_beside_a_fresh_dummy() {
    let routes = synthetic_routes();
    let network_id = synthetic_network_id();
    let expiry = 1_301;
    let a_legs = governed_legs(&routes, 301, expiry).expect("governance");
    let original = &a_legs[usize::from(ROTATED_ORDINAL)];
    let auditor = rotated_auditor(original, 340, expiry + 1).expect("auditor");
    let rotated = rotated_governed_leg(original, &auditor, 341, expiry + 1).expect("rotated");
    let governed = vec![
        fresh_governed_leg(routes[0], 0, 345, expiry).expect("B0"),
        rotated.clone(),
        fresh_governed_leg(routes[2], 2, 345, expiry).expect("B2"),
    ];
    let intent = atomic_private_settlement_onecall::intent(network_id, 350, expiry, &governed)
        .expect("intent");
    assert_ne!(intent.reimbursement_leg_ordinal, ROTATED_ORDINAL);
    let funded = private_settlement_funding(
        network_id,
        &original.governance,
        usize::from(ROTATED_ORDINAL),
        &default_private_settlement_leg_data(usize::from(ROTATED_ORDINAL)),
    )
    .expect("funding");
    let namespace = pool_namespace(original.governance.body.pool_id).expect("namespace");
    let origin = funded.activation_commitments();
    let reserve = funded.input_commitments[1];
    let appended = [0xC1, 0xC2, 0xC3].map(|seed| PrivacyCommitmentV1::new(bytes(seed)));
    let (position, path) =
        continuation_reserve_path(namespace, &origin, reserve, &appended).expect("path");
    assert!(position < 2);
    assert_eq!(origin[usize::try_from(position).expect("index")], reserve);
    // The node's frontier after the origin and settlement 0's appended outputs.
    let start = build_proof_managed_frontier_v1(namespace, &origin).expect("origin");
    let after = append_proof_managed_commitments_v1(
        namespace,
        start.tree_size,
        start.leaf,
        &start.ommers,
        start.root,
        &appended,
    )
    .expect("append");
    assert_eq!(after.tree_size, 5);
    assert!(continuation_reserve_path(namespace, &origin, appended[0], &appended).is_err());
    let wallet = continuation_wallet_leg(
        &intent,
        &rotated,
        &original.governance,
        position,
        &path,
        after.root,
    )
    .expect("wallet leg");
    let plaintext = wallet.plaintext();
    assert_eq!(plaintext.inputs[0].commitment, reserve);
    assert!(plaintext.inputs[0].active && !plaintext.inputs[1].active);
    assert!(
        !funded
            .input_commitments
            .contains(&plaintext.inputs[1].commitment)
    );
    assert_eq!(plaintext.amount, RESERVE_VALUE);
    assert_eq!(plaintext.sponsor_reimbursement_amount, 0);
    assert_eq!(
        plaintext.policy_references,
        vec![rotated.governance.governance_digest]
    );
    assert_eq!(
        plaintext
            .outputs
            .iter()
            .map(|output| (output.note.active, output.note.value))
            .collect::<Vec<_>>(),
        vec![(true, RESERVE_VALUE), (false, 0), (false, 0)]
    );
    let inspection =
        inspect_atomic_private_settlement_authorized_leg_v1(&intent, ROTATED_ORDINAL, &wallet)
            .expect("native validation");
    assert_ne!(inspection.nullifiers[0], inspection.nullifiers[1]);
    // Revision 2's governance keys another note, which the path does not prove.
    assert!(
        continuation_wallet_leg(
            &intent,
            &rotated,
            &rotated.governance,
            position,
            &path,
            after.root
        )
        .is_err()
    );
    // Another root, a zero sibling and another pool are refused.
    assert!(
        continuation_wallet_leg(
            &intent,
            &rotated,
            &original.governance,
            position,
            &path,
            start.root
        )
        .is_err()
    );
    let mut zero = path;
    zero[3] = [0; 32];
    assert!(
        continuation_wallet_leg(
            &intent,
            &rotated,
            &original.governance,
            position,
            &zero,
            after.root
        )
        .is_err()
    );
    assert!(
        continuation_wallet_leg(
            &intent,
            &rotated,
            &a_legs[0].governance,
            position,
            &path,
            after.root
        )
        .is_err()
    );
}
