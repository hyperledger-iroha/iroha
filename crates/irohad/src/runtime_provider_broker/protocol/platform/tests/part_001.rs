use std::{
    io::Cursor,
    os::unix::{
        fs::{PermissionsExt as _, symlink},
        net::UnixListener,
    },
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    thread,
};

use super::*;
use super::{
    FRAME_KIND_OPERATION_REQUEST_V1 as REQUEST_FRAME,
    FRAME_KIND_OPERATION_RESPONSE_V1 as RESPONSE_FRAME,
    MAX_EVIDENCE_VIEWER_BULK_FRAME_BYTES_V1 as EVIDENCE_BULK,
    MAX_EVIDENCE_VIEWER_CONTROL_BYTES_V1 as EVIDENCE_CONTROL,
    MAX_FENCED_PRIVACY_PUBLICATION_PAYLOAD_BYTES_V1 as PRIVACY_PAYLOAD,
    MAX_GOVERNANCE_SIGNING_FRAME_BYTES_V1 as SIGN_FRAME,
    MAX_MODERATION_HANDOFF_FRAME_BYTES_V1 as HANDOFF_FRAME,
    MAX_MODERATION_PANEL_NOTIFICATION_FRAME_BYTES_V1 as PANEL_FRAME,
    MAX_MODERATION_QUARANTINE_OPERATION_BYTES_V1 as MOD_BYTES,
    MAX_POR_REPLAY_ARCHIVE_FRAME_BYTES_V1 as POR_FRAME,
    MAX_PROVIDER_INGEST_CHECKPOINT_FRAME_BYTES_V1 as INGEST_CHECKPOINT_FRAME,
    MAX_PROVIDER_INGEST_SOURCE_CHUNK_PAYLOAD_BYTES_V1 as SOURCE_CHUNK_BYTES,
    MAX_REPUTATION_RUNTIME_FRAME_BYTES_V1 as REPUTATION_FRAME,
    OPERATION_FENCED_PRIVACY_COMPARE_AND_APPEND_V1 as PRIVACY_APPEND,
    OPERATION_MODERATION_HANDOFF_DELIVER_ONCE_V1 as HANDOFF_OP,
    OPERATION_MODERATION_PANEL_NOTIFICATION_DELIVER_ONCE_V1 as PANEL_OP,
    OPERATION_MODERATION_QUARANTINE_UNWRAP_DEK_V1 as MOD_UNWRAP,
    OPERATION_MODERATION_QUARANTINE_WRAP_DEK_V1 as MOD_WRAP,
    OPERATION_NATIVE_TRANSACTION_SIGN_V1 as NATIVE_SIGN,
    OPERATION_PROVIDER_INGEST_CHECKPOINT_COMPARE_AND_SWAP_V1 as INGEST_CHECKPOINT_CAS,
    OPERATION_PROVIDER_INGEST_CHECKPOINT_LOAD_V1 as INGEST_CHECKPOINT_LOAD,
    OPERATION_REPUTATION_THRESHOLD_RECONCILE_V1 as REPUTATION_THRESHOLD,
};

use super::{
    BrokerServerStateV1 as ServerState, IrohaRuntimeProviderBindingsV1 as Bindings,
    IrohaRuntimeProviderSlotV1 as Slot, OperationRequestV1 as Operation,
    ProviderBindingWireV1 as Binding, RuntimeProviderBrokerBackendsV1 as Backends,
    RuntimeProviderBrokerServerErrorV1 as ServerError,
};
use iroha_core::query::reputation_finalized as retention;
use iroha_data_model as model;
use iroha_torii as torii;
use model::{
    account::AccountId,
    isi::InstructionBox,
    transaction::{
        Executable, ExecutableBatchItem, FeePaymentIntent, SignedTransaction, TransactionBuilder,
        TransactionPayload,
    },
};
use node::{
    evidence_viewer, evidence_viewer::transparency_producer as evidence_transparency,
    hedging_billing_service as billing, moderation_orchestrator as moderation,
    reputation::runtime as reputation,
};
use sorafs_manifest as manifest;
use sorafs_node as node;
use torii::sorafs::{gateway, moderation_runtime, pop_api};

const TEST_SESSION_ID: [u8; 32] = [0xA5; 32];
const TEST_POLICY_DIGEST: [u8; 32] = [0x71; 32];
const TEST_SIGNER_KEY: [u8; 32] = [
    0x15, 0x09, 0xA6, 0x11, 0xAD, 0x6D, 0x97, 0xB0, 0x1D, 0x87, 0x1E, 0x58, 0xED, 0x00, 0xC8, 0xFD,
    0x7C, 0x39, 0x17, 0xB6, 0xCA, 0x61, 0xA8, 0xC2, 0x83, 0x3A, 0x19, 0xE0, 0x00, 0xAA, 0xC2, 0xE4,
];
const TEST_SIGNER_HANDLE: &str = "hsm://governance/runtime-broker-server-primary";
const TEST_IPFS_AUTH_HANDLE: &str = "hsm://governance/runtime-broker-ipfs-auth-primary";
const TEST_CHECKPOINT_HANDLE: &str = "sealed://governance/runtime-broker-checkpoint-primary";
const TEST_MODERATION_HANDLE: &str = "kms://moderation/quarantine-wrapper-primary";
const TEST_MODERATION_TRANSACTION_SIGNER_HANDLE: &str =
    "hsm://moderation/transaction-signer-primary";
const TEST_APPEAL_FINANCE_SIGNER_HANDLE: &str =
    "hsm://sorafs/appeal-finance/transaction-signer-primary";
const TEST_MODERATION_SETTLEMENT_HANDLE: &str = "queue://moderation/settlement-handoff-primary";
const TEST_MODERATION_PUBLICATION_HANDLE: &str = "queue://moderation/publication-handoff-primary";
const TEST_MODERATION_PANEL_HANDLE: &str = "queue://moderation/panel-notification-primary";
const TEST_MODERATION_KEY_ID: &str =
    "kms:projects/production/keys/moderation-quarantine/versions/7";
const TEST_SOURCE_HANDLE: &str = "network://sorafs/provider-ingest/source-primary";
const TEST_REPUTATION_RETENTION_HANDLE: &str = "sealed://sorafs/reputation/retention-primary";
const TEST_SOURCE_PROVIDER_IDS: [[u8; 32]; 2] = [[0x11; 32], [0x22; 32]];
const TEST_POP_HANDLE: &str = "runtime://sorafs/pop/provider-registry-primary";
const TEST_ACME_HANDLE: &str = "network://sorafs/gateway/acme-primary";
const TEST_COMPLIANCE_HANDLE: &str = "network://sorafs/gateway/compliance-primary";
const TEST_POR_ARCHIVE_HANDLE: &str = "hsm://sorafs/por-replay-archive/primary";
const TEST_PRIVACY_PRF_HANDLE: &str = "threshold-prf://sorafs/transparency/primary";
const TEST_PRIVACY_RELEASE_ANCHOR_HANDLE: &str =
    "governance-dag://sorafs/transparency/release-anchor-primary";
const TEST_TRANSPARENCY_LEADER_LEASE_HANDLE: &str =
    "sealed-cas://sorafs/transparency/leader-primary";
const TEST_FENCED_PRIVACY_PUBLISHER_HANDLE: &str =
    "governance-cas://sorafs/transparency/privacy-primary";
const TEST_REPUTATION_JOURNAL_HANDLE: &str = "queue://sorafs/reputation/journal-primary";
const TEST_REPUTATION_THRESHOLD_HANDLE: &str = "hsm://sorafs/reputation/threshold-primary";
const TEST_REPUTATION_GOVERNANCE_HANDLE: &str = "dag://sorafs/reputation/publication-primary";
const TEST_REPUTATION_CHECKPOINT_HANDLE: &str =
    "sealed://sorafs/reputation/journal-checkpoint-primary";
const TEST_BILLING_QUERY_HANDLE: &str = "ledger://sorafs/billing/finalized-query-primary";
const TEST_BILLING_VERIFIER_HANDLE: &str = "ledger://sorafs/billing/journal-verifier-primary";
const TEST_BILLING_SIGNER_HANDLE: &str = "hsm://sorafs/billing/statement-signer-primary";
const TEST_BILLING_PUBLISHER_HANDLE: &str =
    "immutable://sorafs/billing/statement-publisher-primary";
const TEST_BILLING_ACKNOWLEDGEMENT_HANDLE: &str =
    "authority://sorafs/billing/acknowledgement-primary";
const TEST_BILLING_EPOCH_STORE_HANDLE: &str = "sealed-cas://sorafs/billing/epoch-witness-primary";
const BILLING_SLOTS: [Slot; 6] = [
    Slot::BillingFinalizedQuery,
    Slot::BillingJournalVerifier,
    Slot::BillingStatementSigner,
    Slot::BillingStatementPublisher,
    Slot::BillingAcknowledgementAuthority,
    Slot::BillingEpochWitnessStore,
];
const TEST_EVIDENCE_TRANSPARENCY_PUBLISHER_HANDLE: &str =
    "transparency://sorafs/evidence-viewer/publisher-primary";

fn ed25519_keypair(seed: u8) -> iroha_crypto::KeyPair {
    iroha_crypto::KeyPair::try_from_seed(vec![seed; 32], iroha_crypto::Algorithm::Ed25519)
        .expect("derive deterministic Ed25519 test key")
}

#[track_caller]
fn rejected(actual: Option<BrokerError>) {
    assert_eq!(actual, Some(BrokerError::Rejected));
}

#[track_caller]
fn binding_err(actual: Option<BrokerError>) {
    assert_eq!(actual, Some(BrokerError::BindingMismatch));
}

#[track_caller]
fn protocol_err(actual: Option<BrokerError>) {
    assert_eq!(actual, Some(BrokerError::Protocol));
}

#[track_caller]
fn stale_err(actual: Option<BrokerError>) {
    assert_eq!(actual, Some(BrokerError::StaleOrRevoked));
}

#[track_caller]
fn ambiguous_err(actual: Option<BrokerError>) {
    assert_eq!(actual, Some(BrokerError::Ambiguous));
}

#[track_caller]
fn unavailable_err(actual: Option<BrokerError>) {
    assert_eq!(actual, Some(BrokerError::Unavailable));
}

#[track_caller]
fn conflict_err(actual: Option<BrokerError>) {
    assert_eq!(actual, Some(BrokerError::Conflict));
}

#[track_caller]
fn server_case(actual: Option<ServerError>, expected: ServerError) {
    assert_eq!(actual, Some(expected));
}

#[track_caller]
fn accept_binding(binding: &Binding) {
    validate_wire_binding(binding).expect("accept test provider binding");
}

#[track_caller]
fn accept_observation(binding: &Binding, observed: &ProviderObservationWireV1) {
    validate_observation(binding, observed).expect("accept test provider observation");
}

#[track_caller]
fn accept_request(request: &Operation) {
    validate_operation_request(request).expect("accept test operation request");
}

#[track_caller]
fn accept_result(request: &Operation, status: u8, result: &[u8]) {
    validate_operation_result(request, status, result).expect("accept test operation result");
}

#[track_caller]
fn accept_response(request: &Operation, response: &OperationResponseV1) {
    validate_operation_response(request, response).expect("accept test operation response");
}

fn canonical_unit(limit: usize) -> Vec<u8> {
    encode_canonical(&(), limit).expect("encode canonical unit")
}

const fn qualification_result(revision: u64, policy_digest: [u8; 32]) -> QualificationResultWireV1 {
    QualificationResultWireV1 {
        revision,
        policy_digest,
    }
}

fn isolated_decode_admission(
    operation: Option<u16>,
    policy: DecodeResourcePolicyV1,
) -> Arc<DecodeResourceAdmissionV1> {
    let pool = Arc::new(DecodeResourcePoolV1::new(policy.max_composed_bytes));
    DecodeResourceAdmissionV1::acquire_from(pool, operation, policy)
        .expect("acquire isolated test decode admission")
}

#[track_caller]
fn expect_case(actual: Option<BrokerError>, expected: BrokerError, label: fmt::Arguments<'_>) {
    assert_eq!(actual, Some(expected), "{label}");
}

#[track_caller]
fn protocol_case(actual: Option<BrokerError>, label: fmt::Arguments<'_>) {
    expect_case(actual, BrokerError::Protocol, label);
}

#[track_caller]
fn rejected_case(actual: Option<BrokerError>, label: fmt::Arguments<'_>) {
    expect_case(actual, BrokerError::Rejected, label);
}

#[track_caller]
fn binding_case(actual: Option<BrokerError>, label: fmt::Arguments<'_>) {
    expect_case(actual, BrokerError::BindingMismatch, label);
}

#[track_caller]
fn unavailable_case(actual: Option<BrokerError>, label: fmt::Arguments<'_>) {
    expect_case(actual, BrokerError::Unavailable, label);
}

#[track_caller]
fn ambiguous_case(actual: Option<BrokerError>, label: fmt::Arguments<'_>) {
    expect_case(actual, BrokerError::Ambiguous, label);
}

#[track_caller]
fn stale_case(actual: Option<BrokerError>, label: fmt::Arguments<'_>) {
    expect_case(actual, BrokerError::StaleOrRevoked, label);
}

#[derive(Debug, Default)]
struct TransparencyPublisher {
    compare_calls: AtomicU64,
}

impl evidence_viewer::EvidenceViewerRuntimeProviderV1 for TransparencyPublisher {
    fn handle(&self) -> &str {
        TEST_EVIDENCE_TRANSPARENCY_PUBLISHER_HANDLE
    }

    fn qualification(
        &self,
    ) -> Result<
        evidence_viewer::EvidenceViewerRuntimeProviderQualificationV1,
        evidence_viewer::EvidenceViewerRuntimeProviderReadinessErrorV1,
    > {
        Ok(
            evidence_viewer::EvidenceViewerRuntimeProviderQualificationV1::new(
                7,
                TEST_POLICY_DIGEST,
            ),
        )
    }
}

impl evidence_transparency::EvidenceViewerTransparencyPublisherV1 for TransparencyPublisher {
    fn public_key(&self) -> [u8; 32] {
        TEST_SIGNER_KEY
    }

    fn load_head(
        &self,
    ) -> Result<
        Option<evidence_transparency::EvidenceViewerSignedTransparencyHeadV1>,
        evidence_transparency::EvidenceViewerTransparencyPublisherExternalErrorV1,
    > {
        Ok(None)
    }

    fn compare_and_publish(
        &self,
        _body: &evidence_transparency::EvidenceViewerTransparencyHeadBodyV1,
    ) -> Result<(), evidence_transparency::EvidenceViewerTransparencyPublisherExternalErrorV1> {
        self.compare_calls.fetch_add(1, Ordering::AcqRel);
        Err(evidence_transparency::EvidenceViewerTransparencyPublisherExternalErrorV1::Ambiguous)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Decode, Encode)]
struct DecodeBudgetProbe {
    first: Vec<u8>,
    second: Vec<u8>,
}

const fn operation_is_known(operation: u16) -> bool {
    operation_semantic_frame_limit(operation) != 0
}

#[test]
fn decode_policies_are_explicit_and_cover_supported_operation_frames() {
    let tiny = decode_resource_budget(1, MAX_OPERATION_FRAME_BYTES_V1, STANDARD_DECODE_POLICY_V1)
        .expect("derive tiny fixed-headroom budget");
    assert_eq!(
        tiny.max_total_allocated_bytes,
        1 + STANDARD_DECODE_POLICY_V1.allocation_headroom_bytes
    );
    assert!(
        tiny.max_total_allocated_bytes <= STANDARD_DECODE_POLICY_V1.max_total_allocated_bytes,
        "wire length may reduce, but never amplify, an audited cap"
    );
    for operation in 0..=u16::MAX {
        if !operation_is_known(operation) {
            continue;
        }
        let limit = operation_frame_limit(operation);
        let policy = operation_decode_policy(operation);
        assert!(limit <= MAX_OPERATION_FRAME_BYTES_V1);
        if matches!(
            operation,
            OPERATION_APPEAL_FINANCE_CHECKPOINT_LOAD_V1
                | OPERATION_APPEAL_FINANCE_CHECKPOINT_COMPARE_AND_SWAP_V1
        ) {
            assert_eq!(limit, MAX_BROKER_APPEAL_FINANCE_CHECKPOINT_FRAME_BYTES_V1);
            assert!(operation_semantic_frame_limit(operation) > limit);
        } else {
            assert_eq!(
                limit,
                operation_semantic_frame_limit(operation),
                "operation {operation} must expose its full supported protocol frame"
            );
        }
        assert!(
            limit <= policy.max_blob_bytes,
            "operation {operation} frame is unsupported by its decode policy"
        );
        assert!(
            policy.max_composed_bytes <= MAX_BROKER_SHARED_DECODE_BYTES_V1,
            "operation {operation} live peak exceeds the process-wide pool"
        );
        assert!(
            policy.max_cumulative_bytes >= policy.max_composed_bytes,
            "operation {operation} cumulative cap is smaller than its live peak"
        );
        decode_resource_budget(limit, limit, policy)
            .expect("exact supported operation frame must budget");
    }

    for (operation, supported_limit, expected_policy) in [
        (
            OPERATION_SIGN_V1,
            SIGN_FRAME,
            GOVERNANCE_BULK_DECODE_POLICY_V1,
        ),
        (
            OPERATION_SEALED_COMPARE_AND_SWAP_V1,
            MAX_GOVERNANCE_SEALED_STATE_FRAME_BYTES_V1,
            GOVERNANCE_SEALED_STATE_DECODE_POLICY_V1,
        ),
        (
            PRIVACY_APPEND,
            MAX_FENCED_PRIVACY_PUBLICATION_FRAME_BYTES_V1,
            GOVERNANCE_BULK_DECODE_POLICY_V1,
        ),
        (
            OPERATION_APPEAL_FINANCE_CHECKPOINT_COMPARE_AND_SWAP_V1,
            MAX_BROKER_APPEAL_FINANCE_CHECKPOINT_FRAME_BYTES_V1,
            APPEAL_CHECKPOINT_DECODE_POLICY_V1,
        ),
        (
            OPERATION_PROVIDER_INGEST_SIGN_V1,
            MAX_PROVIDER_INGEST_SIGNER_FRAME_BYTES_V1,
            PROVIDER_INGEST_SIGN_DECODE_POLICY_V1,
        ),
        (
            INGEST_CHECKPOINT_CAS,
            INGEST_CHECKPOINT_FRAME,
            PROVIDER_INGEST_CHECKPOINT_DECODE_POLICY_V1,
        ),
        (
            OPERATION_EVIDENCE_VIEWER_VERIFY_AND_CONSUME_V1,
            MAX_EVIDENCE_VIEWER_CONTROL_FRAME_BYTES_V1,
            OPAQUE_BLOB_DECODE_POLICY_V1,
        ),
        (
            OPERATION_EVIDENCE_VIEWER_ARCHIVE_INSTALL_V1,
            EVIDENCE_BULK,
            EVIDENCE_BULK_DECODE_POLICY_V1,
        ),
        (
            OPERATION_EVIDENCE_VIEWER_CHECKPOINT_COMPARE_AND_SWAP_V1,
            EVIDENCE_BULK,
            EVIDENCE_BULK_DECODE_POLICY_V1,
        ),
        (
            OPERATION_BILLING_COMPARE_AND_SWAP_EPOCH_V1,
            MAX_BILLING_RUNTIME_FRAME_BYTES_V1,
            BILLING_DECODE_POLICY_V1,
        ),
        (
            OPERATION_GATEWAY_COMPLIANCE_FETCH_V1,
            MAX_GATEWAY_COMPLIANCE_FRAME_BYTES_V1,
            OPAQUE_BLOB_DECODE_POLICY_V1,
        ),
        (
            OPERATION_PROVIDER_INGEST_SOURCE_FETCH_V1,
            MAX_PROVIDER_INGEST_SOURCE_INITIAL_FRAME_BYTES_V1,
            SOURCE_PLAN_DECODE_POLICY_V1,
        ),
        (
            OPERATION_REPUTATION_JOURNAL_SUBMIT_V1,
            REPUTATION_FRAME,
            REPUTATION_DECODE_POLICY_V1,
        ),
    ] {
        assert_eq!(operation_frame_limit(operation), supported_limit);
        assert_eq!(operation_decode_policy(operation), expected_policy);
        assert!(expected_policy.max_blob_bytes >= supported_limit);
        assert!(expected_policy.max_composed_bytes <= MAX_BROKER_SHARED_DECODE_BYTES_V1);
        assert!(expected_policy.max_cumulative_bytes >= expected_policy.max_composed_bytes);
        decode_resource_budget(supported_limit, supported_limit, expected_policy)
            .expect("exact supported wire maximum has a checked budget");
        protocol_case(
            decode_resource_budget(
                supported_limit
                    .checked_add(1)
                    .expect("test supported maximum increments"),
                supported_limit,
                expected_policy,
            )
            .err(),
            format_args!("operation {operation} rejects cap + 1 before decode allocation"),
        );
    }

    decode_resource_budget(
        MAX_PROVIDER_INGEST_SOURCE_PLAN_BYTES_V1,
        MAX_PROVIDER_INGEST_SOURCE_PLAN_BYTES_V1,
        SOURCE_PLAN_DECODE_POLICY_V1,
    )
    .expect("exact source-plan maximum has a checked structured budget");
    assert_eq!(
        MAX_BROKER_PROCESS_OPERATION_BYTES_V1,
        MAX_OPERATION_FRAME_BYTES_V1 + MAX_BROKER_SHARED_DECODE_BYTES_V1
    );
    assert!(
        PROVIDER_INGEST_CHECKPOINT_DECODE_POLICY_V1.max_composed_bytes
            >= provider_ingest_checkpoint_external_decode_peak_bytes_v1(),
        "live provider-checkpoint reservation covers the external 4x record decoder"
    );
    validate_sealed_payload_len(
        node::GovernanceDagSealedStateSlot::Checkpoint,
        MAX_GOVERNANCE_SEALED_STATE_PAYLOAD_BYTES_V1,
    )
    .expect("accept exact sealed payload limit");
    rejected(
        (validate_sealed_payload_len(
            node::GovernanceDagSealedStateSlot::Checkpoint,
            MAX_GOVERNANCE_SEALED_STATE_PAYLOAD_BYTES_V1 + 1,
        ))
        .err(),
    );
    assert!(MAX_OPERATION_FRAME_BYTES_V1 <= u32::MAX as usize);
    assert!(MAX_BROKER_PROCESS_OPERATION_BYTES_V1 <= tokio::sync::Semaphore::MAX_PERMITS);
    protocol_case(
        decode_resource_budget(usize::MAX, usize::MAX, BILLING_DECODE_POLICY_V1).err(),
        format_args!("amplification arithmetic must fail closed"),
    );
}

#[test]
fn cumulative_admission_rejects_layers_that_individually_fit() {
    let policy = DecodeResourcePolicyV1::new((64, 64), (128, 32), (0, 0), 8, (100, 100));
    let admission = isolated_decode_admission(None, policy);
    admission
        .reserve_raw_frame(20, 64)
        .expect("reserve raw frame");
    admission
        .reserve_decode(20, 64)
        .expect("first decoded layer fits");
    admission
        .reserve_decode(20, 64)
        .expect("second decoded layer fits exactly");
    protocol_case(
        admission.reserve_decode(20, 64).err(),
        format_args!("resetting a per-layer budget must not bypass the aggregate cap"),
    );
    protocol_err((decode_resource_budget(65, 64, policy)).err());
}

fn assert_phase_profile(
    operation: u16,
    frame_bytes: usize,
    policy: DecodeResourcePolicyV1,
    phases: DecodeResourcePhaseCountsV1,
) {
    assert_eq!(operation_frame_limit(operation), frame_bytes);
    assert_eq!(operation_decode_policy(operation), policy);
    assert!(phase_counts_fit(phases, OPERATION_CUMULATIVE_PHASES_V1));
    let over_limit = frame_bytes
        .checked_add(1)
        .expect("audited frame limit increments");
    protocol_case(
        decode_resource_budget(over_limit, frame_bytes, policy).err(),
        format_args!("operation {operation} rejects its exact frame limit plus one"),
    );
    let decode_budget = decode_resource_budget(frame_bytes, frame_bytes, policy)
        .expect("exact operation frame has a checked decode budget");
    let copy_phases = phases
        .raw_frames
        .checked_add(phases.retained_values)
        .and_then(|count| count.checked_add(phases.encoded_copies))
        .expect("audited copy phase count");
    let exact_cumulative_bytes = frame_bytes
        .checked_mul(copy_phases)
        .and_then(|bytes| {
            decode_budget
                .composed_charge_bytes
                .checked_mul(phases.decoded_values)
                .and_then(|decoded| bytes.checked_add(decoded))
        })
        .expect("audited cumulative phase bytes");
    assert_eq!(
        exact_cumulative_bytes,
        cumulative_decode_cap(frame_bytes, policy.max_total_allocated_bytes, phases,),
        "the exact frame saturates the operation's allocation allowance"
    );
    assert!(exact_cumulative_bytes <= policy.max_cumulative_bytes);
    let exact_policy = DecodeResourcePolicyV1 {
        max_cumulative_bytes: exact_cumulative_bytes,
        ..policy
    };
    let admission = isolated_decode_admission(Some(operation), exact_policy);
    for _ in 0..phases.raw_frames {
        admission
            .reserve_raw_frame(frame_bytes, frame_bytes)
            .expect("reserve maximal raw frame phase");
    }
    for _ in 0..phases.retained_values {
        admission
            .reserve_retained_bytes(frame_bytes, frame_bytes)
            .expect("reserve maximal retained phase");
    }
    for _ in 0..phases.encoded_copies {
        admission
            .reserve_encoded_copy(frame_bytes, frame_bytes)
            .expect("reserve maximal canonical encode phase");
    }
    for _ in 0..phases.decoded_values {
        admission
            .reserve_decode(frame_bytes, frame_bytes)
            .expect("reserve maximal decode and canonical-reencode phase");
    }
    assert_eq!(
        admission
            .usage
            .lock()
            .expect("phase usage lock")
            .consumed_bytes,
        exact_cumulative_bytes
    );
    protocol_case(
        admission.reserve_encoded_copy(1, frame_bytes).err(),
        format_args!("the audited profile's exact cumulative boundary rejects one extra byte"),
    );
}

#[test]
fn maximal_phase_profiles_fit_exact_limits_without_allocation() {
    for (label, operation, frame_bytes, policy, phases, expected_counts) in [
        (
            "billing_publish_deepest_phase_profile_fits_exact_limit_without_allocation",
            OPERATION_BILLING_PUBLISH_STATEMENT_V1,
            MAX_BILLING_RUNTIME_FRAME_BYTES_V1,
            BILLING_DECODE_POLICY_V1,
            BILLING_PUBLISH_DEEPEST_PHASES_V1,
            (12, 6),
        ),
        (
            "reputation_threshold_deepest_phase_profile_fits_exact_limit_without_allocation",
            REPUTATION_THRESHOLD,
            REPUTATION_FRAME,
            REPUTATION_DECODE_POLICY_V1,
            REPUTATION_THRESHOLD_DEEPEST_PHASES_V1,
            (9, 6),
        ),
        (
            "provider_checkpoint_maximal_phase_sequence_fits_without_allocation",
            INGEST_CHECKPOINT_CAS,
            INGEST_CHECKPOINT_FRAME,
            PROVIDER_INGEST_CHECKPOINT_DECODE_POLICY_V1,
            OPERATION_CUMULATIVE_PHASES_V1,
            (12, 16),
        ),
    ] {
        assert_eq!(
            (phases.encoded_copies, phases.decoded_values),
            expected_counts,
            "{label}"
        );
        assert_phase_profile(operation, frame_bytes, policy, phases);
    }
}

#[test]
fn compact_server_sequence_exceeds_live_peak_but_fits_cumulative_cap() {
    let state = prepared_state(&signer_catalog(), signer_backends());
    let payload = encode_canonical(
        &SignRequestWireV1 {
            payload: vec![0xA5; 16 * 1024],
        },
        SIGN_FRAME,
    )
    .expect("encode compact signing payload");
    let request = OperationFixture::for_state(&state, TEST_SESSION_ID)
        .request(1, OPERATION_SIGN_V1, payload)
        .expect("build compact operation request");
    let request_frame =
        encode_frame(REQUEST_FRAME, &request, SIGN_FRAME).expect("encode compact request frame");
    let max_blob = 64 * 1024;
    let max_allocation = 64 * 1024;
    let compact_policy = DecodeResourcePolicyV1::new(
        (max_blob, max_blob),
        (128 * 1024, max_allocation),
        (8 * 1024, 16 * 1024),
        32,
        (
            128 * 1024,
            cumulative_decode_cap(max_blob, max_allocation, OPERATION_CUMULATIVE_PHASES_V1),
        ),
    );
    let admission = isolated_decode_admission(Some(OPERATION_SIGN_V1), compact_policy);
    admission
        .reserve_raw_frame(request_frame.len(), SIGN_FRAME)
        .expect("reserve compact raw frame");
    let scope = admission.enter();
    let decoded_request =
        decode_operation_frame::<Operation>(&request_frame, REQUEST_FRAME, OPERATION_SIGN_V1)
            .expect("decode compact request");
    accept_request(&decoded_request);
    let result = dispatch_server_operation(&state, &decoded_request).expect("dispatch request");
    let response = make_operation_response_scrubbed(&decoded_request, STATUS_OK_V1, result)
        .expect("build and validate compact response");
    encode_frame(RESPONSE_FRAME, &response, SIGN_FRAME).expect("encode compact response");
    drop(scope);
    let consumed = admission
        .usage
        .lock()
        .expect("compact usage lock")
        .consumed_bytes;
    assert!(
        consumed > compact_policy.max_composed_bytes,
        "the end-to-end server sequence must exercise cumulative, not live, accounting"
    );
    assert!(consumed <= compact_policy.max_cumulative_bytes);
}

#[test]
fn decode_limits_reject_allocation_bombs_depth_and_trailing_bytes() {
    let bomb = DecodeBudgetProbe {
        first: vec![0xA5; 64],
        second: vec![0x5A; 64],
    };
    let bomb_bytes = norito::to_bytes(&bomb).expect("encode allocation bomb");
    let allocation_policy =
        DecodeResourcePolicyV1::new((1024, 1024), (1024, 32), (0, 0), 8, (4096, 4096));
    let allocation_pool = Arc::new(DecodeResourcePoolV1::new(4096));
    let allocation_admission =
        DecodeResourceAdmissionV1::acquire_from(allocation_pool, None, allocation_policy)
            .expect("acquire allocation-bomb admission");
    allocation_admission
        .reserve_raw_frame(bomb_bytes.len(), 1024)
        .expect("reserve bomb wire bytes");
    let allocation_scope = allocation_admission.enter();
    protocol_err(
        (decode_canonical_with_policy::<DecodeBudgetProbe>(&bomb_bytes, 1024, allocation_policy))
            .err(),
    );
    drop(allocation_scope);

    let nested = vec![vec![vec![0xA5_u8]]];
    let nested_bytes = norito::to_bytes(&nested).expect("encode deep value");
    let depth_policy =
        DecodeResourcePolicyV1::new((1024, 1024), (1024, 1024), (0, 0), 1, (4096, 4096));
    let depth_pool = Arc::new(DecodeResourcePoolV1::new(4096));
    let depth_admission = DecodeResourceAdmissionV1::acquire_from(depth_pool, None, depth_policy)
        .expect("acquire depth admission");
    depth_admission
        .reserve_raw_frame(nested_bytes.len(), 1024)
        .expect("reserve deep wire bytes");
    let depth_scope = depth_admission.enter();
    protocol_err(
        (decode_canonical_with_policy::<Vec<Vec<Vec<u8>>>>(&nested_bytes, 1024, depth_policy))
            .err(),
    );
    drop(depth_scope);

    let mut trailing = norito::to_bytes(&7_u64).expect("encode canonical integer");
    trailing.push(0);
    protocol_err(
        (decode_canonical_with_policy::<u64>(&trailing, trailing.len(), CONTROL_DECODE_POLICY_V1))
            .err(),
    );
}

#[test]
fn operation_policies_decode_actual_request_and_response_frames() {
    let binding = signer_binding();
    let operations = OperationFixture::for_binding(binding);
    let (request, response) = sign_exchange(&operations, 1, vec![0xA5; 16 * 1024]);
    let limit = operation_frame_limit(OPERATION_SIGN_V1);
    let policy = operation_decode_policy(OPERATION_SIGN_V1);

    let request_frame = encode_frame(REQUEST_FRAME, &request, limit).expect("encode request frame");
    let request_admission = isolated_decode_admission(Some(OPERATION_SIGN_V1), policy);
    request_admission
        .reserve_raw_frame(request_frame.len(), limit)
        .expect("reserve request frame");
    let request_scope = request_admission.enter();
    let decoded_request =
        decode_operation_frame::<Operation>(&request_frame, REQUEST_FRAME, OPERATION_SIGN_V1)
            .expect("decode actual request frame");
    accept_request(&decoded_request);
    drop(request_scope);

    let response_frame =
        encode_frame(RESPONSE_FRAME, &response, limit).expect("encode response frame");
    let response_admission = isolated_decode_admission(Some(OPERATION_SIGN_V1), policy);
    response_admission
        .reserve_raw_frame(response_frame.len(), limit)
        .expect("reserve response frame");
    let response_scope = response_admission.enter();
    let decoded_response = decode_operation_frame::<OperationResponseV1>(
        &response_frame,
        RESPONSE_FRAME,
        OPERATION_SIGN_V1,
    )
    .expect("decode actual response frame");
    accept_response(&request, &decoded_response);
    drop(response_scope);
}

#[test]
fn outbound_admission_is_process_wide_and_follows_result_lifetime() {
    let operation = INGEST_CHECKPOINT_CAS;
    let policy = operation_decode_policy(operation);
    let pool = Arc::new(DecodeResourcePoolV1::new(policy.max_composed_bytes));
    let first = DecodeResourceAdmissionV1::acquire_operation_from(Arc::clone(&pool), operation)
        .expect("acquire first large outbound operation");
    first
        .reserve_retained_bytes(
            MAX_PROVIDER_INGEST_CHECKPOINT_BYTES_V1,
            operation_frame_limit(operation),
        )
        .expect("account large outbound payload before encoding");

    let attempted_encode = Arc::new(AtomicBool::new(false));
    let attempted_encode_thread = Arc::clone(&attempted_encode);
    let pool_thread = Arc::clone(&pool);
    let contender = thread::spawn(move || {
        if DecodeResourceAdmissionV1::acquire_operation_from(pool_thread, operation).is_ok() {
            attempted_encode_thread.store(true, Ordering::Release);
        }
    });
    contender.join().expect("join outbound contender");
    assert!(
        !attempted_encode.load(Ordering::Acquire),
        "a concurrent large request must be rejected before canonical encoding"
    );

    let result = ScrubbedBytes::with_decode_admission(vec![0xA5], first);
    assert_eq!(
        pool.used_bytes.load(Ordering::Acquire),
        policy.max_composed_bytes
    );
    drop(result);
    assert_eq!(pool.used_bytes.load(Ordering::Acquire), 0);
}

fn probed_revision(revision: &AtomicU64, drift_on_probe: bool) -> u64 {
    if drift_on_probe {
        revision.fetch_add(1, Ordering::SeqCst)
    } else {
        revision.load(Ordering::SeqCst)
    }
}

macro_rules! impl_transparency_provider_probe {
    ($provider:ty, $handle:expr) => {
        impl node::ProductionTransparencyRuntimeProviderV1 for $provider {
            fn handle(&self) -> &str {
                ($handle)(self)
            }

            fn qualification(
                &self,
            ) -> Result<node::TransparencyRuntimeProviderQualificationV1, String> {
                Ok(node::TransparencyRuntimeProviderQualificationV1::new(
                    probed_revision(&self.revision, self.drift_on_probe),
                    TEST_POLICY_DIGEST,
                ))
            }
        }
    };
}

struct TransparencyProvider {
    handle: &'static str,
    revision: AtomicU64,
    drift_on_probe: bool,
    derive_calls: AtomicU64,
    head: Mutex<Option<node::PrivacyReleaseAnchorHeadV1>>,
    compare_and_set_calls: AtomicU64,
    skip_write: bool,
    active: Mutex<Option<node::TransparencyLeaderLeaseGrantV1>>,
    acquire_calls: AtomicU64,
    renew_calls: AtomicU64,
    release_calls: AtomicU64,
}

impl TransparencyProvider {
    fn new(handle: &'static str, drift_on_probe: bool) -> Self {
        Self {
            handle,
            revision: AtomicU64::new(7),
            drift_on_probe,
            derive_calls: AtomicU64::new(0),
            head: Mutex::new(None),
            compare_and_set_calls: AtomicU64::new(0),
            skip_write: false,
            active: Mutex::new(None),
            acquire_calls: AtomicU64::new(0),
            renew_calls: AtomicU64::new(0),
            release_calls: AtomicU64::new(0),
        }
    }

    fn prf(drift: bool) -> Self {
        Self::new(TEST_PRIVACY_PRF_HANDLE, drift)
    }

    fn anchor(drift: bool) -> Self {
        Self::new(TEST_PRIVACY_RELEASE_ANCHOR_HANDLE, drift)
    }

    fn substituted_anchor() -> Self {
        Self::new(
            "governance-dag://sorafs/transparency/release-anchor-substitute",
            false,
        )
    }

    fn anchor_without_readback() -> Self {
        Self {
            skip_write: true,
            ..Self::anchor(false)
        }
    }

    fn lease(drift: bool) -> Self {
        Self::new(TEST_TRANSPARENCY_LEADER_LEASE_HANDLE, drift)
    }

    fn substituted_lease() -> Self {
        Self::new("sealed-cas://sorafs/transparency/leader-substitute", false)
    }

    fn lease_id(fencing_token: u64) -> [u8; 32] {
        let mut lease_id = [0x7A; 32];
        lease_id[..8].copy_from_slice(&fencing_token.to_le_bytes());
        lease_id
    }
}

impl_transparency_provider_probe!(TransparencyProvider, |provider: &Self| { provider.handle });

impl node::PrivacyCyclePrfProviderV1 for TransparencyProvider {
    fn derive_cycle_output(
        &self,
        _request: &node::PrivacyCyclePrfRequestV1,
    ) -> Result<node::PrivacyCyclePrfOutputV1, node::PrivacyCyclePrfProviderErrorV1> {
        self.derive_calls.fetch_add(1, Ordering::SeqCst);
        node::PrivacyCyclePrfOutputV1::new([0xD5; 32])
            .map_err(|_| node::PrivacyCyclePrfProviderErrorV1::Internal)
    }
}

impl node::PrivacyReleaseAnchorV1 for TransparencyProvider {
    fn finalized_head(
        &self,
        query_id: [u8; 32],
    ) -> Result<node::PrivacyReleaseAnchorHeadV1, node::PrivacyReleaseAnchorErrorV1> {
        let head = self.head.lock().expect("release-anchor test lock");
        let head = (*head).unwrap_or_else(|| node::PrivacyReleaseAnchorHeadV1::genesis(query_id));
        if head.query_id() != query_id {
            return Err(node::PrivacyReleaseAnchorErrorV1::InvalidState);
        }
        Ok(head)
    }

    fn compare_and_set_finalized_head(
        &self,
        expected: node::PrivacyReleaseAnchorHeadV1,
        next: node::PrivacyReleaseAnchorHeadV1,
        _lease: &node::TransparencyLeaderLeaseGrantV1,
    ) -> Result<(), node::PrivacyReleaseAnchorErrorV1> {
        self.compare_and_set_calls.fetch_add(1, Ordering::SeqCst);
        let mut head = self.head.lock().expect("release-anchor test lock");
        let current = (*head)
            .unwrap_or_else(|| node::PrivacyReleaseAnchorHeadV1::genesis(expected.query_id()));
        if current != expected {
            return Err(node::PrivacyReleaseAnchorErrorV1::Conflict);
        }
        if !self.skip_write {
            *head = Some(next);
        }
        Ok(())
    }
}

impl node::TransparencyLeaderLeaseProviderV1 for TransparencyProvider {
    fn acquire(
        &self,
        request: &node::TransparencyLeaderLeaseAcquireRequestV1,
    ) -> Result<node::TransparencyLeaderLeaseGrantV1, node::TransparencyLeaderLeaseProviderErrorV1>
    {
        self.acquire_calls.fetch_add(1, Ordering::SeqCst);
        let mut active = self.active.lock().expect("leader-lease test lock");
        if active.is_some() {
            return Err(node::TransparencyLeaderLeaseProviderErrorV1::Conflict);
        }
        let fencing_token = request
            .fencing_floor()
            .checked_add(1)
            .ok_or(node::TransparencyLeaderLeaseProviderErrorV1::Internal)?;
        let grant = node::TransparencyLeaderLeaseGrantV1::try_new(
            Self::lease_id(fencing_token),
            request.scope(),
            fencing_token,
            request.acquire_at_unix(),
            request.expires_at_unix(),
            request.provider_binding().clone(),
        )
        .map_err(|_| node::TransparencyLeaderLeaseProviderErrorV1::Internal)?;
        *active = Some(grant.clone());
        Ok(grant)
    }

    fn renew(
        &self,
        request: &node::TransparencyLeaderLeaseRenewRequestV1,
    ) -> Result<node::TransparencyLeaderLeaseGrantV1, node::TransparencyLeaderLeaseProviderErrorV1>
    {
        self.renew_calls.fetch_add(1, Ordering::SeqCst);
        let mut active = self.active.lock().expect("leader-lease test lock");
        if active.as_ref() != Some(request.current_grant()) {
            return Err(node::TransparencyLeaderLeaseProviderErrorV1::Conflict);
        }
        let fencing_token = request
            .fencing_floor()
            .checked_add(1)
            .ok_or(node::TransparencyLeaderLeaseProviderErrorV1::Internal)?;
        let grant = node::TransparencyLeaderLeaseGrantV1::try_new(
            request.current_grant().lease_id(),
            request.current_grant().scope(),
            fencing_token,
            request.renew_at_unix(),
            request.expires_at_unix(),
            request.current_grant().provider_binding().clone(),
        )
        .map_err(|_| node::TransparencyLeaderLeaseProviderErrorV1::Internal)?;
        *active = Some(grant.clone());
        Ok(grant)
    }

    fn release(
        &self,
        request: &node::TransparencyLeaderLeaseReleaseRequestV1,
    ) -> Result<
        node::TransparencyLeaderLeaseReleaseReceiptV1,
        node::TransparencyLeaderLeaseProviderErrorV1,
    > {
        self.release_calls.fetch_add(1, Ordering::SeqCst);
        let mut active = self.active.lock().expect("leader-lease test lock");
        if active.as_ref() != Some(request.current_grant()) {
            return Err(node::TransparencyLeaderLeaseProviderErrorV1::Conflict);
        }
        let receipt = node::TransparencyLeaderLeaseReleaseReceiptV1::try_new(
            request.current_grant().lease_id(),
            request.current_grant().scope(),
            request.current_grant().fencing_token(),
            request.release_at_unix(),
            request.current_grant().provider_binding().clone(),
        )
        .map_err(|_| node::TransparencyLeaderLeaseProviderErrorV1::Internal)?;
        *active = None;
        Ok(receipt)
    }
}

struct PrivacyIo {
    handle: &'static str,
    receipt_handle: &'static str,
    revision: AtomicU64,
    drift_on_probe: bool,
    drift_after_read: bool,
    substitute_proof: bool,
    compare_and_append_calls: AtomicU64,
    read_calls: AtomicU64,
}

impl PrivacyIo {
    const fn exact() -> Self {
        Self {
            handle: TEST_FENCED_PRIVACY_PUBLISHER_HANDLE,
            receipt_handle: TEST_FENCED_PRIVACY_PUBLISHER_HANDLE,
            revision: AtomicU64::new(7),
            drift_on_probe: false,
            drift_after_read: false,
            substitute_proof: false,
            compare_and_append_calls: AtomicU64::new(0),
            read_calls: AtomicU64::new(0),
        }
    }

    const fn drifting() -> Self {
        Self {
            drift_on_probe: true,
            ..Self::exact()
        }
    }

    const fn substituted() -> Self {
        Self {
            handle: "governance-cas://sorafs/transparency/privacy-substitute",
            ..Self::exact()
        }
    }

    const fn substituted_receipt() -> Self {
        Self {
            receipt_handle: "governance-cas://sorafs/transparency/privacy-substitute",
            ..Self::exact()
        }
    }

    const fn drifting_after_read() -> Self {
        Self {
            drift_after_read: true,
            ..Self::exact()
        }
    }

    const fn substituted_proof() -> Self {
        Self {
            substitute_proof: true,
            ..Self::exact()
        }
    }
}

impl fmt::Debug for PrivacyIo {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("PrivacyIo(<runtime-only>)")
    }
}

impl node::FencedTransparencyPublisherV1 for PrivacyIo {
    fn handle(&self) -> &str {
        self.handle
    }

    fn qualification(&self) -> Result<node::GovernanceDagRuntimeProviderQualificationV1, String> {
        Ok(node::GovernanceDagRuntimeProviderQualificationV1::new(
            probed_revision(&self.revision, self.drift_on_probe),
            TEST_POLICY_DIGEST,
        ))
    }

    fn compare_and_append_privacy(
        &self,
        request: &node::FencedPrivacyPublicationRequestV1,
    ) -> Result<node::FencedPrivacyPublicationReceiptV1, node::FencedTransparencyPublishErrorV1>
    {
        self.compare_and_append_calls.fetch_add(1, Ordering::SeqCst);
        node::FencedPrivacyPublicationReceiptV1::from_verified_append(
            request,
            self.receipt_handle,
            node::GovernanceDagRuntimeProviderQualificationV1::new(
                self.revision.load(Ordering::SeqCst),
                TEST_POLICY_DIGEST,
            ),
        )
    }
}

impl node::FencedTransparencyAuthoritativeHeadReaderV1 for PrivacyIo {
    fn handle(&self) -> &str {
        self.handle
    }

    fn qualification(&self) -> Result<node::GovernanceDagRuntimeProviderQualificationV1, String> {
        Ok(node::GovernanceDagRuntimeProviderQualificationV1::new(
            probed_revision(&self.revision, self.drift_on_probe),
            TEST_POLICY_DIGEST,
        ))
    }

    fn read_authoritative_head_with_ancestry(
        &self,
        required_ancestors: &[node::FencedTransparencyTargetHeadV1],
        required_publications: &[node::FencedTransparencyPublicationInclusionV1],
    ) -> Result<node::FencedTransparencyHeadAncestryProofV1, String> {
        self.read_calls.fetch_add(1, Ordering::SeqCst);
        let authoritative_head = required_ancestors
            .iter()
            .copied()
            .max_by_key(|head| head.generation());
        let (verified_ancestors, verified_publications) = if self.substitute_proof {
            (Vec::new(), Vec::new())
        } else {
            (required_ancestors.to_vec(), required_publications.to_vec())
        };
        let proof = node::FencedTransparencyHeadAncestryProofV1::try_new(
            authoritative_head,
            verified_ancestors,
            verified_publications,
            [0x6A; 32],
        )
        .map_err(|_| "redacted test proof construction failure".to_owned())?;
        if self.drift_after_read {
            self.revision.fetch_add(1, Ordering::SeqCst);
        }
        Ok(proof)
    }
}

struct GatewayProbe {
    revision: AtomicU64,
    drift_on_probe: bool,
}

impl gateway::AcmeClient for GatewayProbe {
    fn qualification(
        &self,
    ) -> Result<gateway::AcmeClientIdentityV1, gateway::AcmeClientProbeError> {
        Ok(gateway::AcmeClientIdentityV1 {
            provider_handle: TEST_ACME_HANDLE.to_owned(),
            revision: probed_revision(&self.revision, self.drift_on_probe),
            policy_digest: TEST_POLICY_DIGEST,
            test_marked: false,
        })
    }

    fn order_certificate(
        &self,
        _order: &gateway::CertificateOrder,
    ) -> Result<gateway::CertificateBundle, gateway::AcmeClientError> {
        Err(gateway::AcmeClientError::Rejected)
    }
}

impl gateway::GatewayComplianceFeedTransport for GatewayProbe {
    fn qualification(
        &self,
    ) -> Result<
        gateway::GatewayComplianceFeedTransportIdentityV1,
        gateway::GatewayComplianceFeedTransportProbeError,
    > {
        Ok(gateway::GatewayComplianceFeedTransportIdentityV1 {
            provider_handle: TEST_COMPLIANCE_HANDLE.to_owned(),
            revision: probed_revision(&self.revision, self.drift_on_probe),
            policy_digest: TEST_POLICY_DIGEST,
            test_marked: false,
        })
    }

    fn resolve(
        &self,
        _hostname: &str,
        _timeout: Duration,
    ) -> Result<Vec<std::net::IpAddr>, gateway::GatewayComplianceError> {
        Err(gateway::GatewayComplianceError::FeedTransportOperationFailed)
    }

    fn fetch(
        &self,
        _request: &gateway::GatewayComplianceFetchRequest,
    ) -> Result<gateway::GatewayComplianceFetchResponse, gateway::GatewayComplianceError> {
        Err(gateway::GatewayComplianceError::FeedTransportOperationFailed)
    }
}

#[derive(Debug)]
struct PorArchive {
    binding: node::PorFinalizedReplayArchiveBindingV1,
    later_binding: Option<node::PorFinalizedReplayArchiveBindingV1>,
    binding_calls: AtomicU64,
}

#[derive(Clone, Debug, PartialEq, Eq, Decode, Encode)]
struct PorChallengeState {
    challenge: manifest::por::PorChallengeV1,
    proof_digest: Option<[u8; 32]>,
    proof_submitted_at: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Decode, Encode)]
#[norito(schema_name = "node::por::PorFinalizedReplayArchiveRecordV1")]
struct PorArchiveRecord {
    finalized: PorFinalizedState,
}

#[derive(Clone, Debug, PartialEq, Eq, Decode, Encode)]
struct PorFinalizedState {
    state: PorChallengeState,
    verdict: manifest::por::AuditVerdictV1,
    stats: node::PorVerdictStats,
    repair_task_id: Option<[u8; 32]>,
    reputation_sequence: u64,
    reputation_terminal: model::sorafs::reputation::PorTerminalOutcomeV1,
}

impl PorArchive {
    fn exact(binding: node::PorFinalizedReplayArchiveBindingV1) -> Self {
        Self {
            binding,
            later_binding: None,
            binding_calls: AtomicU64::new(0),
        }
    }

    fn drifting(
        binding: node::PorFinalizedReplayArchiveBindingV1,
        later_binding: node::PorFinalizedReplayArchiveBindingV1,
    ) -> Self {
        Self {
            binding,
            later_binding: Some(later_binding),
            binding_calls: AtomicU64::new(0),
        }
    }
}

impl node::PorFinalizedReplayArchiveV1 for PorArchive {
    fn runtime_handle(&self) -> &str {
        TEST_POR_ARCHIVE_HANDLE
    }

    fn binding(
        &self,
    ) -> Result<
        node::PorFinalizedReplayArchiveBindingV1,
        node::PorFinalizedReplayArchiveExternalErrorV1,
    > {
        let call = self.binding_calls.fetch_add(1, Ordering::SeqCst);
        Ok(if call == 0 {
            self.binding
        } else {
            self.later_binding.unwrap_or(self.binding)
        })
    }

    fn check_readiness(&self) -> Result<(), node::PorFinalizedReplayArchiveExternalErrorV1> {
        Ok(())
    }

    fn current_head(
        &self,
    ) -> Result<
        Option<node::PorFinalizedReplayArchiveReceiptV1>,
        node::PorFinalizedReplayArchiveExternalErrorV1,
    > {
        Ok(None)
    }

    fn append(
        &self,
        _record: &node::PorFinalizedReplayArchiveRecordV1,
        _expected_previous_head: Option<[u8; 32]>,
    ) -> Result<
        node::PorFinalizedReplayArchiveReceiptV1,
        node::PorFinalizedReplayArchiveExternalErrorV1,
    > {
        Err(node::PorFinalizedReplayArchiveExternalErrorV1::Rejected)
    }

    fn lookup(
        &self,
        _challenge_id: [u8; 32],
        _expected_checkpoint_head: node::PorFinalizedReplayArchiveReceiptV1,
        _proof_bounds: node::PorFinalizedReplayArchiveProofBoundsV1,
    ) -> Result<
        node::PorFinalizedReplayArchiveLookupV1,
        node::PorFinalizedReplayArchiveExternalErrorV1,
    > {
        Err(node::PorFinalizedReplayArchiveExternalErrorV1::Rejected)
    }
}

#[derive(Debug)]
struct PopRegistry {
    revision: AtomicU64,
    drift_on_probe: bool,
}

impl pop_api::PopCredentialRuntimeProviderRegistryV1 for PopRegistry {
    fn handle(&self) -> &str {
        TEST_POP_HANDLE
    }

    fn qualification(
        &self,
    ) -> Result<
        pop_api::PopCredentialRuntimeProviderQualificationV1,
        pop_api::PopCredentialRuntimeProviderRegistryErrorV1,
    > {
        let revision = if self.drift_on_probe {
            self.revision.fetch_add(1, Ordering::SeqCst)
        } else {
            self.revision.load(Ordering::SeqCst)
        };
        Ok(pop_api::PopCredentialRuntimeProviderQualificationV1::new(
            revision,
            TEST_POLICY_DIGEST,
        ))
    }

    fn resolve(
        &self,
        _bindings: &pop_api::PopCredentialRuntimeProviderBindingsV1,
    ) -> Result<
        pop_api::PopCredentialRuntimeSecretsV1,
        pop_api::PopCredentialRuntimeProviderRegistryErrorV1,
    > {
        Err(pop_api::PopCredentialRuntimeProviderRegistryErrorV1::Unavailable)
    }
}

#[derive(Debug)]
enum ReadyProbe {
    Stable,
    Drift,
    Block {
        entered: Arc<std::sync::Barrier>,
        release: Arc<std::sync::Barrier>,
        error: Option<&'static str>,
    },
}

#[derive(Debug)]
struct ScriptedReadySigner {
    qualification_calls: AtomicU64,
    second_probe: ReadyProbe,
}

impl ScriptedReadySigner {
    fn new(second_probe: ReadyProbe) -> Self {
        Self {
            qualification_calls: AtomicU64::new(0),
            second_probe,
        }
    }

    fn stable() -> Self {
        Self::new(ReadyProbe::Stable)
    }
}

impl node::GovernanceDagRuntimeSigner for ScriptedReadySigner {
    fn handle(&self) -> &str {
        TEST_SIGNER_HANDLE
    }

    fn qualification(&self) -> Result<node::GovernanceDagRuntimeProviderQualificationV1, String> {
        let call = self.qualification_calls.fetch_add(1, Ordering::SeqCst);
        match &self.second_probe {
            ReadyProbe::Drift if call != 0 => {
                return Ok(node::GovernanceDagRuntimeProviderQualificationV1::new(
                    8,
                    TEST_POLICY_DIGEST,
                ));
            }
            ReadyProbe::Block {
                entered,
                release,
                error,
            } if call == 1 => {
                entered.wait();
                release.wait();
                if let Some(error) = error {
                    return Err((*error).to_owned());
                }
            }
            ReadyProbe::Stable | ReadyProbe::Drift | ReadyProbe::Block { .. } => {}
        }
        Ok(node::GovernanceDagRuntimeProviderQualificationV1::new(
            7,
            TEST_POLICY_DIGEST,
        ))
    }

    fn publisher_peer_id(&self) -> &[u8] {
        b"12D3KooWRuntimeBrokerServerPrimary"
    }

    fn public_key(&self) -> [u8; 32] {
        TEST_SIGNER_KEY
    }

    fn sign(&self, _payload: &[u8]) -> Result<[u8; 64], String> {
        Ok([0xA5; 64])
    }
}

#[derive(Debug)]
struct AppealSigner {
    sign_calls: AtomicU64,
}

impl AppealSigner {
    const fn exact() -> Self {
        Self {
            sign_calls: AtomicU64::new(0),
        }
    }

    fn keypair(&self) -> iroha_crypto::KeyPair {
        ed25519_keypair(0x96)
    }
}

impl torii::SoraFsAppealFinanceTransactionSigner for AppealSigner {
    fn handle(&self) -> &str {
        TEST_APPEAL_FINANCE_SIGNER_HANDLE
    }

    fn public_key(
        &self,
    ) -> Result<iroha_crypto::PublicKey, torii::SoraFsAppealFinanceSigningError> {
        Ok(self.keypair().public_key().clone())
    }

    fn qualification(
        &self,
    ) -> Result<
        node::appeal_finance_transaction_forwarder::AppealFinanceRuntimeProviderQualificationV1,
        torii::SoraFsAppealFinanceSigningError,
    > {
        Ok(node::appeal_finance_transaction_forwarder::AppealFinanceRuntimeProviderQualificationV1::new(
            7,
            TEST_POLICY_DIGEST,
        ))
    }

    fn sign(
        &self,
        payload: TransactionPayload,
    ) -> Result<SignedTransaction, torii::SoraFsAppealFinanceSigningError> {
        self.sign_calls.fetch_add(1, Ordering::Relaxed);
        TransactionBuilder::from_payload(payload)
            .map_err(|_| torii::SoraFsAppealFinanceSigningError::Refused)?
            .try_sign(self.keypair().private_key())
            .map_err(|_| torii::SoraFsAppealFinanceSigningError::Refused)
    }
}

fn request_auth_keypair() -> iroha_crypto::KeyPair {
    ed25519_keypair(0x83)
}

fn request_auth_public_key() -> [u8; 32] {
    let keypair = request_auth_keypair();
    let public_key = keypair.public_key().to_bytes().1;
    let mut bytes = [0_u8; 32];
    bytes.copy_from_slice(&public_key);
    bytes
}

#[derive(Debug)]
struct RequestAuthenticator {
    public_key_override: Option<[u8; 32]>,
    nonce: AtomicU64,
}

impl RequestAuthenticator {
    const fn exact() -> Self {
        Self {
            public_key_override: None,
            nonce: AtomicU64::new(1),
        }
    }

    const fn with_public_key(public_key: [u8; 32]) -> Self {
        Self {
            public_key_override: Some(public_key),
            nonce: AtomicU64::new(1),
        }
    }
}

impl node::GovernanceDagRequestAuthenticator for RequestAuthenticator {
    fn handle(&self) -> &str {
        TEST_IPFS_AUTH_HANDLE
    }

    fn qualification(&self) -> Result<node::GovernanceDagRuntimeProviderQualificationV1, String> {
        Ok(node::GovernanceDagRuntimeProviderQualificationV1::new(
            7,
            TEST_POLICY_DIGEST,
        ))
    }

    fn public_key(&self) -> [u8; 32] {
        self.public_key_override
            .unwrap_or_else(request_auth_public_key)
    }

    fn authenticate(
        &self,
        request: &node::GovernanceDagCanonicalRequestV1,
    ) -> Result<node::GovernanceDagRequestAuthenticationEnvelopeV1, String> {
        if request.scope() != node::GovernanceDagAuthenticationScope::Ipfs {
            return Err("redacted request-auth scope rejection".to_owned());
        }
        let issued_at_unix_secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| "redacted request-auth clock failure".to_owned())?
            .as_secs();
        let expires_at_unix_secs = issued_at_unix_secs
            .checked_add(30)
            .ok_or_else(|| "redacted request-auth clock failure".to_owned())?;
        let sequence = self.nonce.fetch_add(1, Ordering::Relaxed);
        let mut nonce = request.request_digest();
        nonce[..8].copy_from_slice(&sequence.to_be_bytes());
        let public_key = self.public_key();
        let payload = node::GovernanceDagRequestAuthenticationEnvelopeV1::signing_payload(
            request,
            issued_at_unix_secs,
            expires_at_unix_secs,
            nonce,
            public_key,
        );
        let signature =
            iroha_crypto::Signature::try_new(request_auth_keypair().private_key(), &payload)
                .map_err(|_| "redacted request-auth signing failure".to_owned())?;
        let mut signature_bytes = [0_u8; 64];
        signature_bytes.copy_from_slice(signature.payload());
        node::GovernanceDagRequestAuthenticationEnvelopeV1::try_new(
            request,
            issued_at_unix_secs,
            expires_at_unix_secs,
            nonce,
            public_key,
            signature_bytes,
        )
        .map_err(str::to_owned)
    }
}

#[derive(Clone, Copy)]
enum NativeSignerMode {
    Exact,
    InvalidSignature,
    DriftAfterSign,
}

struct NativeSigner {
    role: torii::SorafsNativeTransactionSignerRoleV1,
    handle: &'static str,
    seed: u8,
    mode: NativeSignerMode,
    sign_calls: AtomicU64,
    signed: AtomicBool,
}

impl NativeSigner {
    fn exact(role: torii::SorafsNativeTransactionSignerRoleV1) -> Self {
        Self {
            role,
            handle: native_test_handle(role),
            seed: native_test_seed(role),
            mode: NativeSignerMode::Exact,
            sign_calls: AtomicU64::new(0),
            signed: AtomicBool::new(false),
        }
    }

    fn with_role(mut self, role: torii::SorafsNativeTransactionSignerRoleV1) -> Self {
        self.role = role;
        self
    }

    fn with_seed(mut self, seed: u8) -> Self {
        self.seed = seed;
        self
    }

    fn with_mode(mut self, mode: NativeSignerMode) -> Self {
        self.mode = mode;
        self
    }

    fn keypair(&self) -> iroha_crypto::KeyPair {
        ed25519_keypair(self.seed)
    }

    fn binding(&self) -> torii::SorafsNativeTransactionSignerBindingV1 {
        let public_key = self.keypair().public_key().clone();
        torii::SorafsNativeTransactionSignerBindingV1::try_new(
            self.role,
            self.handle,
            AccountId::new(public_key.clone()),
            public_key,
            torii::SorafsNativeTransactionSignerQualificationV1::new(7, TEST_POLICY_DIGEST),
        )
        .expect("construct native transaction signer test binding")
    }

    fn sign_payload(&self, payload: TransactionPayload) -> Result<SignedTransaction, ()> {
        self.sign_calls.fetch_add(1, Ordering::Relaxed);
        let signed = match self.mode {
            NativeSignerMode::Exact | NativeSignerMode::DriftAfterSign => {
                TransactionBuilder::from_payload(payload)
                    .map_err(|_| ())?
                    .try_sign(self.keypair().private_key())
                    .map_err(|_| ())?
            }
            NativeSignerMode::InvalidSignature => {
                let wrong = ed25519_keypair(0xF1);
                let signature = iroha_crypto::Signature::try_new(
                    wrong.private_key(),
                    b"invalid-native-transaction-preimage",
                )
                .map_err(|_| ())?;
                TransactionBuilder::from_payload(payload)
                    .map_err(|_| ())?
                    .build_with_signature(signature)
            }
        };
        if matches!(self.mode, NativeSignerMode::DriftAfterSign) {
            self.signed.store(true, Ordering::Release);
        }
        Ok(signed)
    }
}

fn native_test_handle(role: torii::SorafsNativeTransactionSignerRoleV1) -> &'static str {
    match role {
        torii::SorafsNativeTransactionSignerRoleV1::ProofOutcome => {
            "hsm://sorafs/proof-outcome/broker-primary"
        }
        torii::SorafsNativeTransactionSignerRoleV1::Repair => "hsm://sorafs/repair/broker-primary",
        torii::SorafsNativeTransactionSignerRoleV1::Reserve => {
            "hsm://sorafs/reserve/broker-primary"
        }
        torii::SorafsNativeTransactionSignerRoleV1::Orderbook => {
            "hsm://sorafs/orderbook/broker-primary"
        }
    }
}

const fn native_test_seed(role: torii::SorafsNativeTransactionSignerRoleV1) -> u8 {
    match role {
        torii::SorafsNativeTransactionSignerRoleV1::ProofOutcome => 0x91,
        torii::SorafsNativeTransactionSignerRoleV1::Repair => 0x92,
        torii::SorafsNativeTransactionSignerRoleV1::Reserve => 0x93,
        torii::SorafsNativeTransactionSignerRoleV1::Orderbook => 0x94,
    }
}

impl torii::SorafsNativeTransactionSignerProviderV1 for NativeSigner {
    fn role(&self) -> torii::SorafsNativeTransactionSignerRoleV1 {
        self.role
    }

    fn handle(&self) -> &str {
        self.handle
    }

    fn authority(&self) -> AccountId {
        AccountId::new(self.keypair().public_key().clone())
    }

    fn public_key(
        &self,
    ) -> Result<iroha_crypto::PublicKey, torii::SorafsNativeTransactionSignerProbeErrorV1> {
        Ok(self.keypair().public_key().clone())
    }

    fn qualification(
        &self,
    ) -> Result<
        torii::SorafsNativeTransactionSignerQualificationV1,
        torii::SorafsNativeTransactionSignerProbeErrorV1,
    > {
        let revision = if self.signed.load(Ordering::Acquire) {
            8
        } else {
            7
        };
        Ok(torii::SorafsNativeTransactionSignerQualificationV1::new(
            revision,
            TEST_POLICY_DIGEST,
        ))
    }
}

macro_rules! impl_server_test_native_signer {
    ($trait_name:ident, $error:ident) => {
        impl torii::$trait_name for NativeSigner {
            fn sign(
                &self,
                payload: TransactionPayload,
            ) -> Result<SignedTransaction, torii::$error> {
                self.sign_payload(payload)
                    .map_err(|()| torii::$error::Refused)
            }
        }
    };
}

impl_server_test_native_signer!(
    SoraFsProofOutcomeTransactionSigner,
    SoraFsProofOutcomeSigningError
);
impl_server_test_native_signer!(
    SoraFsRepairTransactionSigner,
    SoraFsRepairTransactionSigningError
);
impl_server_test_native_signer!(
    SoraFsReserveTransactionSigner,
    SoraFsReserveTransactionSigningError
);
impl_server_test_native_signer!(
    SoraFsOrderbookTransactionSigner,
    SoraFsOrderbookTransactionSigningError
);

#[derive(Clone, Copy, Debug)]
enum ModerationSignerMode {
    Exact,
    InvalidSignature,
    SubstitutedPayload,
    DriftAfterSign,
    DriftOnSecondQualification,
}

#[derive(Debug)]
struct ModerationSigner {
    handle: String,
    revision: AtomicU64,
    mode: ModerationSignerMode,
    qualification_calls: AtomicU64,
    sign_calls: AtomicU64,
    signed: AtomicBool,
}

impl ModerationSigner {
    fn exact() -> Self {
        Self {
            handle: TEST_MODERATION_TRANSACTION_SIGNER_HANDLE.to_owned(),
            revision: AtomicU64::new(7),
            mode: ModerationSignerMode::Exact,
            qualification_calls: AtomicU64::new(0),
            sign_calls: AtomicU64::new(0),
            signed: AtomicBool::new(false),
        }
    }

    fn with_handle(mut self, handle: &str) -> Self {
        self.handle = handle.to_owned();
        self
    }

    fn with_revision(self, revision: u64) -> Self {
        self.revision.store(revision, Ordering::Release);
        self
    }

    fn with_mode(mut self, mode: ModerationSignerMode) -> Self {
        self.mode = mode;
        self
    }

    fn keypair(&self) -> iroha_crypto::KeyPair {
        ed25519_keypair(0x95)
    }
}

impl moderation::ModerationRuntimeProviderV1 for ModerationSigner {
    fn handle(&self) -> &str {
        &self.handle
    }

    fn qualification(
        &self,
    ) -> Result<
        moderation::ModerationRuntimeProviderQualificationV1,
        moderation::ModerationRuntimeProviderReadinessErrorV1,
    > {
        let qualification_call = self.qualification_calls.fetch_add(1, Ordering::AcqRel);
        let drifted = (matches!(self.mode, ModerationSignerMode::DriftOnSecondQualification)
            && qualification_call != 0)
            || (matches!(self.mode, ModerationSignerMode::DriftAfterSign)
                && self.signed.load(Ordering::Acquire));
        Ok(moderation::ModerationRuntimeProviderQualificationV1::new(
            self.revision.load(Ordering::Acquire) + if drifted { 1 } else { 0 },
            TEST_POLICY_DIGEST,
        ))
    }
}

impl moderation_runtime::ModerationSignedTransactionSignerV1 for ModerationSigner {
    fn sign(
        &self,
        payload: TransactionPayload,
    ) -> Result<SignedTransaction, moderation_runtime::ModerationSigningFailureV1> {
        self.sign_calls.fetch_add(1, Ordering::Relaxed);
        let signed = match self.mode {
            ModerationSignerMode::Exact
            | ModerationSignerMode::DriftAfterSign
            | ModerationSignerMode::DriftOnSecondQualification => {
                TransactionBuilder::from_payload(payload)
                    .map_err(|_| moderation_runtime::ModerationSigningFailureV1::Refused)?
                    .try_sign(self.keypair().private_key())
                    .map_err(|_| moderation_runtime::ModerationSigningFailureV1::Refused)?
            }
            ModerationSignerMode::InvalidSignature => {
                let wrong = ed25519_keypair(0xF2);
                let signature = iroha_crypto::Signature::try_new(
                    wrong.private_key(),
                    b"invalid-moderation-transaction-preimage",
                )
                .map_err(|_| moderation_runtime::ModerationSigningFailureV1::Refused)?;
                TransactionBuilder::from_payload(payload)
                    .map_err(|_| moderation_runtime::ModerationSigningFailureV1::Refused)?
                    .build_with_signature(signature)
            }
            ModerationSignerMode::SubstitutedPayload => {
                let substituted = TransactionBuilder::new(
                    model::ChainId::from("server-test-chain-substituted"),
                    payload.authority().clone(),
                    FeePaymentIntent::authority(Vec::new(), None),
                )
                .into_payload()
                .map_err(|_| moderation_runtime::ModerationSigningFailureV1::Refused)?;
                TransactionBuilder::from_payload(substituted)
                    .map_err(|_| moderation_runtime::ModerationSigningFailureV1::Refused)?
                    .try_sign(self.keypair().private_key())
                    .map_err(|_| moderation_runtime::ModerationSigningFailureV1::Refused)?
            }
        };
        if matches!(self.mode, ModerationSignerMode::DriftAfterSign) {
            self.signed.store(true, Ordering::Release);
        }
        Ok(signed)
    }
}

#[derive(Clone, Copy, Debug)]
enum DeliveryMode {
    Exact,
    NotDelivered,
    Ambiguous,
    Permanent,
    DriftAfterDelivery,
    DriftOnSecondQualification,
    InvalidReceipt,
}

fn delivery_failure_cases() -> [(DeliveryMode, BrokerError); 4] {
    [
        (DeliveryMode::NotDelivered, BrokerError::Unavailable),
        (DeliveryMode::Ambiguous, BrokerError::Ambiguous),
        (DeliveryMode::Permanent, BrokerError::Rejected),
        (DeliveryMode::DriftAfterDelivery, BrokerError::Ambiguous),
    ]
}

#[derive(Debug)]
struct DeliveryProbe {
    handle: String,
    mode: DeliveryMode,
    qualification_calls: AtomicU64,
    delivery_calls: AtomicU64,
    delivered: AtomicBool,
}

impl DeliveryProbe {
    fn new(handle: &str) -> Self {
        Self {
            handle: handle.to_owned(),
            mode: DeliveryMode::Exact,
            qualification_calls: AtomicU64::new(0),
            delivery_calls: AtomicU64::new(0),
            delivered: AtomicBool::new(false),
        }
    }

    fn qualification(&self) -> moderation::ModerationRuntimeProviderQualificationV1 {
        let call = self.qualification_calls.fetch_add(1, Ordering::AcqRel);
        let drifted = (matches!(self.mode, DeliveryMode::DriftOnSecondQualification) && call != 0)
            || (matches!(self.mode, DeliveryMode::DriftAfterDelivery)
                && self.delivered.load(Ordering::Acquire));
        moderation::ModerationRuntimeProviderQualificationV1::new(
            7 + u64::from(drifted),
            TEST_POLICY_DIGEST,
        )
    }

    fn begin_delivery(&self) -> DeliveryMode {
        self.delivery_calls.fetch_add(1, Ordering::Relaxed);
        self.mode
    }

    fn delivery_count(&self) -> u64 {
        self.delivery_calls.load(Ordering::Relaxed)
    }
}

#[derive(Debug)]
struct DeliveryBoundary {
    probe: DeliveryProbe,
    handoff_kind: Option<moderation::ModerationTerminalHandoffKindV1>,
    handoffs: Mutex<Vec<([u8; 32], Vec<u8>)>>,
    panels: Mutex<
        Vec<(
            [u8; 32],
            Vec<u8>,
            moderation::ModerationPanelNotificationDeliveryReceiptV1,
        )>,
    >,
}

impl DeliveryBoundary {
    fn handoff(kind: moderation::ModerationTerminalHandoffKindV1) -> Self {
        let handle = match kind {
            moderation::ModerationTerminalHandoffKindV1::Settlement => {
                TEST_MODERATION_SETTLEMENT_HANDLE
            }
            moderation::ModerationTerminalHandoffKindV1::Publication => {
                TEST_MODERATION_PUBLICATION_HANDLE
            }
        };
        Self {
            probe: DeliveryProbe::new(handle),
            handoff_kind: Some(kind),
            handoffs: Mutex::new(Vec::new()),
            panels: Mutex::new(Vec::new()),
        }
    }

    fn panel() -> Self {
        Self {
            probe: DeliveryProbe::new(TEST_MODERATION_PANEL_HANDLE),
            handoff_kind: None,
            handoffs: Mutex::new(Vec::new()),
            panels: Mutex::new(Vec::new()),
        }
    }

    fn with_handle(mut self, handle: &str) -> Self {
        self.probe.handle = handle.to_owned();
        self
    }

    fn with_mode(mut self, mode: DeliveryMode) -> Self {
        self.probe.mode = mode;
        self
    }
}

impl moderation::ModerationRuntimeProviderV1 for DeliveryBoundary {
    fn handle(&self) -> &str {
        &self.probe.handle
    }

    fn qualification(
        &self,
    ) -> Result<
        moderation::ModerationRuntimeProviderQualificationV1,
        moderation::ModerationRuntimeProviderReadinessErrorV1,
    > {
        Ok(self.probe.qualification())
    }
}

impl moderation_runtime::ModerationDurableHandoffBoundaryV1 for DeliveryBoundary {
    fn deliver_once(
        &self,
        request: &moderation_runtime::ModerationDurableHandoffRequestV1,
    ) -> Result<
        moderation_runtime::ModerationDurableHandoffOutcomeV1,
        moderation_runtime::ModerationDurableHandoffFailureV1,
    > {
        use moderation_runtime::{
            ModerationDurableHandoffFailureV1 as Failure,
            ModerationDurableHandoffOutcomeV1 as Outcome,
        };

        match self.probe.begin_delivery() {
            DeliveryMode::NotDelivered => return Err(Failure::NotDelivered),
            DeliveryMode::Ambiguous => return Err(Failure::Ambiguous),
            DeliveryMode::Permanent => return Err(Failure::Permanent),
            _ => {}
        }
        if Some(request.handoff.kind) != self.handoff_kind
            || norito::to_bytes(&request.handoff).ok().as_deref()
                != Some(request.canonical_handoff.as_slice())
        {
            return Err(Failure::Permanent);
        }
        let mut retained = self.handoffs.lock().expect("handoff retention lock");
        if let Some((_, canonical)) = retained
            .iter()
            .find(|(handoff_id, _)| *handoff_id == request.handoff.handoff_id)
        {
            return if canonical == &request.canonical_handoff {
                Ok(Outcome::AlreadyDelivered)
            } else {
                Err(Failure::Permanent)
            };
        }
        retained.push((
            request.handoff.handoff_id,
            request.canonical_handoff.clone(),
        ));
        self.probe.delivered.store(true, Ordering::Release);
        Ok(Outcome::Delivered)
    }
}

impl moderation_runtime::ModerationDurablePanelNotificationBoundaryV1 for DeliveryBoundary {
    fn deliver_once(
        &self,
        request: &moderation_runtime::ModerationDurablePanelNotificationRequestV1,
    ) -> Result<
        moderation::ModerationPanelNotificationDeliveryReceiptV1,
        moderation::ModerationPanelNotificationFailureV1,
    > {
        use moderation::ModerationPanelNotificationFailureV1 as Failure;

        match self.probe.begin_delivery() {
            DeliveryMode::NotDelivered => return Err(Failure::NotDelivered),
            DeliveryMode::Ambiguous => return Err(Failure::Ambiguous),
            DeliveryMode::Permanent => return Err(Failure::Permanent),
            _ => {}
        }
        if norito::to_bytes(&request.notification).ok().as_deref()
            != Some(request.canonical_notification.as_slice())
        {
            return Err(Failure::Permanent);
        }
        let mut retained = self.panels.lock().expect("notification retention lock");
        if let Some((_, canonical, receipt)) = retained.iter().find(|(notification_id, _, _)| {
            *notification_id == request.notification.notification_id
        }) {
            return if canonical == &request.canonical_notification {
                Ok(*receipt)
            } else {
                Err(Failure::Permanent)
            };
        }
        let mut receipt = moderation::ModerationPanelNotificationDeliveryReceiptV1 {
            notification_id: request.notification.notification_id,
            receipt_digest: [0x6C; 32],
            delivered_at_unix_ms: request.notification.source_occurred_at_unix_ms + 1,
        };
        if matches!(self.probe.mode, DeliveryMode::InvalidReceipt) {
            receipt.notification_id = [0xFE; 32];
        }
        retained.push((
            request.notification.notification_id,
            request.canonical_notification.clone(),
            receipt,
        ));
        self.probe.delivered.store(true, Ordering::Release);
        Ok(receipt)
    }
}

#[derive(Debug)]
struct KeyWrapper {
    handle: String,
    revision: AtomicU64,
    policy_digest: [u8; 32],
    active_key_id: String,
    drift_after_wrap: bool,
    drift_after_unwrap: bool,
    zero_unwrap_output: bool,
    wrap_failure: Option<node::ModerationQuarantineKeyOperationErrorV1>,
    unwrap_failure: Option<node::ModerationQuarantineKeyOperationErrorV1>,
}

impl KeyWrapper {
    fn exact() -> Self {
        Self {
            handle: TEST_MODERATION_HANDLE.to_owned(),
            revision: AtomicU64::new(7),
            policy_digest: TEST_POLICY_DIGEST,
            active_key_id: TEST_MODERATION_KEY_ID.to_owned(),
            drift_after_wrap: false,
            drift_after_unwrap: false,
            zero_unwrap_output: false,
            wrap_failure: None,
            unwrap_failure: None,
        }
    }

    fn with_handle(mut self, handle: &str) -> Self {
        self.handle = handle.to_owned();
        self
    }

    fn with_revision(self, revision: u64) -> Self {
        self.revision.store(revision, Ordering::Release);
        self
    }

    fn with_active_key_id(mut self, active_key_id: &str) -> Self {
        self.active_key_id = active_key_id.to_owned();
        self
    }

    fn with_post_wrap_drift(mut self) -> Self {
        self.drift_after_wrap = true;
        self
    }

    fn with_post_unwrap_drift(mut self) -> Self {
        self.drift_after_unwrap = true;
        self
    }

    fn with_zero_unwrap_output(mut self) -> Self {
        self.zero_unwrap_output = true;
        self
    }

    fn with_wrap_failure(mut self, failure: node::ModerationQuarantineKeyOperationErrorV1) -> Self {
        self.wrap_failure = Some(failure);
        self
    }

    fn with_unwrap_failure(
        mut self,
        failure: node::ModerationQuarantineKeyOperationErrorV1,
    ) -> Self {
        self.unwrap_failure = Some(failure);
        self
    }
}

impl node::ModerationQuarantineKeyWrapper for KeyWrapper {
    fn provider_handle(&self) -> &str {
        &self.handle
    }

    fn qualification(
        &self,
    ) -> Result<
        node::ModerationQuarantineKeyProviderQualificationV1,
        node::ModerationQuarantineKeyProviderReadinessErrorV1,
    > {
        Ok(node::ModerationQuarantineKeyProviderQualificationV1::new(
            self.revision.load(Ordering::Acquire),
            self.policy_digest,
        ))
    }

    fn active_key_id(&self) -> &str {
        &self.active_key_id
    }

    fn wrap_dek(
        &self,
        context_digest: [u8; 32],
        dek: &[u8; 32],
    ) -> Result<Vec<u8>, node::ModerationQuarantineKeyOperationErrorV1> {
        if let Some(failure) = self.wrap_failure {
            return Err(failure);
        }
        let mut wrapped = context_digest.to_vec();
        wrapped.extend(
            dek.iter()
                .zip(context_digest)
                .map(|(plain, context)| plain ^ context),
        );
        if self.drift_after_wrap {
            self.revision.store(8, Ordering::Release);
        }
        Ok(wrapped)
    }

    fn unwrap_dek(
        &self,
        key_id: &str,
        context_digest: [u8; 32],
        wrapped_dek: &[u8],
    ) -> Result<[u8; 32], node::ModerationQuarantineKeyOperationErrorV1> {
        if let Some(failure) = self.unwrap_failure {
            return Err(failure);
        }
        if key_id != self.active_key_id
            || wrapped_dek.len() != 64
            || wrapped_dek[..32] != context_digest
        {
            return Err(node::ModerationQuarantineKeyOperationErrorV1::Rejected);
        }
        let mut dek = [0_u8; 32];
        for (output, (wrapped, context)) in dek
            .iter_mut()
            .zip(wrapped_dek[32..].iter().zip(context_digest))
        {
            *output = wrapped ^ context;
        }
        if self.zero_unwrap_output {
            dek.fill(0);
        }
        if self.drift_after_unwrap {
            self.revision.store(8, Ordering::Release);
        }
        Ok(dek)
    }
}

#[derive(Debug)]
struct RetentionAuthority {
    handle: String,
    revision: u64,
    policy_digest: [u8; 32],
}

impl RetentionAuthority {
    fn exact() -> Self {
        Self {
            handle: TEST_REPUTATION_RETENTION_HANDLE.to_owned(),
            revision: 7,
            policy_digest: TEST_POLICY_DIGEST,
        }
    }
}

impl retention::ReputationFinalizedArchiveRetentionAuthorityV1 for RetentionAuthority {
    fn handle(&self) -> &str {
        &self.handle
    }

    fn qualification(
        &self,
    ) -> Result<
        retention::ReputationFinalizedArchiveRetentionAuthorityQualificationV1,
        retention::ReputationFinalizedArchiveRetentionAuthorityExternalErrorV1,
    > {
        Ok(
            retention::ReputationFinalizedArchiveRetentionAuthorityQualificationV1::new(
                self.revision,
                self.policy_digest,
            ),
        )
    }

    fn load_latest(
        &self,
        _chain_id: &model::ChainId,
    ) -> Result<
        Option<retention::ReputationFinalizedArchiveRetentionApprovalRecordV1>,
        retention::ReputationFinalizedArchiveRetentionAuthorityExternalErrorV1,
    > {
        Ok(None)
    }

    fn compare_and_swap_latest(
        &self,
        _chain_id: &model::ChainId,
        _expected_revision: Option<[u8; 32]>,
        _next: &retention::ReputationFinalizedArchiveRetentionApprovalRecordV1,
    ) -> Result<(), retention::ReputationFinalizedArchiveRetentionAuthorityExternalErrorV1> {
        Err(retention::ReputationFinalizedArchiveRetentionAuthorityExternalErrorV1::Rejected)
    }
}

#[derive(Debug)]
struct CheckpointStore {
    handle: String,
    revision: AtomicU64,
    policy_digest: [u8; 32],
    records: Mutex<
        Vec<(
            node::GovernanceDagSealedStateSlot,
            node::GovernanceDagSealedStateRecord,
        )>,
    >,
    compare_and_swap_calls: AtomicU64,
    delete_calls: AtomicU64,
    drift_after_compare_and_swap: bool,
}

impl CheckpointStore {
    fn new(handle: &str, revision: u64) -> Self {
        Self {
            handle: handle.to_owned(),
            revision: AtomicU64::new(revision),
            policy_digest: TEST_POLICY_DIGEST,
            records: Mutex::new(Vec::new()),
            compare_and_swap_calls: AtomicU64::new(0),
            delete_calls: AtomicU64::new(0),
            drift_after_compare_and_swap: false,
        }
    }

    fn with_record(
        self,
        slot: node::GovernanceDagSealedStateSlot,
        record: node::GovernanceDagSealedStateRecord,
    ) -> Self {
        self.records
            .lock()
            .expect("lock lax checkpoint records")
            .push((slot, record));
        self
    }

    fn with_post_compare_and_swap_drift(mut self) -> Self {
        self.drift_after_compare_and_swap = true;
        self
    }

    fn with_policy_digest(mut self, policy_digest: [u8; 32]) -> Self {
        self.policy_digest = policy_digest;
        self
    }
}

impl node::GovernanceDagSealedCheckpointStore for CheckpointStore {
    fn handle(&self) -> &str {
        &self.handle
    }

    fn qualification(&self) -> Result<node::GovernanceDagRuntimeProviderQualificationV1, String> {
        Ok(node::GovernanceDagRuntimeProviderQualificationV1::new(
            self.revision.load(Ordering::Acquire),
            self.policy_digest,
        ))
    }

    fn load(
        &self,
        slot: node::GovernanceDagSealedStateSlot,
    ) -> Result<Option<node::GovernanceDagSealedStateRecord>, String> {
        Ok(self
            .records
            .lock()
            .map_err(|_| "lax checkpoint record lock poisoned".to_owned())?
            .iter()
            .find(|(candidate, _)| *candidate == slot)
            .map(|(_, record)| record.clone()))
    }

    fn compare_and_swap(
        &self,
        slot: node::GovernanceDagSealedStateSlot,
        _expected_revision: Option<[u8; 32]>,
        next: node::GovernanceDagSealedStateRecord,
    ) -> Result<(), String> {
        self.compare_and_swap_calls.fetch_add(1, Ordering::AcqRel);
        let mut records = self
            .records
            .lock()
            .map_err(|_| "lax checkpoint record lock poisoned".to_owned())?;
        if let Some((_, current)) = records.iter_mut().find(|(candidate, _)| *candidate == slot) {
            *current = next;
        } else {
            records.push((slot, next));
        }
        drop(records);
        if self.drift_after_compare_and_swap {
            self.revision.store(8, Ordering::Release);
        }
        Ok(())
    }

    fn delete(
        &self,
        slot: node::GovernanceDagSealedStateSlot,
        _expected_revision: [u8; 32],
    ) -> Result<(), String> {
        self.delete_calls.fetch_add(1, Ordering::AcqRel);
        self.records
            .lock()
            .map_err(|_| "lax checkpoint record lock poisoned".to_owned())?
            .retain(|(candidate, _)| *candidate != slot);
        Ok(())
    }
}

struct RevisionReader {
    inner: Cursor<Vec<u8>>,
    revision: Arc<AtomicU64>,
}

impl std::io::Read for RevisionReader {
    fn read(&mut self, output: &mut [u8]) -> std::io::Result<usize> {
        let read = std::io::Read::read(&mut self.inner, output)?;
        if read == 0 {
            self.revision.store(6, Ordering::Release);
        }
        Ok(read)
    }
}

#[derive(Clone)]
struct ProviderSource {
    payload: Vec<u8>,
    manifest: manifest::ManifestV1,
    plan: sorafs_car::CarBuildPlan,
    revision: Arc<AtomicU64>,
    fetch_delay: Duration,
    drift_on_eof: bool,
}

impl fmt::Debug for ProviderSource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProviderSource")
            .field("payload_len", &self.payload.len())
            .finish_non_exhaustive()
    }
}

impl node::ProviderIngestAuthenticatedSourceFetchV1 for ProviderSource {
    type Fetched = crate::sorafs_provider_ingest_runtime::VerifiedProviderIngestPayloadV1;

    fn fetch<'a>(
        &'a self,
        _request: node::ProviderIngestSourceRequestV1,
    ) -> node::ProviderIngestFutureV1<
        'a,
        Result<Self::Fetched, node::ProviderIngestSourceFetchErrorV1>,
    > {
        let payload = self.payload.clone();
        let manifest = self.manifest.clone();
        let plan = self.plan.clone();
        let revision = Arc::clone(&self.revision);
        let fetch_delay = self.fetch_delay;
        let drift_on_eof = self.drift_on_eof;
        Box::pin(async move {
            if !fetch_delay.is_zero() {
                tokio::time::sleep(fetch_delay).await;
            }
            let reader: Box<dyn std::io::Read + Send> = if drift_on_eof {
                Box::new(RevisionReader {
                    inner: Cursor::new(payload),
                    revision,
                })
            } else {
                Box::new(Cursor::new(payload))
            };
            Ok(
                crate::sorafs_provider_ingest_runtime::VerifiedProviderIngestPayloadV1::new(
                    manifest, plan, reader,
                ),
            )
        })
    }
}

impl crate::sorafs_provider_ingest_runtime::ProviderIngestAuthenticatedSourceRuntimeV1
    for ProviderSource
{
    fn runtime_handle(&self) -> &str {
        TEST_SOURCE_HANDLE
    }

    fn qualification(
        &self,
    ) -> Result<
        node::ProviderIngestRuntimeProviderQualificationV1,
        node::ProviderIngestSourceFetchErrorV1,
    > {
        Ok(node::ProviderIngestRuntimeProviderQualificationV1::new(
            self.revision.load(Ordering::Acquire),
            [0xB1; 32],
        ))
    }

    fn source_provider_ids(&self) -> &[[u8; 32]] {
        &TEST_SOURCE_PROVIDER_IDS
    }

    fn check_readiness(&self) -> Result<(), node::ProviderIngestSourceFetchErrorV1> {
        Ok(())
    }
}
