//! App-facing Soracloud control-plane shim.
//!
//! This module provides a deterministic control-plane surface for
//! `deploy`/`upgrade`/`rollback` workflows plus SCR host-admission snapshots.
//! Requests must carry signed payloads so admission can verify manifest
//! provenance before mutating authoritative control-plane state. Every
//! top-level POST request schema is strict and excludes inline account
//! authority/private-key fields; caller identity comes only from the verified
//! HTTP signature or witness headers.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
};

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64_STANDARD};
use iroha_core::soracloud_runtime::{
    HF_GENERATED_AGENT_AUTONOMY_BUDGET_UNITS, HF_GENERATED_AGENT_LEASE_TICKS,
    SoracloudApartmentAutonomyExecutionSummaryV1, SoracloudApartmentExecutionRequest,
    SoracloudLocalReadKind, SoracloudPrivateUploadedModelExecutionRequestV1,
    SoracloudQuantizedCpuModelV1, SoracloudQuantizedRoundingV1, SoracloudRuntimeExecutionErrorKind,
    SoracloudRuntimeHfSourcePlan, SoracloudRuntimeHfSourceStatus,
    SoracloudUploadedModelEncryptionRecipient, build_soracloud_hf_generated_agent_manifest,
    build_soracloud_hf_generated_service_bundle, execute_private_uploaded_model_quantized_cpu_v1,
    soracloud_hf_generated_source_binding,
};
use iroha_core::state::{StateReadOnly, WorldReadOnly};
use iroha_crypto::{
    Algorithm, Hash, PublicKey, Signature,
    fhe_bfv::{
        BfvBootstrapKey, BfvBootstrapKeyMode, BfvEvaluationKeyBundle,
        BfvFullBootstrapCircuitArtifactBundleV1, BfvFullBootstrapCircuitMaterialV1, BfvParameters,
        admit_bfv_full_bootstrap_release_audit_package_v1, ram_lfe_bfv_parameters_v1,
        registered_bfv_key_switch_decomposition_chain_digest, registered_bfv_parameter_digest,
        registered_bfv_rns_modulus_chain_digest,
        validate_bfv_full_bootstrap_circuit_artifact_bundle_v1,
        validate_bfv_full_bootstrap_material_proof_profile_v1, validate_registered_bfv_parameters,
    },
};
use iroha_data_model::{
    Encode,
    account::AccountId,
    asset::AssetDefinitionId,
    isi::{self, InstructionBox},
    name::Name,
    smart_contract::manifest::ManifestProvenance,
    soracloud::{
        AgentApartmentManifestV1, BfvEvaluationKeyRefreshTranscriptV1,
        CIPHERTEXT_QUERY_PROOF_VERSION_V1, CIPHERTEXT_QUERY_RESPONSE_VERSION_V1,
        CiphertextInclusionProofV1, CiphertextQueryMetadataLevelV1, CiphertextQueryResponseV1,
        CiphertextQueryResultItemV1, CiphertextQuerySpecV1, DecryptionAuthorityPolicyV1,
        DecryptionRequestV1, FheExecutionPolicyV1, FheJobOperationV1, FheJobSpecV1, FheParamSetV1,
        FheSchemeV1, SecretEnvelopeEncryptionV1, SecretEnvelopeV1, SoraAgentApartmentActionV1,
        SoraAgentApartmentAuditEventV1, SoraAgentApartmentRecordV1, SoraAgentArtifactAllowRuleV1,
        SoraAgentAutonomyRunRecordV1, SoraAgentMailboxMessageV1, SoraAgentRuntimeStatusV1,
        SoraAppInfraAuditEventV1, SoraAppInfraManifestV1, SoraAppInfraStateV1,
        SoraCertifiedResponsePolicyV1, SoraConfigExportV1, SoraContainerRuntimeV1,
        SoraDeploymentBundleV1, SoraHfBackendFamilyV1, SoraHfModelFormatV1,
        SoraHfPlacementRecordV1, SoraHfResourceProfileV1, SoraHfSharedLeaseActionV1,
        SoraHfSharedLeaseAuditEventV1, SoraHfSharedLeaseMemberV1, SoraHfSharedLeasePoolV1,
        SoraHfSourceRecordV1, SoraHfSourceStatusV1, SoraLeaseVolumeBindingV1,
        SoraModelArtifactRecordV1, SoraModelHostCapabilityRecordV1, SoraModelProvenanceKindV1,
        SoraModelRegistryV1, SoraModelWeightVersionRecordV1, SoraNetworkPolicyV1,
        SoraPrivateModelArtifactRefV1, SoraPrivateUploadedModelExecutionReceiptV1,
        SoraRolloutStageV1, SoraRuntimeReceiptV1, SoraServiceAuditEventV1,
        SoraServiceConfigEntryV1, SoraServiceDeploymentStateV1, SoraServiceExecutionPlaneV1,
        SoraServiceHandlerClassV1, SoraServiceLeaseStatusV1, SoraServiceLifecycleActionV1,
        SoraServiceRolloutStateV1, SoraServiceSecretEntryV1, SoraStateBindingV1,
        SoraStateEncryptionV1, SoraStateMutabilityV1, SoraStateMutationOperationV1, SoraTlsModeV1,
        SoraTrainingJobRecordV1, SoraTrainingJobStatusV1, SoraUploadedModelBundleV1,
        SoraUploadedModelEncryptionRecipientV1, SoraUploadedModelRuntimeFormatV1,
        SoracloudFheBootstrapKeyProofV1, SoracloudFheFullBootstrapExecutionProofV1,
        SoracloudFheFullBootstrapMaterialProofV1, SoracloudFheInputAdmissionProofV1,
        SoracloudFhePublicKeyProofV1, encode_agent_artifact_allow_provenance_payload,
        encode_agent_autonomy_run_provenance_payload, encode_agent_deploy_provenance_payload,
        encode_agent_lease_renew_provenance_payload, encode_agent_message_ack_provenance_payload,
        encode_agent_message_send_provenance_payload,
        encode_agent_policy_revoke_provenance_payload, encode_agent_restart_provenance_payload,
        encode_agent_wallet_approve_provenance_payload,
        encode_agent_wallet_spend_provenance_payload, encode_app_infra_provenance_payload,
        encode_ciphertext_query_provenance_payload, encode_decryption_request_provenance_payload,
        encode_delete_service_config_provenance_payload,
        encode_delete_service_secret_provenance_payload, encode_fhe_job_run_provenance_payload,
        encode_hf_shared_lease_join_provenance_payload,
        encode_hf_shared_lease_leave_provenance_payload,
        encode_hf_shared_lease_renew_provenance_payload,
        encode_model_artifact_register_provenance_payload,
        encode_model_host_advertise_provenance_payload,
        encode_model_host_heartbeat_provenance_payload,
        encode_model_host_withdraw_provenance_payload,
        encode_model_weight_promote_provenance_payload,
        encode_model_weight_register_provenance_payload,
        encode_model_weight_rollback_provenance_payload, encode_rollback_provenance_payload,
        encode_rollout_provenance_payload, encode_set_service_config_provenance_payload,
        encode_set_service_secret_provenance_payload, encode_state_mutation_provenance_payload,
        encode_training_job_checkpoint_provenance_payload,
        encode_training_job_retry_provenance_payload, encode_training_job_start_provenance_payload,
        encode_uploaded_model_bundle_register_provenance_payload,
        encode_uploaded_model_finalize_provenance_payload,
        hf_shared_lease_max_compute_reservation_fee_v1,
    },
    sorafs::pin_registry::{PinManifestRecord, PinStatus, StorageClass},
};
use iroha_primitives::{
    json::Json,
    numeric::{NumericOperationError, Quantity},
};
use mv::storage::StorageReadOnly;
use norito::derive::{JsonDeserialize, JsonSerialize, NoritoDeserialize, NoritoSerialize};
#[cfg(test)]
const _: () = ();

use crate::{JsonBody, NoritoJson, NoritoQuery, SharedAppState};

const CONTROL_PLANE_SCHEMA_VERSION: u16 = 1;
const PUBLIC_SERVICE_DISCOVERY_CONFIG_NAME: &str = "soracloud/public_service_discovery";
const PUBLIC_SERVICE_DISCOVERY_SCHEMA_VERSION_V1: u16 = 1;
const DEFAULT_AUDIT_LIMIT: usize = 20;
const MAX_AUDIT_LIMIT: usize = 500;
const AGENT_AUTONOMY_DEFAULT_BUDGET_UNITS: u64 = 1_000;
const AGENT_AUTONOMY_RECENT_RUN_LIMIT: usize = 20;
const CIPHERTEXT_QUERY_PROOF_SCHEME_V1: &str = "soracloud.audit_anchor.v1";
const HEALTH_COMPLIANCE_REPORT_VERSION_V1: u16 = 1;
const DEFAULT_HEALTH_COMPLIANCE_LIMIT: usize = 50;
const MAX_HEALTH_COMPLIANCE_LIMIT: usize = 500;
const TRAINING_JOB_STATUS_SCHEMA_VERSION_V1: u16 = 1;
pub(crate) const VERIFIED_ACCOUNT_HEADER: &str = "x-iroha-internal-soracloud-account";
pub(crate) const VERIFIED_SIGNER_HEADER: &str = "x-iroha-internal-soracloud-signer";
pub(crate) const VERIFIED_SIGNERS_HEADER: &str = "x-iroha-internal-soracloud-signers";

pub(crate) fn requires_signed_mutation_request(method: &axum::http::Method, path: &str) -> bool {
    method == axum::http::Method::POST && path.starts_with("/v1/soracloud/")
}
const TRAINING_MAX_IDENTIFIER_BYTES: usize = 128;
const MODEL_WEIGHT_STATUS_SCHEMA_VERSION_V1: u16 = 1;
const MODEL_ARTIFACT_STATUS_SCHEMA_VERSION_V1: u16 = 1;
const UPLOADED_MODEL_STATUS_SCHEMA_VERSION_V1: u16 = 1;
const HF_SHARED_LEASE_STATUS_SCHEMA_VERSION_V1: u16 = 1;
const HF_REPO_ID_MAX_BYTES: usize = 256;
const HF_REVISION_MAX_BYTES: usize = 160;
const HF_MODEL_NAME_MAX_BYTES: usize = 128;
const HF_DEFAULT_RESOLVED_REVISION: &str = "main";
const SCR_HOST_MAX_CPU_MILLIS: u32 = 64_000;
const SCR_HOST_MAX_MEMORY_BYTES: u64 = 512 * 1024 * 1024 * 1024;
const SCR_HOST_MAX_EPHEMERAL_STORAGE_BYTES: u64 = 2 * 1024 * 1024 * 1024 * 1024;
const SCR_HOST_MAX_OPEN_FILES: u32 = 131_072;
const SCR_HOST_MAX_TASKS: u16 = 16_384;
const SCR_HOST_MAX_START_GRACE_SECS: u32 = 600;
const SCR_HOST_MAX_STOP_GRACE_SECS: u32 = 600;

#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    JsonSerialize,
    JsonDeserialize,
    NoritoDeserialize,
    NoritoSerialize,
)]
#[norito(tag = "action", content = "value")]
pub(crate) enum SoracloudAction {
    Deploy,
    Upgrade,
    Rollback,
    ConfigMutation,
    SecretMutation,
    StateMutation,
    FheJobRun,
    DecryptionRequest,
    CiphertextQuery,
    Rollout,
}

#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    JsonSerialize,
    JsonDeserialize,
    NoritoDeserialize,
    NoritoSerialize,
)]
#[norito(tag = "action", content = "value")]
pub(crate) enum AgentApartmentAction {
    Deploy,
    LeaseRenew,
    Restart,
    WalletSpendRequested,
    WalletSpendApproved,
    PolicyRevoked,
    MessageEnqueued,
    MessageAcknowledged,
    ArtifactAllowed,
    AutonomyRunApproved,
    AutonomyRunExecuted,
}

#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    JsonSerialize,
    JsonDeserialize,
    NoritoDeserialize,
    NoritoSerialize,
)]
#[norito(tag = "status", content = "value")]
pub(crate) enum AgentRuntimeStatus {
    Running,
    LeaseExpired,
}

#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    JsonSerialize,
    JsonDeserialize,
    NoritoDeserialize,
    NoritoSerialize,
)]
#[norito(tag = "action", content = "value")]
pub(crate) enum TrainingJobAction {
    Start,
    Checkpoint,
    Retry,
}

#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    JsonSerialize,
    JsonDeserialize,
    NoritoDeserialize,
    NoritoSerialize,
)]
#[norito(tag = "status", content = "value")]
pub(crate) enum TrainingJobStatus {
    Running,
    Completed,
    RetryPending,
    Exhausted,
}

#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    JsonSerialize,
    JsonDeserialize,
    NoritoDeserialize,
    NoritoSerialize,
)]
#[norito(tag = "action", content = "value")]
pub(crate) enum ModelWeightAction {
    Register,
    Promote,
    Rollback,
}

#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    JsonSerialize,
    JsonDeserialize,
    NoritoDeserialize,
    NoritoSerialize,
)]
#[norito(tag = "action", content = "value")]
pub(crate) enum ModelArtifactAction {
    Register,
}

#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    JsonSerialize,
    JsonDeserialize,
    NoritoDeserialize,
    NoritoSerialize,
)]
#[norito(tag = "action", content = "value")]
pub(crate) enum UploadedModelAction {
    Register,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MutationMode {
    Deploy,
    Upgrade,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
#[norito(deny_unknown_fields)]
pub(crate) struct SignedBundleRequest {
    pub bundle: SoraDeploymentBundleV1,
    #[norito(default)]
    pub initial_service_configs: BTreeMap<String, Json>,
    #[norito(default)]
    pub initial_service_secrets: BTreeMap<String, SecretEnvelopeV1>,
    pub provenance: ManifestProvenance,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
#[norito(deny_unknown_fields)]
pub(crate) struct SignedAppInfraRequest {
    #[norito(default)]
    pub deploy_services: Vec<SignedBundleRequest>,
    #[norito(default)]
    pub upgrade_services: Vec<SignedBundleRequest>,
    pub manifest: SoraAppInfraManifestV1,
    pub provenance: ManifestProvenance,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize)]
pub(crate) struct AppInfraStatusQuery {
    #[norito(default)]
    pub app_name: Option<String>,
    #[norito(default)]
    pub audit_limit: Option<usize>,
}

#[derive(Clone, Debug, JsonSerialize, NoritoSerialize)]
pub(crate) struct AppInfraStatusResponse {
    pub schema_version: u16,
    pub app_count: u32,
    pub audit_event_count: u32,
    pub apps: Vec<SoraAppInfraStateV1>,
    pub recent_audit_events: Vec<SoraAppInfraAuditEventV1>,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
pub(crate) struct RollbackPayload {
    pub service_name: String,
    #[norito(default)]
    pub target_version: Option<String>,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
#[norito(deny_unknown_fields)]
pub(crate) struct SignedRollbackRequest {
    pub payload: RollbackPayload,
    pub provenance: ManifestProvenance,
}

#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    JsonSerialize,
    JsonDeserialize,
    NoritoDeserialize,
    NoritoSerialize,
)]
#[norito(tag = "operation", content = "value")]
pub(crate) enum StateMutationOperation {
    Upsert,
    Delete,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
pub(crate) struct StateMutationRequest {
    pub service_name: String,
    pub binding_name: String,
    pub key: String,
    pub operation: StateMutationOperation,
    #[norito(default)]
    pub value_size_bytes: Option<u64>,
    #[norito(default)]
    pub value_payload_hex: Option<String>,
    pub encryption: SoraStateEncryptionV1,
    pub governance_tx_hash: Hash,
    #[norito(default)]
    pub fhe_input_admission_proof: Option<SoracloudFheInputAdmissionProofV1>,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
#[norito(deny_unknown_fields)]
pub(crate) struct SignedStateMutationRequest {
    pub payload: StateMutationRequest,
    pub provenance: ManifestProvenance,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
pub(crate) struct ServiceConfigSetRequest {
    pub service_name: String,
    pub config_name: String,
    pub value_json: Json,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
#[norito(deny_unknown_fields)]
pub(crate) struct SignedServiceConfigSetRequest {
    pub payload: ServiceConfigSetRequest,
    pub provenance: ManifestProvenance,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
pub(crate) struct ServiceConfigDeleteRequest {
    pub service_name: String,
    pub config_name: String,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
#[norito(deny_unknown_fields)]
pub(crate) struct SignedServiceConfigDeleteRequest {
    pub payload: ServiceConfigDeleteRequest,
    pub provenance: ManifestProvenance,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
pub(crate) struct ServiceSecretSetRequest {
    pub service_name: String,
    pub secret_name: String,
    pub secret: SecretEnvelopeV1,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
#[norito(deny_unknown_fields)]
pub(crate) struct SignedServiceSecretSetRequest {
    pub payload: ServiceSecretSetRequest,
    pub provenance: ManifestProvenance,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
pub(crate) struct ServiceSecretDeleteRequest {
    pub service_name: String,
    pub secret_name: String,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
#[norito(deny_unknown_fields)]
pub(crate) struct SignedServiceSecretDeleteRequest {
    pub payload: ServiceSecretDeleteRequest,
    pub provenance: ManifestProvenance,
}

#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    JsonSerialize,
    JsonDeserialize,
    NoritoDeserialize,
    NoritoSerialize,
)]
#[norito(tag = "stage", content = "value")]
pub(crate) enum RolloutStage {
    Canary,
    Promoted,
    RolledBack,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
pub(crate) struct RolloutAdvancePayload {
    pub service_name: String,
    pub rollout_handle: String,
    pub healthy: bool,
    #[norito(default)]
    pub promote_to_percent: Option<u8>,
    pub governance_tx_hash: Hash,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
#[norito(deny_unknown_fields)]
pub(crate) struct SignedRolloutAdvanceRequest {
    pub payload: RolloutAdvancePayload,
    pub provenance: ManifestProvenance,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
pub(crate) struct AgentDeployPayload {
    pub manifest: AgentApartmentManifestV1,
    pub lease_ticks: u64,
    #[norito(default)]
    pub autonomy_budget_units: Option<u64>,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
#[norito(deny_unknown_fields)]
pub(crate) struct SignedAgentDeployRequest {
    pub payload: AgentDeployPayload,
    pub provenance: ManifestProvenance,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
pub(crate) struct AgentLeaseRenewPayload {
    pub apartment_name: String,
    pub lease_ticks: u64,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
#[norito(deny_unknown_fields)]
pub(crate) struct SignedAgentLeaseRenewRequest {
    pub payload: AgentLeaseRenewPayload,
    pub provenance: ManifestProvenance,
}

#[derive(Clone, Debug, JsonDeserialize, JsonSerialize, NoritoDeserialize, NoritoSerialize)]
pub(crate) struct HfDeployPayload {
    pub repo_id: String,
    #[norito(default)]
    pub revision: Option<String>,
    pub model_name: String,
    pub service_name: String,
    #[norito(default)]
    pub apartment_name: Option<String>,
    pub storage_class: StorageClass,
    pub lease_term_ms: u64,
    pub lease_asset_definition_id: AssetDefinitionId,
    pub base_fee: Quantity,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
#[norito(deny_unknown_fields)]
pub(crate) struct SignedHfDeployRequest {
    pub payload: HfDeployPayload,
    pub provenance: ManifestProvenance,
    #[norito(default)]
    pub generated_service_provenance: Option<ManifestProvenance>,
    #[norito(default)]
    pub generated_apartment_provenance: Option<ManifestProvenance>,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
pub(crate) struct HfLeaseLeavePayload {
    pub repo_id: String,
    #[norito(default)]
    pub revision: Option<String>,
    pub storage_class: StorageClass,
    pub lease_term_ms: u64,
    #[norito(default)]
    pub service_name: Option<String>,
    #[norito(default)]
    pub apartment_name: Option<String>,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
#[norito(deny_unknown_fields)]
pub(crate) struct SignedHfLeaseLeaveRequest {
    pub payload: HfLeaseLeavePayload,
    pub provenance: ManifestProvenance,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
pub(crate) struct HfLeaseRenewPayload {
    pub repo_id: String,
    #[norito(default)]
    pub revision: Option<String>,
    pub model_name: String,
    pub service_name: String,
    #[norito(default)]
    pub apartment_name: Option<String>,
    pub storage_class: StorageClass,
    pub lease_term_ms: u64,
    pub lease_asset_definition_id: AssetDefinitionId,
    pub base_fee: Quantity,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
#[norito(deny_unknown_fields)]
pub(crate) struct SignedHfLeaseRenewRequest {
    pub payload: HfLeaseRenewPayload,
    pub provenance: ManifestProvenance,
    #[norito(default)]
    pub generated_service_provenance: Option<ManifestProvenance>,
    #[norito(default)]
    pub generated_apartment_provenance: Option<ManifestProvenance>,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
pub(crate) struct ModelHostAdvertisePayload {
    pub capability: SoraModelHostCapabilityRecordV1,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
#[norito(deny_unknown_fields)]
pub(crate) struct SignedModelHostAdvertiseRequest {
    pub payload: ModelHostAdvertisePayload,
    pub provenance: ManifestProvenance,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
pub(crate) struct ModelHostHeartbeatPayload {
    pub validator_account_id: AccountId,
    pub heartbeat_expires_at_ms: u64,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
#[norito(deny_unknown_fields)]
pub(crate) struct SignedModelHostHeartbeatRequest {
    pub payload: ModelHostHeartbeatPayload,
    pub provenance: ManifestProvenance,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
pub(crate) struct ModelHostWithdrawPayload {
    pub validator_account_id: AccountId,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
#[norito(deny_unknown_fields)]
pub(crate) struct SignedModelHostWithdrawRequest {
    pub payload: ModelHostWithdrawPayload,
    pub provenance: ManifestProvenance,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
pub(crate) struct AgentRestartPayload {
    pub apartment_name: String,
    pub reason: String,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
#[norito(deny_unknown_fields)]
pub(crate) struct SignedAgentRestartRequest {
    pub payload: AgentRestartPayload,
    pub provenance: ManifestProvenance,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
pub(crate) struct AgentPolicyRevokePayload {
    pub apartment_name: String,
    pub capability: String,
    #[norito(default)]
    pub reason: Option<String>,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
#[norito(deny_unknown_fields)]
pub(crate) struct SignedAgentPolicyRevokeRequest {
    pub payload: AgentPolicyRevokePayload,
    pub provenance: ManifestProvenance,
}

#[derive(Clone, Debug, JsonDeserialize, JsonSerialize, NoritoDeserialize, NoritoSerialize)]
pub(crate) struct AgentWalletSpendPayload {
    pub apartment_name: String,
    pub asset_definition: String,
    pub amount: Quantity,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
#[norito(deny_unknown_fields)]
pub(crate) struct SignedAgentWalletSpendRequest {
    pub payload: AgentWalletSpendPayload,
    pub provenance: ManifestProvenance,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
pub(crate) struct AgentWalletApprovePayload {
    pub apartment_name: String,
    pub request_id: String,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
#[norito(deny_unknown_fields)]
pub(crate) struct SignedAgentWalletApproveRequest {
    pub payload: AgentWalletApprovePayload,
    pub provenance: ManifestProvenance,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
pub(crate) struct AgentMessageSendPayload {
    pub from_apartment: String,
    pub to_apartment: String,
    pub channel: String,
    pub payload: String,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
#[norito(deny_unknown_fields)]
pub(crate) struct SignedAgentMessageSendRequest {
    pub payload: AgentMessageSendPayload,
    pub provenance: ManifestProvenance,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
pub(crate) struct AgentMessageAckPayload {
    pub apartment_name: String,
    pub message_id: String,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
#[norito(deny_unknown_fields)]
pub(crate) struct SignedAgentMessageAckRequest {
    pub payload: AgentMessageAckPayload,
    pub provenance: ManifestProvenance,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
pub(crate) struct AgentArtifactAllowPayload {
    pub apartment_name: String,
    pub artifact_hash: String,
    #[norito(default)]
    pub provenance_hash: Option<String>,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
#[norito(deny_unknown_fields)]
pub(crate) struct SignedAgentArtifactAllowRequest {
    pub payload: AgentArtifactAllowPayload,
    pub provenance: ManifestProvenance,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
pub(crate) struct AgentAutonomyRunPayload {
    pub apartment_name: String,
    pub artifact_hash: String,
    #[norito(default)]
    pub provenance_hash: Option<String>,
    pub budget_units: u64,
    pub run_label: String,
    #[norito(default)]
    pub workflow_input_json: Option<String>,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
#[norito(deny_unknown_fields)]
pub(crate) struct SignedAgentAutonomyRunRequest {
    pub payload: AgentAutonomyRunPayload,
    pub provenance: ManifestProvenance,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
#[norito(deny_unknown_fields)]
pub(crate) struct AgentAutonomyFinalizeRequest {
    pub apartment_name: String,
    pub run_id: String,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
pub(crate) struct FheJobRunPayload {
    pub service_name: String,
    pub binding_name: String,
    pub job: FheJobSpecV1,
    pub policy: FheExecutionPolicyV1,
    pub param_set: FheParamSetV1,
    pub evaluation_keys: BfvEvaluationKeyBundle,
    pub evaluation_key_refresh_transcript: BfvEvaluationKeyRefreshTranscriptV1,
    #[norito(default)]
    pub public_key_proof: Option<SoracloudFhePublicKeyProofV1>,
    #[norito(default)]
    pub bootstrap_key_zero_refresh_proof: Option<SoracloudFheBootstrapKeyProofV1>,
    #[norito(default)]
    pub full_bootstrap_material_proof: Option<SoracloudFheFullBootstrapMaterialProofV1>,
    #[norito(default)]
    pub full_bootstrap_circuit_artifacts: Option<BfvFullBootstrapCircuitArtifactBundleV1>,
    #[norito(default)]
    pub full_bootstrap_execution_proofs: Vec<SoracloudFheFullBootstrapExecutionProofV1>,
    pub governance_tx_hash: Hash,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
#[norito(deny_unknown_fields)]
pub(crate) struct SignedFheJobRunRequest {
    pub payload: FheJobRunPayload,
    pub provenance: ManifestProvenance,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
pub(crate) struct TrainingJobStartPayload {
    pub service_name: String,
    pub model_name: String,
    pub job_id: String,
    pub worker_group_size: u16,
    pub target_steps: u32,
    pub checkpoint_interval_steps: u32,
    pub max_retries: u8,
    pub step_compute_units: u64,
    pub compute_budget_units: u64,
    pub storage_budget_bytes: u64,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
#[norito(deny_unknown_fields)]
pub(crate) struct SignedTrainingJobStartRequest {
    pub payload: TrainingJobStartPayload,
    pub provenance: ManifestProvenance,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
pub(crate) struct TrainingJobCheckpointPayload {
    pub service_name: String,
    pub job_id: String,
    pub completed_step: u32,
    pub checkpoint_size_bytes: u64,
    pub metrics_hash: Hash,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
#[norito(deny_unknown_fields)]
pub(crate) struct SignedTrainingJobCheckpointRequest {
    pub payload: TrainingJobCheckpointPayload,
    pub provenance: ManifestProvenance,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
pub(crate) struct TrainingJobRetryPayload {
    pub service_name: String,
    pub job_id: String,
    pub reason: String,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
#[norito(deny_unknown_fields)]
pub(crate) struct SignedTrainingJobRetryRequest {
    pub payload: TrainingJobRetryPayload,
    pub provenance: ManifestProvenance,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
pub(crate) struct ModelWeightRegisterPayload {
    pub service_name: String,
    pub model_name: String,
    pub weight_version: String,
    pub training_job_id: String,
    #[norito(default)]
    pub parent_version: Option<String>,
    pub weight_artifact_hash: Hash,
    pub dataset_ref: String,
    pub training_config_hash: Hash,
    pub reproducibility_hash: Hash,
    pub provenance_attestation_hash: Hash,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
#[norito(deny_unknown_fields)]
pub(crate) struct SignedModelWeightRegisterRequest {
    pub payload: ModelWeightRegisterPayload,
    pub provenance: ManifestProvenance,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
pub(crate) struct ModelWeightPromotePayload {
    pub service_name: String,
    pub model_name: String,
    pub weight_version: String,
    pub gate_approved: bool,
    pub gate_report_hash: Hash,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
#[norito(deny_unknown_fields)]
pub(crate) struct SignedModelWeightPromoteRequest {
    pub payload: ModelWeightPromotePayload,
    pub provenance: ManifestProvenance,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
pub(crate) struct ModelWeightRollbackPayload {
    pub service_name: String,
    pub model_name: String,
    pub target_version: String,
    pub reason: String,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
#[norito(deny_unknown_fields)]
pub(crate) struct SignedModelWeightRollbackRequest {
    pub payload: ModelWeightRollbackPayload,
    pub provenance: ManifestProvenance,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
pub(crate) struct ModelArtifactRegisterPayload {
    pub service_name: String,
    pub model_name: String,
    pub training_job_id: String,
    pub weight_artifact_hash: Hash,
    pub dataset_ref: String,
    pub training_config_hash: Hash,
    pub reproducibility_hash: Hash,
    pub provenance_attestation_hash: Hash,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
#[norito(deny_unknown_fields)]
pub(crate) struct SignedModelArtifactRegisterRequest {
    pub payload: ModelArtifactRegisterPayload,
    pub provenance: ManifestProvenance,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
pub(crate) struct UploadedModelFinalizePayload {
    pub service_name: String,
    pub model_name: String,
    pub model_id: String,
    pub artifact_id: String,
    pub weight_version: String,
    pub bundle_root: Hash,
    pub weight_artifact_hash: Hash,
    pub dataset_ref: String,
    pub training_config_hash: Hash,
    pub reproducibility_hash: Hash,
    pub provenance_attestation_hash: Hash,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
pub(crate) struct UploadedModelRegisterPayload {
    pub bundle: SoraUploadedModelBundleV1,
    pub model_name: String,
    pub artifact_id: String,
    pub weight_artifact_hash: Hash,
    pub dataset_ref: String,
    pub training_config_hash: Hash,
    pub reproducibility_hash: Hash,
    pub provenance_attestation_hash: Hash,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
#[norito(deny_unknown_fields)]
pub(crate) struct SignedUploadedModelRegisterRequest {
    pub payload: UploadedModelRegisterPayload,
    pub bundle_provenance: ManifestProvenance,
    pub finalize_provenance: ManifestProvenance,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
pub(crate) struct DecryptionRequestPayload {
    pub service_name: String,
    pub policy: DecryptionAuthorityPolicyV1,
    pub request: DecryptionRequestV1,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
#[norito(deny_unknown_fields)]
pub(crate) struct SignedDecryptionRequest {
    pub payload: DecryptionRequestPayload,
    pub provenance: ManifestProvenance,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
#[norito(deny_unknown_fields)]
pub(crate) struct SignedCiphertextQueryRequest {
    pub query: CiphertextQuerySpecV1,
    pub provenance: ManifestProvenance,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct RolloutResponse {
    pub action: SoracloudAction,
    pub service_name: String,
    pub rollout_handle: String,
    pub stage: RolloutStage,
    pub current_version: String,
    pub traffic_percent: u8,
    pub health_failures: u32,
    pub max_health_failures: u32,
    pub sequence: u64,
    pub governance_tx_hash: Hash,
    pub audit_event_count: u32,
    pub signed_by: String,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct StateMutationResponse {
    pub action: SoracloudAction,
    pub service_name: String,
    pub binding_name: String,
    pub key: String,
    pub operation: StateMutationOperation,
    pub sequence: u64,
    pub governance_tx_hash: Hash,
    pub current_version: String,
    pub binding_total_bytes: u64,
    pub binding_key_count: u32,
    pub audit_event_count: u32,
    pub signed_by: String,
}

#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    JsonSerialize,
    JsonDeserialize,
    NoritoDeserialize,
    NoritoSerialize,
)]
#[norito(tag = "operation", content = "value")]
pub(crate) enum ServiceMaterialMutationOperation {
    Upsert,
    Delete,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct ServiceConfigMutationResponse {
    pub action: SoracloudAction,
    pub service_name: String,
    pub config_name: String,
    pub operation: ServiceMaterialMutationOperation,
    pub sequence: u64,
    pub current_version: String,
    pub config_generation: u64,
    pub config_entry_count: u32,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub value_hash: Option<Hash>,
    pub audit_event_count: u32,
    pub signed_by: String,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct ServiceSecretMutationResponse {
    pub action: SoracloudAction,
    pub service_name: String,
    pub secret_name: String,
    pub operation: ServiceMaterialMutationOperation,
    pub sequence: u64,
    pub current_version: String,
    pub secret_generation: u64,
    pub secret_entry_count: u32,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub encryption: Option<SecretEnvelopeEncryptionV1>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub key_id: Option<String>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub key_version: Option<u32>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub commitment: Option<Hash>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub ciphertext_bytes: Option<u64>,
    pub audit_event_count: u32,
    pub signed_by: String,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
pub(crate) struct ServiceConfigStatusQuery {
    pub service_name: String,
    #[norito(default)]
    pub config_name: Option<String>,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct ServiceConfigStatusEntry {
    pub config_name: String,
    pub value_hash: Hash,
    pub value_json: norito::json::Value,
    pub last_update_sequence: u64,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct ServiceConfigStatusResponse {
    pub schema_version: u16,
    pub service_name: String,
    pub current_version: String,
    pub config_generation: u64,
    pub config_entry_count: u32,
    pub configs: Vec<ServiceConfigStatusEntry>,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
pub(crate) struct ServiceSecretStatusQuery {
    pub service_name: String,
    #[norito(default)]
    pub secret_name: Option<String>,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct ServiceSecretStatusEntry {
    pub secret_name: String,
    pub encryption: SecretEnvelopeEncryptionV1,
    pub key_id: String,
    pub key_version: u32,
    pub commitment: Hash,
    pub ciphertext_bytes: u64,
    pub last_update_sequence: u64,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct ServiceSecretStatusResponse {
    pub schema_version: u16,
    pub service_name: String,
    pub current_version: String,
    pub secret_generation: u64,
    pub secret_entry_count: u32,
    pub secrets: Vec<ServiceSecretStatusEntry>,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct FheJobRunResponse {
    pub action: SoracloudAction,
    pub service_name: String,
    pub binding_name: String,
    pub job_id: String,
    pub operation: iroha_data_model::soracloud::FheJobOperationV1,
    pub sequence: u64,
    pub governance_tx_hash: Hash,
    pub output_state_key: String,
    pub output_payload_bytes: u64,
    pub output_commitment: Hash,
    pub current_version: String,
    pub binding_total_bytes: u64,
    pub binding_key_count: u32,
    pub audit_event_count: u32,
    pub signed_by: String,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct DecryptionRequestResponse {
    pub action: SoracloudAction,
    pub service_name: String,
    pub policy_name: Name,
    pub request_id: String,
    pub binding_name: Name,
    pub state_key: String,
    pub jurisdiction_tag: String,
    pub policy_snapshot_hash: Hash,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub consent_evidence_hash: Option<Hash>,
    pub break_glass: bool,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub break_glass_reason: Option<String>,
    pub sequence: u64,
    pub governance_tx_hash: Hash,
    pub current_version: String,
    pub audit_event_count: u32,
    pub signed_by: String,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct CiphertextQueryResponse {
    pub action: SoracloudAction,
    pub response: CiphertextQueryResponseV1,
    pub signed_by: String,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct TrainingJobMutationResponse {
    pub action: TrainingJobAction,
    pub service_name: String,
    pub model_name: String,
    pub job_id: String,
    pub sequence: u64,
    pub status: TrainingJobStatus,
    pub worker_group_size: u16,
    pub target_steps: u32,
    pub completed_steps: u32,
    pub checkpoint_interval_steps: u32,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub last_checkpoint_step: Option<u32>,
    pub checkpoint_count: u32,
    pub retry_count: u8,
    pub max_retries: u8,
    pub step_compute_units: u64,
    pub compute_budget_units: u64,
    pub compute_consumed_units: u64,
    pub compute_remaining_units: u64,
    pub storage_budget_bytes: u64,
    pub storage_consumed_bytes: u64,
    pub storage_remaining_bytes: u64,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub latest_metrics_hash: Option<Hash>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub last_failure_reason: Option<String>,
    pub training_event_count: u32,
    pub signed_by: String,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct TrainingJobStatusResponse {
    pub schema_version: u16,
    pub job: TrainingJobStatusEntry,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct TrainingJobStatusEntry {
    pub service_name: String,
    pub model_name: String,
    pub job_id: String,
    pub status: TrainingJobStatus,
    pub worker_group_size: u16,
    pub target_steps: u32,
    pub completed_steps: u32,
    pub checkpoint_interval_steps: u32,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub last_checkpoint_step: Option<u32>,
    pub checkpoint_count: u32,
    pub retry_count: u8,
    pub max_retries: u8,
    pub step_compute_units: u64,
    pub compute_budget_units: u64,
    pub compute_consumed_units: u64,
    pub compute_remaining_units: u64,
    pub storage_budget_bytes: u64,
    pub storage_consumed_bytes: u64,
    pub storage_remaining_bytes: u64,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub latest_metrics_hash: Option<Hash>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub last_failure_reason: Option<String>,
    pub created_sequence: u64,
    pub updated_sequence: u64,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct ModelWeightMutationResponse {
    pub action: ModelWeightAction,
    pub service_name: String,
    pub model_name: String,
    pub target_version: String,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub current_version: Option<String>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub parent_version: Option<String>,
    pub sequence: u64,
    pub version_count: u32,
    pub model_event_count: u32,
    pub signed_by: String,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct ModelWeightStatusResponse {
    pub schema_version: u16,
    pub model: ModelWeightStatusEntry,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct ModelWeightStatusEntry {
    pub service_name: String,
    pub model_name: String,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub current_version: Option<String>,
    pub version_count: u32,
    #[norito(default)]
    pub versions: Vec<ModelWeightVersionEntry>,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct ModelWeightVersionEntry {
    pub weight_version: String,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub parent_version: Option<String>,
    pub training_job_id: String,
    pub weight_artifact_hash: Hash,
    pub dataset_ref: String,
    pub training_config_hash: Hash,
    pub reproducibility_hash: Hash,
    pub provenance_attestation_hash: Hash,
    pub registered_sequence: u64,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub promoted_sequence: Option<u64>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub gate_report_hash: Option<Hash>,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct ModelArtifactMutationResponse {
    pub action: ModelArtifactAction,
    pub service_name: String,
    pub model_name: String,
    pub training_job_id: String,
    #[norito(default)]
    #[norito(skip_serializing_if = "String::is_empty")]
    pub artifact_id: String,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub weight_version: Option<String>,
    pub sequence: u64,
    pub model_artifact_count: u32,
    pub signed_by: String,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct ModelArtifactStatusResponse {
    pub schema_version: u16,
    pub service_name: String,
    pub model_name: String,
    pub artifact_count: u32,
    pub artifact: ModelArtifactStatusEntry,
    #[norito(default)]
    pub artifacts: Vec<ModelArtifactStatusEntry>,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct ModelArtifactStatusEntry {
    pub service_name: String,
    pub model_name: String,
    pub artifact_id: String,
    pub training_job_id: String,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub weight_version: Option<String>,
    pub weight_artifact_hash: Hash,
    pub dataset_ref: String,
    pub training_config_hash: Hash,
    pub reproducibility_hash: Hash,
    pub provenance_attestation_hash: Hash,
    pub registered_sequence: u64,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub consumed_by_version: Option<String>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub chunk_manifest_root: Option<Hash>,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct UploadedModelStatusResponse {
    pub schema_version: u16,
    pub bundle: SoraUploadedModelBundleV1,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub artifact: Option<ModelArtifactStatusEntry>,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct UploadedModelEncryptionRecipientResponse {
    pub recipient: SoraUploadedModelEncryptionRecipientV1,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
pub(crate) struct PrivateUploadedModelQuantizedCpuModelDto {
    pub input_len: u64,
    pub output_len: u64,
    pub weights_i8: Vec<i8>,
    pub bias_i32: Vec<i32>,
    pub output_shift: u8,
    pub output_min: i32,
    pub output_max: i32,
}

#[derive(Clone, Debug, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
#[norito(deny_unknown_fields)]
pub(crate) struct PrivateUploadedModelExecuteRequest {
    pub service_name: String,
    pub weight_version: String,
    #[norito(default)]
    pub model_id: Option<String>,
    #[norito(default)]
    pub model_name: Option<String>,
    #[norito(default)]
    pub bundle_root: Option<Hash>,
    pub policy_id: String,
    #[norito(default)]
    pub decryption_request_id: Option<String>,
    pub model: PrivateUploadedModelQuantizedCpuModelDto,
    pub plaintext_input_i32: Vec<i32>,
    pub input_artifact: SoraPrivateModelArtifactRefV1,
    pub output_artifact: SoraPrivateModelArtifactRefV1,
    pub emitted_sequence: u64,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct PrivateUploadedModelExecuteResponse {
    pub schema_version: u16,
    pub status: UploadedModelStatusResponse,
    pub receipt: SoraPrivateUploadedModelExecutionReceiptV1,
    pub tx_instructions: Vec<SoracloudTxInstr>,
}

#[derive(Clone, Debug, Default, JsonDeserialize)]
pub(crate) struct PrivateUploadedModelReceiptQuery {
    #[norito(default)]
    pub receipt_id: Option<Hash>,
    #[norito(default)]
    pub service_name: Option<String>,
    #[norito(default)]
    pub model_id: Option<String>,
    #[norito(default)]
    pub weight_version: Option<String>,
    #[norito(default)]
    pub limit: Option<u32>,
    #[norito(default)]
    pub count_mode: Option<String>,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct PrivateUploadedModelReceiptListResponse {
    pub schema_version: u16,
    pub receipts: Vec<SoraPrivateUploadedModelExecutionReceiptV1>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub total: Option<u32>,
    pub returned_items: u32,
    pub remaining_items: u32,
    pub has_more: bool,
    pub count_mode: String,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub continue_cursor: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PrivateUploadedModelReceiptCountMode {
    Bounded,
    Exact,
}

impl PrivateUploadedModelReceiptCountMode {
    const fn label(self) -> &'static str {
        match self {
            Self::Bounded => "bounded",
            Self::Exact => "exact",
        }
    }
}

fn private_uploaded_model_receipt_count_mode(
    raw: Option<&str>,
) -> PrivateUploadedModelReceiptCountMode {
    match raw {
        Some("exact") => PrivateUploadedModelReceiptCountMode::Exact,
        Some("bounded") | None => PrivateUploadedModelReceiptCountMode::Bounded,
        Some(other) => {
            iroha_logger::warn!(
                endpoint = "/v1/soracloud/model/upload/private/receipts",
                count_mode = other,
                "unknown app query count_mode; using bounded"
            );
            PrivateUploadedModelReceiptCountMode::Bounded
        }
    }
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct UploadedModelMutationResponse {
    pub action: UploadedModelAction,
    pub status: UploadedModelStatusResponse,
    pub signed_by: String,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct HfSharedLeaseStatusResponse {
    pub schema_version: u16,
    pub source: SoraHfSourceRecordV1,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub runtime_projection: Option<SoracloudRuntimeHfSourcePlan>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub pool: Option<SoraHfSharedLeasePoolV1>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub member: Option<SoraHfSharedLeaseMemberV1>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub placement: Option<SoraHfPlacementRecordV1>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub latest_audit_event: Option<SoraHfSharedLeaseAuditEventV1>,
    pub audit_event_count: u32,
    pub storage_base_fee: Quantity,
    pub compute_reservation_fee: Quantity,
    pub eligible_host_count: u32,
    pub warm_host_count: u32,
    pub importer_pending: bool,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct HfSharedLeaseMutationResponse {
    pub schema_version: u16,
    pub action: SoraHfSharedLeaseActionV1,
    pub source: SoraHfSourceRecordV1,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub runtime_projection: Option<SoracloudRuntimeHfSourcePlan>,
    pub pool: SoraHfSharedLeasePoolV1,
    pub member: SoraHfSharedLeaseMemberV1,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub placement: Option<SoraHfPlacementRecordV1>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub latest_audit_event: Option<SoraHfSharedLeaseAuditEventV1>,
    pub storage_base_fee: Quantity,
    pub compute_reservation_fee: Quantity,
    pub eligible_host_count: u32,
    pub warm_host_count: u32,
    pub importer_pending: bool,
}

#[derive(Clone, Copy, Debug, JsonSerialize, JsonDeserialize)]
#[norito(tag = "action", content = "value")]
pub(crate) enum ModelHostMutationAction {
    Advertise,
    Heartbeat,
    Withdraw,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct ModelHostStatusResponse {
    pub schema_version: u16,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub validator_account_id: Option<AccountId>,
    pub active_host_count: u32,
    #[norito(default)]
    pub hosts: Vec<SoraModelHostCapabilityRecordV1>,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct ModelHostMutationResponse {
    pub action: ModelHostMutationAction,
    pub status: ModelHostStatusResponse,
    pub signed_by: String,
}

#[derive(Clone, Debug, Default, JsonDeserialize)]
pub(crate) struct HealthComplianceReportQuery {
    #[norito(default)]
    pub service_name: Option<String>,
    #[norito(default)]
    pub jurisdiction_tag: Option<String>,
    #[norito(default)]
    pub limit: Option<u32>,
}

#[derive(Clone, Debug, JsonDeserialize)]
pub(crate) struct TrainingJobStatusQuery {
    pub service_name: String,
    pub job_id: String,
}

#[derive(Clone, Debug, JsonDeserialize)]
pub(crate) struct ModelWeightStatusQuery {
    pub service_name: String,
    pub model_name: String,
}

#[derive(Clone, Debug, Default, JsonDeserialize)]
pub(crate) struct ModelArtifactStatusQuery {
    pub service_name: String,
    #[norito(default)]
    pub model_name: Option<String>,
    #[norito(default)]
    pub artifact_id: Option<String>,
    #[norito(default)]
    pub training_job_id: Option<String>,
    #[norito(default)]
    pub weight_version: Option<String>,
}

#[derive(Clone, Debug, Default, JsonDeserialize)]
pub(crate) struct UploadedModelStatusQuery {
    pub service_name: String,
    pub weight_version: String,
    #[norito(default)]
    pub model_id: Option<String>,
    #[norito(default)]
    pub model_name: Option<String>,
    #[norito(default)]
    pub bundle_root: Option<Hash>,
}

#[derive(Clone, Debug, JsonDeserialize)]
pub(crate) struct HfSharedLeaseStatusQuery {
    pub repo_id: String,
    #[norito(default)]
    pub revision: Option<String>,
    pub storage_class: String,
    pub lease_term_ms: u64,
    #[norito(default)]
    /// Optional account filter as canonical I105 or on-chain account alias.
    pub account_id: Option<String>,
}

#[derive(Clone, Debug, Default, JsonDeserialize)]
pub(crate) struct ModelHostStatusQuery {
    #[norito(default)]
    /// Optional validator filter as canonical I105 or on-chain account alias.
    pub account_id: Option<String>,
}

#[derive(Clone, Debug, JsonDeserialize)]
pub(crate) struct AgentAutonomyStatusQuery {
    pub apartment_name: String,
}

#[derive(Clone, Debug, Default, JsonDeserialize)]
pub(crate) struct AgentStatusQuery {
    #[norito(default)]
    pub apartment_name: Option<String>,
}

#[derive(Clone, Debug, JsonDeserialize)]
pub(crate) struct AgentMailboxStatusQuery {
    pub apartment_name: String,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct MutationResponse {
    pub action: SoracloudAction,
    pub service_name: String,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub previous_version: Option<String>,
    pub current_version: String,
    pub sequence: u64,
    pub service_manifest_hash: Hash,
    pub container_manifest_hash: Hash,
    pub revision_count: u32,
    pub audit_event_count: u32,
    pub signed_by: String,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub rollout_handle: Option<String>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub rollout_stage: Option<RolloutStage>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub rollout_percent: Option<u8>,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct ControlPlaneSnapshot {
    pub schema_version: u16,
    pub service_count: u32,
    pub audit_event_count: u32,
    #[norito(default)]
    pub services: Vec<ControlPlaneServiceSnapshot>,
    #[norito(default)]
    pub recent_audit_events: Vec<ControlPlaneAuditEvent>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LocalReadRouteMatch {
    pub service_name: String,
    pub service_version: String,
    pub handler_name: String,
    pub handler_class: SoracloudLocalReadKind,
    pub handler_path: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HostedHttpRouteMatch {
    pub service_name: String,
    pub service_version: String,
    pub request_path: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OrderedMailboxRouteMatch {
    pub service_name: String,
    pub service_version: String,
    pub handler_name: String,
    pub handler_class: SoraServiceHandlerClassV1,
    pub handler_path: String,
    pub deployment: SoraServiceDeploymentStateV1,
    pub bundle: SoraDeploymentBundleV1,
    pub handler: iroha_data_model::soracloud::SoraServiceHandlerV1,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PublicRouteMatch {
    LocalRead(LocalReadRouteMatch),
    HostedHttp(HostedHttpRouteMatch),
    OrderedMailbox(OrderedMailboxRouteMatch),
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct HealthComplianceReportResponse {
    pub schema_version: u16,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub service_name: Option<String>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub jurisdiction_tag: Option<String>,
    pub generated_at_sequence: u64,
    pub total_access_events: u32,
    pub break_glass_events: u32,
    pub non_break_glass_events: u32,
    pub consent_evidence_present_events: u32,
    pub consent_evidence_coverage_bps: u16,
    #[norito(default)]
    pub recent_access_events: Vec<HealthAccessAuditEntry>,
    #[norito(default)]
    pub jurisdiction_stats: Vec<HealthJurisdictionStat>,
    #[norito(default)]
    pub data_flow_attestations: Vec<HealthDataFlowAttestation>,
    #[norito(default)]
    pub policy_diff_history: Vec<HealthPolicyDiffEntry>,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct HealthAccessAuditEntry {
    pub sequence: u64,
    pub service_name: String,
    pub binding_name: String,
    pub state_key: String,
    pub policy_name: String,
    pub jurisdiction_tag: String,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub consent_evidence_hash: Option<Hash>,
    pub break_glass: bool,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub break_glass_reason: Option<String>,
    pub governance_tx_hash: Hash,
    pub signed_by: String,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct HealthJurisdictionStat {
    pub jurisdiction_tag: String,
    pub access_event_count: u32,
    pub break_glass_event_count: u32,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct HealthDataFlowAttestation {
    pub service_name: String,
    pub current_version: String,
    pub binding_name: String,
    pub key_prefix: String,
    pub encryption: SoraStateEncryptionV1,
    pub mutability: SoraStateMutabilityV1,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct HealthPolicyDiffEntry {
    pub policy_name: String,
    pub jurisdiction_tag: String,
    pub policy_snapshot_hash: Hash,
    pub first_seen_sequence: u64,
    pub last_seen_sequence: u64,
    pub event_count: u32,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct SoracloudPublicServiceDiscoveryV1 {
    pub schema_version: u16,
    pub service_name: String,
    pub service_version: String,
    pub execution_plane: String,
    pub runtime: String,
    pub route_host: String,
    pub path_prefix: String,
    pub base_url: String,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub healthcheck_path: Option<String>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub healthcheck_url: Option<String>,
    pub service_manifest_hash: Hash,
    pub container_manifest_hash: Hash,
    pub deployment_bundle_hash: Hash,
    pub content_cid: String,
    pub public_discovery_url: String,
    pub public_discovery_cid_host_url: String,
    pub manifest_digest_hex: String,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub manifest_id_hex: Option<String>,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct SoracloudPublicServiceDiscoveryRegistryV1 {
    pub schema_version: u16,
    pub service_name: String,
    pub current_version: String,
    pub revisions: BTreeMap<String, SoracloudPublicServiceDiscoveryV1>,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct ServicePublicDiscoveryResponse {
    pub schema_version: u16,
    pub service_name: String,
    pub current_version: String,
    pub requested_version: String,
    pub discovery: SoracloudPublicServiceDiscoveryV1,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct ControlPlaneServiceSnapshot {
    pub service_name: String,
    pub current_version: String,
    pub revision_count: u32,
    #[norito(default)]
    pub config_generation: u64,
    #[norito(default)]
    pub secret_generation: u64,
    #[norito(default)]
    pub config_entry_count: u32,
    #[norito(default)]
    pub secret_entry_count: u32,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub quota_class: Option<String>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub service_lease_status: Option<SoraServiceLeaseStatusV1>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub lease_expires_sequence: Option<u64>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub prepaid_runtime_balance: Option<Quantity>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub remaining_runtime_balance: Option<Quantity>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub public_discovery_content_cid: Option<String>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub public_discovery_url: Option<String>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub public_discovery_cid_host_url: Option<String>,
    #[norito(default)]
    pub latest_revision: Option<ControlPlaneServiceRevision>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub active_rollout: Option<RolloutRuntimeState>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub last_rollout: Option<RolloutRuntimeState>,
}

#[derive(Clone, Debug)]
struct ScrHostAdmission {
    runtime: SoraContainerRuntimeV1,
    allow_wallet_signing: bool,
    allow_state_writes: bool,
    allow_model_inference: bool,
    allow_model_training: bool,
    network: SoraNetworkPolicyV1,
    cpu_millis: u32,
    memory_bytes: u64,
    ephemeral_storage_bytes: u64,
    max_open_files: u32,
    max_tasks: u16,
    start_grace_secs: u32,
    stop_grace_secs: u32,
    healthcheck_path: Option<String>,
    sandbox_profile_hash: Hash,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
pub(crate) struct ControlPlaneServiceRevision {
    pub sequence: u64,
    pub action: SoracloudAction,
    pub service_version: String,
    pub service_manifest_hash: Hash,
    pub container_manifest_hash: Hash,
    pub replicas: u16,
    pub execution_plane: SoraServiceExecutionPlaneV1,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub route_host: Option<String>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub route_path_prefix: Option<String>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub healthcheck_url: Option<String>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub public_discovery_content_cid: Option<String>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub public_discovery_url: Option<String>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub public_discovery_cid_host_url: Option<String>,
    pub state_binding_count: u32,
    #[norito(default)]
    pub state_bindings: Vec<SoraStateBindingV1>,
    #[norito(default)]
    pub lease_volumes: Vec<SoraLeaseVolumeBindingV1>,
    #[norito(default)]
    pub allow_model_inference: bool,
    #[norito(default)]
    pub allow_model_training: bool,
    /// Runtime type admitted by SCR for this revision.
    pub runtime: SoraContainerRuntimeV1,
    /// Whether wallet-signing syscalls are exposed to the service.
    pub allow_wallet_signing: bool,
    /// Whether non-readonly state bindings are permitted.
    pub allow_state_writes: bool,
    /// Egress network policy admitted for the revision.
    pub network: SoraNetworkPolicyV1,
    /// Admitted CPU budget in millicores.
    pub cpu_millis: u32,
    /// Admitted resident-memory budget in bytes.
    pub memory_bytes: u64,
    /// Admitted ephemeral-storage budget in bytes.
    pub ephemeral_storage_bytes: u64,
    /// Admitted maximum open file descriptors.
    pub max_open_files: u32,
    /// Admitted maximum cooperative tasks/threads.
    pub max_tasks: u16,
    /// SCR startup grace period in seconds.
    pub start_grace_secs: u32,
    /// SCR shutdown grace period in seconds.
    pub stop_grace_secs: u32,
    /// Optional healthcheck path enforced by SCR.
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub healthcheck_path: Option<String>,
    /// Required service-scoped configs declared by the container manifest.
    #[norito(default)]
    pub required_config_names: Vec<String>,
    /// Required service-scoped secrets declared by the container manifest.
    #[norito(default)]
    pub required_secret_names: Vec<String>,
    /// Explicit config exports declared by the container manifest.
    #[norito(default)]
    pub config_exports: Vec<SoraConfigExportV1>,
    /// Deterministic hash of sandbox/capability/resource admission inputs.
    pub sandbox_profile_hash: Hash,
    /// Monotonic simulated SCR process generation.
    pub process_generation: u64,
    /// Sequence that started the current process generation.
    pub process_started_sequence: u64,
    pub signed_by: String,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
pub(crate) struct ControlPlaneAuditEvent {
    pub sequence: u64,
    pub action: SoracloudAction,
    pub service_name: String,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub from_version: Option<String>,
    pub to_version: String,
    pub service_manifest_hash: Hash,
    pub container_manifest_hash: Hash,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub binding_name: Option<String>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub state_key: Option<String>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub config_name: Option<String>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub secret_name: Option<String>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub governance_tx_hash: Option<Hash>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub rollout_handle: Option<String>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub policy_name: Option<String>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub policy_snapshot_hash: Option<Hash>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub jurisdiction_tag: Option<String>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub consent_evidence_hash: Option<Hash>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub break_glass: Option<bool>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub break_glass_reason: Option<String>,
    pub signed_by: String,
}

#[derive(
    Clone, Debug, Default, JsonSerialize, JsonDeserialize, NoritoDeserialize, NoritoSerialize,
)]
struct BindingRuntimeState {
    total_bytes: u64,
    #[norito(default)]
    key_sizes: BTreeMap<String, u64>,
    #[norito(default)]
    ciphertext_records: BTreeMap<String, CiphertextRuntimeRecord>,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
struct CiphertextRuntimeRecord {
    encryption: SoraStateEncryptionV1,
    payload_bytes: u64,
    commitment: Hash,
    last_update_sequence: u64,
    governance_tx_hash: Hash,
    source_action: SoracloudAction,
}

#[cfg(test)]
const _: () = ();

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
struct AgentWalletSpendRequest {
    request_id: String,
    asset_definition: String,
    amount: Quantity,
    created_sequence: u64,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
struct AgentWalletDailySpendEntry {
    asset_definition: String,
    day_bucket: u64,
    spent: Quantity,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
struct AgentMailboxMessage {
    message_id: String,
    from_apartment: String,
    channel: String,
    payload: String,
    payload_hash: Hash,
    enqueued_sequence: u64,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
struct AgentArtifactAllowRule {
    artifact_hash: String,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    provenance_hash: Option<String>,
    added_sequence: u64,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
struct AgentApartmentRuntimeState {
    manifest: AgentApartmentManifestV1,
    manifest_hash: Hash,
    status: AgentRuntimeStatus,
    deployed_sequence: u64,
    lease_started_sequence: u64,
    lease_expires_sequence: u64,
    last_renewed_sequence: u64,
    restart_count: u32,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    last_restart_sequence: Option<u64>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    last_restart_reason: Option<String>,
    #[norito(default)]
    process_generation: u64,
    #[norito(default)]
    process_started_sequence: u64,
    #[norito(default)]
    last_active_sequence: u64,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    last_checkpoint_sequence: Option<u64>,
    #[norito(default)]
    checkpoint_count: u32,
    #[norito(default)]
    persistent_state: BindingRuntimeState,
    #[norito(default)]
    revoked_policy_capabilities: BTreeSet<String>,
    #[norito(default)]
    pending_wallet_requests: BTreeMap<String, AgentWalletSpendRequest>,
    #[norito(default)]
    wallet_daily_spend: BTreeMap<String, AgentWalletDailySpendEntry>,
    #[norito(default)]
    mailbox_queue: Vec<AgentMailboxMessage>,
    autonomy_budget_ceiling_units: u64,
    autonomy_budget_remaining_units: u64,
    #[norito(default)]
    artifact_allowlist: BTreeMap<String, AgentArtifactAllowRule>,
    #[norito(default)]
    autonomy_run_history: Vec<AgentAutonomyRunRecord>,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
pub(crate) struct RolloutRuntimeState {
    pub rollout_handle: String,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub baseline_version: Option<String>,
    pub candidate_version: String,
    pub canary_percent: u8,
    pub traffic_percent: u8,
    pub stage: RolloutStage,
    pub health_failures: u32,
    pub max_health_failures: u32,
    pub health_window_secs: u32,
    pub created_sequence: u64,
    pub updated_sequence: u64,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct AgentMutationResponse {
    pub action: AgentApartmentAction,
    pub apartment_name: String,
    pub sequence: u64,
    pub status: AgentRuntimeStatus,
    pub lease_expires_sequence: u64,
    pub lease_remaining_ticks: u64,
    pub manifest_hash: Hash,
    pub restart_count: u32,
    pub pending_wallet_request_count: u32,
    pub revoked_policy_capability_count: u32,
    pub budget_remaining_units: u64,
    pub allowlist_count: u32,
    pub run_count: u32,
    pub process_generation: u64,
    pub process_started_sequence: u64,
    pub last_active_sequence: u64,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub last_checkpoint_sequence: Option<u64>,
    pub checkpoint_count: u32,
    pub persistent_state_total_bytes: u64,
    pub persistent_state_key_count: u32,
    pub audit_event_count: u32,
    pub signed_by: String,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub capability: Option<String>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub last_restart_sequence: Option<u64>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub last_restart_reason: Option<String>,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct AgentStatusResponse {
    pub schema_version: u16,
    pub apartment_count: u32,
    pub event_count: u32,
    #[norito(default)]
    pub apartments: Vec<AgentApartmentStatusEntry>,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct AgentApartmentStatusEntry {
    pub apartment_name: String,
    pub manifest_hash: Hash,
    pub status: AgentRuntimeStatus,
    pub lease_started_sequence: u64,
    pub lease_expires_sequence: u64,
    pub lease_remaining_ticks: u64,
    pub restart_count: u32,
    pub state_quota_bytes: u64,
    pub tool_capability_count: u32,
    pub policy_capability_count: u32,
    pub revoked_policy_capability_count: u32,
    pub pending_wallet_request_count: u32,
    pub pending_mailbox_message_count: u32,
    pub autonomy_budget_ceiling_units: u64,
    pub autonomy_budget_remaining_units: u64,
    pub artifact_allowlist_count: u32,
    pub autonomy_run_count: u32,
    pub process_generation: u64,
    pub process_started_sequence: u64,
    pub last_active_sequence: u64,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub last_checkpoint_sequence: Option<u64>,
    pub checkpoint_count: u32,
    pub persistent_state_total_bytes: u64,
    pub persistent_state_key_count: u32,
    pub spend_limit_count: u32,
    pub upgrade_policy: iroha_data_model::soracloud::AgentUpgradePolicyV1,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub last_restart_sequence: Option<u64>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub last_restart_reason: Option<String>,
}

impl AgentApartmentStatusEntry {
    fn from_state(apartment_name: &str, state: &AgentApartmentRuntimeState, sequence: u64) -> Self {
        Self {
            apartment_name: apartment_name.to_owned(),
            manifest_hash: state.manifest_hash,
            status: agent_runtime_status_for_sequence(state, sequence),
            lease_started_sequence: state.lease_started_sequence,
            lease_expires_sequence: state.lease_expires_sequence,
            lease_remaining_ticks: agent_lease_remaining_ticks(state, sequence),
            restart_count: state.restart_count,
            state_quota_bytes: state.manifest.state_quota_bytes.get(),
            tool_capability_count: u32::try_from(state.manifest.tool_capabilities.len())
                .unwrap_or(u32::MAX),
            policy_capability_count: u32::try_from(state.manifest.policy_capabilities.len())
                .unwrap_or(u32::MAX),
            revoked_policy_capability_count: agent_revoked_capability_count(state),
            pending_wallet_request_count: agent_pending_wallet_request_count(state),
            pending_mailbox_message_count: agent_pending_mailbox_message_count(state),
            autonomy_budget_ceiling_units: state.autonomy_budget_ceiling_units,
            autonomy_budget_remaining_units: state.autonomy_budget_remaining_units,
            artifact_allowlist_count: agent_allowlist_count(state),
            autonomy_run_count: agent_run_count(state),
            process_generation: state.process_generation,
            process_started_sequence: state.process_started_sequence,
            last_active_sequence: state.last_active_sequence,
            last_checkpoint_sequence: state.last_checkpoint_sequence,
            checkpoint_count: state.checkpoint_count,
            persistent_state_total_bytes: state.persistent_state.total_bytes,
            persistent_state_key_count: agent_persistent_state_key_count(state),
            spend_limit_count: u32::try_from(state.manifest.spend_limits.len()).unwrap_or(u32::MAX),
            upgrade_policy: state.manifest.upgrade_policy.clone(),
            last_restart_sequence: state.last_restart_sequence,
            last_restart_reason: state.last_restart_reason.clone(),
        }
    }
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct AgentWalletMutationResponse {
    pub action: AgentApartmentAction,
    pub apartment_name: String,
    pub sequence: u64,
    pub manifest_hash: Hash,
    pub status: AgentRuntimeStatus,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub asset_definition: Option<String>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub amount: Option<Quantity>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub day_bucket: Option<u64>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub day_spent: Option<Quantity>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub capability: Option<String>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub pending_request_count: u32,
    pub revoked_policy_capability_count: u32,
    pub audit_event_count: u32,
    pub signed_by: String,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct AgentMailboxMutationResponse {
    pub action: AgentApartmentAction,
    pub apartment_name: String,
    pub sequence: u64,
    pub message_id: String,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub from_apartment: Option<String>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub to_apartment: Option<String>,
    pub channel: String,
    pub payload_hash: Hash,
    pub status: AgentRuntimeStatus,
    pub pending_message_count: u32,
    pub audit_event_count: u32,
    pub signed_by: String,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct AgentMailboxStatusResponse {
    pub schema_version: u16,
    pub apartment_name: String,
    pub status: AgentRuntimeStatus,
    pub pending_message_count: u32,
    pub event_count: u32,
    #[norito(default)]
    pub messages: Vec<AgentMailboxMessageEntry>,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct AgentMailboxMessageEntry {
    pub message_id: String,
    pub from_apartment: String,
    pub channel: String,
    pub payload: String,
    pub payload_hash: Hash,
    pub enqueued_sequence: u64,
}

impl AgentMailboxMessageEntry {
    fn from_message(message: &AgentMailboxMessage) -> Self {
        Self {
            message_id: message.message_id.clone(),
            from_apartment: message.from_apartment.clone(),
            channel: message.channel.clone(),
            payload: message.payload.clone(),
            payload_hash: message.payload_hash,
            enqueued_sequence: message.enqueued_sequence,
        }
    }
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
pub(crate) struct AgentRuntimeReceiptRecord {
    pub receipt_id: Hash,
    pub service_name: String,
    pub service_version: String,
    pub handler_name: String,
    pub handler_class: SoraServiceHandlerClassV1,
    pub request_commitment: Hash,
    pub result_commitment: Hash,
    pub certified_by: SoraCertifiedResponsePolicyV1,
    pub emitted_sequence: u64,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub placement_id: Option<Hash>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub selected_validator_account_id: Option<AccountId>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub selected_peer_id: Option<String>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub journal_artifact_hash: Option<Hash>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub checkpoint_artifact_hash: Option<Hash>,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct AgentRuntimeWorkflowStepSummary {
    pub step_index: u32,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub step_id: Option<String>,
    pub request_commitment: Hash,
    pub result_commitment: Hash,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub runtime_receipt: Option<AgentRuntimeReceiptRecord>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub response_json: Option<norito::json::Value>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub response_text: Option<String>,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
pub(crate) struct AgentAutonomyExecutionAuditRecord {
    pub sequence: u64,
    pub succeeded: bool,
    pub result_commitment: Hash,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub service_name: Option<String>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub service_version: Option<String>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub handler_name: Option<String>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub runtime_receipt_id: Option<Hash>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub journal_artifact_hash: Option<Hash>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub checkpoint_artifact_hash: Option<Hash>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct AgentRuntimeExecutionSummary {
    pub apartment_name: String,
    pub run_id: String,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub service_name: Option<String>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub service_version: Option<String>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub handler_name: Option<String>,
    pub succeeded: bool,
    pub result_commitment: Hash,
    pub journal_artifact_hash: Hash,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub checkpoint_artifact_hash: Option<Hash>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub runtime_receipt: Option<AgentRuntimeReceiptRecord>,
    #[norito(default)]
    pub workflow_steps: Vec<AgentRuntimeWorkflowStepSummary>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub response_json: Option<norito::json::Value>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub response_text: Option<String>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct AgentAutonomyMutationResponse {
    pub action: AgentApartmentAction,
    pub apartment_name: String,
    pub sequence: u64,
    pub status: AgentRuntimeStatus,
    pub lease_expires_sequence: u64,
    pub lease_remaining_ticks: u64,
    pub manifest_hash: Hash,
    pub artifact_hash: String,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub provenance_hash: Option<String>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub run_label: Option<String>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub workflow_input_json: Option<String>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub budget_units: Option<u64>,
    pub budget_remaining_units: u64,
    pub allowlist_count: u32,
    pub run_count: u32,
    pub process_generation: u64,
    pub process_started_sequence: u64,
    pub last_active_sequence: u64,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub last_checkpoint_sequence: Option<u64>,
    pub checkpoint_count: u32,
    pub persistent_state_total_bytes: u64,
    pub persistent_state_key_count: u32,
    pub audit_event_count: u32,
    pub signed_by: String,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub runtime_execution: Option<AgentRuntimeExecutionSummary>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub runtime_execution_error: Option<String>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub authoritative_runtime_receipt: Option<AgentRuntimeReceiptRecord>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub authoritative_runtime_receipt_error: Option<String>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub authoritative_execution_audit: Option<AgentAutonomyExecutionAuditRecord>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub authoritative_execution_audit_error: Option<String>,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct AgentAutonomyStatusResponse {
    pub apartment_name: String,
    pub sequence: u64,
    pub status: AgentRuntimeStatus,
    pub lease_expires_sequence: u64,
    pub lease_remaining_ticks: u64,
    pub manifest_hash: Hash,
    pub revoked_policy_capability_count: u32,
    pub budget_ceiling_units: u64,
    pub budget_remaining_units: u64,
    pub allowlist_count: u32,
    pub run_count: u32,
    pub process_generation: u64,
    pub process_started_sequence: u64,
    pub last_active_sequence: u64,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub last_checkpoint_sequence: Option<u64>,
    pub checkpoint_count: u32,
    pub persistent_state_total_bytes: u64,
    pub persistent_state_key_count: u32,
    #[norito(default)]
    pub allowlist: Vec<AgentAutonomyAllowlistEntry>,
    #[norito(default)]
    pub recent_runs: Vec<AgentAutonomyRunRecord>,
    #[norito(default)]
    pub runtime_recent_runs: Vec<AgentRuntimeExecutionSummary>,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct AgentAutonomyAllowlistEntry {
    pub artifact_hash: String,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub provenance_hash: Option<String>,
    pub added_sequence: u64,
}

impl AgentAutonomyAllowlistEntry {
    fn from_rule(rule: &AgentArtifactAllowRule) -> Self {
        Self {
            artifact_hash: rule.artifact_hash.clone(),
            provenance_hash: rule.provenance_hash.clone(),
            added_sequence: rule.added_sequence,
        }
    }
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize, NoritoDeserialize, NoritoSerialize)]
pub(crate) struct AgentAutonomyRunRecord {
    pub run_id: String,
    pub artifact_hash: String,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub provenance_hash: Option<String>,
    pub budget_units: u64,
    pub run_label: String,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub workflow_input_json: Option<String>,
    pub approved_sequence: u64,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub authoritative_runtime_receipt: Option<AgentRuntimeReceiptRecord>,
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    pub authoritative_execution_audit: Option<AgentAutonomyExecutionAuditRecord>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SoracloudErrorKind {
    BadRequest,
    Unauthorized,
    NotFound,
    Conflict,
    Internal,
}

#[derive(Debug, JsonSerialize)]
struct SoracloudErrorBody {
    code: &'static str,
    message: String,
}

#[derive(Debug)]
pub(crate) struct SoracloudError {
    kind: SoracloudErrorKind,
    message: String,
}

impl SoracloudError {
    fn bad_request(message: impl Into<String>) -> Self {
        Self {
            kind: SoracloudErrorKind::BadRequest,
            message: message.into(),
        }
    }

    fn unauthorized(message: impl Into<String>) -> Self {
        Self {
            kind: SoracloudErrorKind::Unauthorized,
            message: message.into(),
        }
    }

    fn not_found(message: impl Into<String>) -> Self {
        Self {
            kind: SoracloudErrorKind::NotFound,
            message: message.into(),
        }
    }

    fn conflict(message: impl Into<String>) -> Self {
        Self {
            kind: SoracloudErrorKind::Conflict,
            message: message.into(),
        }
    }

    fn internal(message: impl Into<String>) -> Self {
        Self {
            kind: SoracloudErrorKind::Internal,
            message: message.into(),
        }
    }

    fn code(&self) -> &'static str {
        match self.kind {
            SoracloudErrorKind::BadRequest => "bad_request",
            SoracloudErrorKind::Unauthorized => "invalid_signature",
            SoracloudErrorKind::NotFound => "not_found",
            SoracloudErrorKind::Conflict => "conflict",
            SoracloudErrorKind::Internal => "internal",
        }
    }

    fn status(&self) -> StatusCode {
        match self.kind {
            SoracloudErrorKind::BadRequest => StatusCode::BAD_REQUEST,
            SoracloudErrorKind::Unauthorized => StatusCode::UNAUTHORIZED,
            SoracloudErrorKind::NotFound => StatusCode::NOT_FOUND,
            SoracloudErrorKind::Conflict => StatusCode::CONFLICT,
            SoracloudErrorKind::Internal => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }
}

impl IntoResponse for SoracloudError {
    fn into_response(self) -> Response {
        let status = self.status();
        let body = SoracloudErrorBody {
            code: self.code(),
            message: self.message,
        };
        (status, JsonBody(body)).into_response()
    }
}

fn admit_scr_host_bundle(
    bundle: &SoraDeploymentBundleV1,
) -> Result<ScrHostAdmission, SoracloudError> {
    let container = &bundle.container;
    let resources = container.resources;
    let lifecycle = &container.lifecycle;

    if resources.cpu_millis.get() > SCR_HOST_MAX_CPU_MILLIS {
        return Err(SoracloudError::bad_request(format!(
            "container.resources.cpu_millis exceeds SCR cap ({SCR_HOST_MAX_CPU_MILLIS})"
        )));
    }
    if resources.memory_bytes.get() > SCR_HOST_MAX_MEMORY_BYTES {
        return Err(SoracloudError::bad_request(format!(
            "container.resources.memory_bytes exceeds SCR cap ({SCR_HOST_MAX_MEMORY_BYTES})"
        )));
    }
    if resources.ephemeral_storage_bytes.get() > SCR_HOST_MAX_EPHEMERAL_STORAGE_BYTES {
        return Err(SoracloudError::bad_request(format!(
            "container.resources.ephemeral_storage_bytes exceeds SCR cap ({SCR_HOST_MAX_EPHEMERAL_STORAGE_BYTES})"
        )));
    }
    if resources.max_open_files.get() > SCR_HOST_MAX_OPEN_FILES {
        return Err(SoracloudError::bad_request(format!(
            "container.resources.max_open_files exceeds SCR cap ({SCR_HOST_MAX_OPEN_FILES})"
        )));
    }
    if resources.max_tasks.get() > SCR_HOST_MAX_TASKS {
        return Err(SoracloudError::bad_request(format!(
            "container.resources.max_tasks exceeds SCR cap ({SCR_HOST_MAX_TASKS})"
        )));
    }
    if lifecycle.start_grace_secs.get() > SCR_HOST_MAX_START_GRACE_SECS {
        return Err(SoracloudError::bad_request(format!(
            "container.lifecycle.start_grace_secs exceeds SCR cap ({SCR_HOST_MAX_START_GRACE_SECS})"
        )));
    }
    if lifecycle.stop_grace_secs.get() > SCR_HOST_MAX_STOP_GRACE_SECS {
        return Err(SoracloudError::bad_request(format!(
            "container.lifecycle.stop_grace_secs exceeds SCR cap ({SCR_HOST_MAX_STOP_GRACE_SECS})"
        )));
    }

    if !container.capabilities.allow_state_writes
        && bundle
            .service
            .state_bindings
            .iter()
            .any(|binding| binding.mutability != SoraStateMutabilityV1::ReadOnly)
    {
        return Err(SoracloudError::bad_request(
            "container capability `allow_state_writes=false` conflicts with non-readonly state bindings",
        ));
    }

    if let SoraNetworkPolicyV1::Allowlist(entries) = &container.capabilities.network {
        if entries.is_empty() {
            return Err(SoracloudError::bad_request(
                "container capability network allowlist must not be empty",
            ));
        }
        let mut seen = BTreeSet::new();
        for entry in entries {
            let normalized = entry.host.trim();
            if normalized.is_empty() {
                return Err(SoracloudError::bad_request(
                    "container capability network allowlist contains an empty host",
                ));
            }
            if normalized.chars().any(char::is_control)
                || normalized.chars().any(char::is_whitespace)
            {
                return Err(SoracloudError::bad_request(
                    "container capability network allowlist contains invalid host characters",
                ));
            }
            if !seen.insert(normalized.to_ascii_lowercase()) {
                return Err(SoracloudError::bad_request(
                    "container capability network allowlist must not contain duplicates",
                ));
            }
            if entry.ports.is_empty() {
                return Err(SoracloudError::bad_request(
                    "container capability network allowlist entries must include at least one port",
                ));
            }
            let mut seen_ports = BTreeSet::new();
            for port in &entry.ports {
                if *port == 0 {
                    return Err(SoracloudError::bad_request(
                        "container capability network allowlist contains invalid port 0",
                    ));
                }
                if !seen_ports.insert(*port) {
                    return Err(SoracloudError::bad_request(
                        "container capability network allowlist must not contain duplicate ports per host",
                    ));
                }
            }
        }
    }

    let network_policy = container.capabilities.network.to_owned();
    let healthcheck_path = lifecycle.healthcheck_path.as_deref().map(str::to_owned);
    let sandbox_profile = (
        container.runtime,
        network_policy.clone(),
        container.capabilities.allow_wallet_signing,
        container.capabilities.allow_state_writes,
        container.capabilities.allow_model_inference,
        container.capabilities.allow_model_training,
        (
            resources.cpu_millis.get(),
            resources.memory_bytes.get(),
            resources.ephemeral_storage_bytes.get(),
            resources.max_open_files.get(),
            resources.max_tasks.get(),
        ),
        (
            lifecycle.start_grace_secs.get(),
            lifecycle.stop_grace_secs.get(),
            healthcheck_path.clone(),
        ),
    );
    let sandbox_profile_hash =
        Hash::new(&norito::to_bytes(&sandbox_profile).map_err(|err| {
            SoracloudError::internal(format!("failed to encode SCR profile: {err}"))
        })?);

    Ok(ScrHostAdmission {
        runtime: container.runtime,
        allow_wallet_signing: container.capabilities.allow_wallet_signing,
        allow_state_writes: container.capabilities.allow_state_writes,
        allow_model_inference: container.capabilities.allow_model_inference,
        allow_model_training: container.capabilities.allow_model_training,
        network: network_policy,
        cpu_millis: resources.cpu_millis.get(),
        memory_bytes: resources.memory_bytes.get(),
        ephemeral_storage_bytes: resources.ephemeral_storage_bytes.get(),
        max_open_files: resources.max_open_files.get(),
        max_tasks: resources.max_tasks.get(),
        start_grace_secs: lifecycle.start_grace_secs.get(),
        stop_grace_secs: lifecycle.stop_grace_secs.get(),
        healthcheck_path,
        sandbox_profile_hash,
    })
}

fn parse_agent_apartment_name(apartment_name: &str) -> Result<String, SoracloudError> {
    let normalized = apartment_name.trim();
    let parsed: Name = normalized
        .parse()
        .map_err(|err| SoracloudError::bad_request(format!("invalid apartment_name: {err}")))?;
    Ok(parsed.to_string())
}

fn parse_name(value: &str, field: &'static str) -> Result<Name, SoracloudError> {
    value
        .parse()
        .map_err(|err| SoracloudError::bad_request(format!("invalid {field}: {err}")))
}

fn parse_service_name(service_name: &str) -> Result<Name, SoracloudError> {
    parse_name(service_name.trim(), "service_name")
}

fn parse_optional_service_name(service_name: Option<&str>) -> Result<Option<Name>, SoracloudError> {
    service_name.map(parse_service_name).transpose()
}

fn parse_training_model_name(model_name: &str) -> Result<String, SoracloudError> {
    let normalized = model_name.trim();
    let parsed: Name = normalized
        .parse()
        .map_err(|err| SoracloudError::bad_request(format!("invalid model_name: {err}")))?;
    Ok(parsed.to_string())
}

fn normalize_hf_token(
    field_name: &'static str,
    value: &str,
    max_bytes: usize,
) -> Result<String, SoracloudError> {
    let normalized = value.trim();
    if normalized.is_empty() {
        return Err(SoracloudError::bad_request(format!(
            "{field_name} must not be empty"
        )));
    }
    if normalized.len() > max_bytes {
        return Err(SoracloudError::bad_request(format!(
            "{field_name} exceeds max bytes ({max_bytes})"
        )));
    }
    if normalized.chars().any(char::is_control) || normalized.chars().any(char::is_whitespace) {
        return Err(SoracloudError::bad_request(format!(
            "{field_name} must not contain control characters or whitespace"
        )));
    }
    Ok(normalized.to_owned())
}

fn parse_hf_repo_id(repo_id: &str) -> Result<String, SoracloudError> {
    normalize_hf_token("repo_id", repo_id, HF_REPO_ID_MAX_BYTES)
}

fn parse_hf_revision(resolved_revision: &str) -> Result<String, SoracloudError> {
    normalize_hf_token(
        "resolved_revision",
        resolved_revision,
        HF_REVISION_MAX_BYTES,
    )
}

fn parse_hf_resolved_revision(resolved_revision: Option<&str>) -> Result<String, SoracloudError> {
    resolved_revision
        .map(parse_hf_revision)
        .transpose()
        .map(|resolved| resolved.unwrap_or_else(|| HF_DEFAULT_RESOLVED_REVISION.to_owned()))
}

fn parse_hf_model_name(model_name: &str) -> Result<String, SoracloudError> {
    normalize_hf_token("model_name", model_name, HF_MODEL_NAME_MAX_BYTES)
}

fn parse_optional_account_id(
    state: &iroha_core::state::State,
    telemetry: &crate::routing::MaybeTelemetry,
    context: &'static str,
    account_id: Option<&str>,
) -> Result<Option<AccountId>, SoracloudError> {
    account_id
        .map(|literal| {
            crate::routing::parse_account_literal_with_state(
                state,
                literal.trim(),
                telemetry,
                context,
            )
            .map(|(account_id, _)| account_id)
            .map_err(|err| SoracloudError::bad_request(format!("invalid account_id: {err}")))
        })
        .transpose()
}

fn parse_storage_class_query(storage_class: &str) -> Result<StorageClass, SoracloudError> {
    match storage_class.trim().to_ascii_lowercase().as_str() {
        "hot" => Ok(StorageClass::Hot),
        "warm" => Ok(StorageClass::Warm),
        "cold" => Ok(StorageClass::Cold),
        _ => Err(SoracloudError::bad_request(
            "invalid storage_class: expected one of hot, warm, or cold",
        )),
    }
}

fn hf_source_id(repo_id: &str, resolved_revision: &str) -> Result<Hash, SoracloudError> {
    let payload = norito::to_bytes(&(repo_id, resolved_revision))
        .map_err(|err| SoracloudError::internal(format!("failed to encode hf source id: {err}")))?;
    Ok(Hash::new(payload))
}

fn hf_shared_lease_pool_id(
    source_id: Hash,
    storage_class: StorageClass,
    lease_term_ms: u64,
) -> Result<Hash, SoracloudError> {
    let payload = norito::to_bytes(&(source_id, storage_class, lease_term_ms)).map_err(|err| {
        SoracloudError::internal(format!("failed to encode hf shared lease pool id: {err}"))
    })?;
    Ok(Hash::new(payload))
}

fn hf_profile_http_client(
    config: &iroha_config::parameters::actual::SoracloudRuntimeHuggingFace,
) -> Result<reqwest::Client, SoracloudError> {
    reqwest::Client::builder()
        .timeout(config.request_timeout)
        .build()
        .map_err(|err| {
            SoracloudError::internal(format!(
                "failed to build Hugging Face profile-derivation client: {err}"
            ))
        })
}

fn normalize_hf_base_url(base_url: &str) -> Result<reqwest::Url, SoracloudError> {
    let trimmed = base_url.trim();
    let with_scheme = if trimmed.contains("://") {
        trimmed.to_owned()
    } else {
        format!("https://{trimmed}")
    };
    let mut url = reqwest::Url::parse(&with_scheme).map_err(|err| {
        SoracloudError::bad_request(format!("invalid Hugging Face base URL: {err}"))
    })?;
    let normalized_path = match url.path().trim_end_matches('/') {
        "" => "/".to_owned(),
        path => path.to_owned(),
    };
    url.set_path(&normalized_path);
    Ok(url)
}

fn hf_model_info_url(
    config: &iroha_config::parameters::actual::SoracloudRuntimeHuggingFace,
    repo_id: &str,
    resolved_revision: &str,
) -> Result<reqwest::Url, SoracloudError> {
    let mut url = normalize_hf_base_url(&config.api_base_url)?;
    {
        let mut segments = url
            .path_segments_mut()
            .map_err(|_| SoracloudError::bad_request("invalid Hugging Face API base URL"))?;
        for component in ["models"]
            .into_iter()
            .chain(repo_id.split('/'))
            .chain(["revision", resolved_revision].into_iter())
        {
            segments.push(component);
        }
    }
    Ok(url)
}

fn hf_repo_file_url(
    config: &iroha_config::parameters::actual::SoracloudRuntimeHuggingFace,
    repo_id: &str,
    resolved_revision: &str,
    file_path: &str,
) -> Result<reqwest::Url, SoracloudError> {
    let mut url = normalize_hf_base_url(&config.hub_base_url)?;
    {
        let mut segments = url
            .path_segments_mut()
            .map_err(|_| SoracloudError::bad_request("invalid Hugging Face Hub base URL"))?;
        for component in repo_id
            .split('/')
            .chain(["resolve", resolved_revision].into_iter())
            .chain(file_path.split('/'))
        {
            segments.push(component);
        }
    }
    Ok(url)
}

async fn hf_content_length_bytes(
    client: &reqwest::Client,
    config: &iroha_config::parameters::actual::SoracloudRuntimeHuggingFace,
    repo_id: &str,
    resolved_revision: &str,
    file_path: &str,
) -> Result<u64, SoracloudError> {
    let file_url = hf_repo_file_url(config, repo_id, resolved_revision, file_path)?;
    let response = client.head(file_url.clone()).send().await.map_err(|err| {
        SoracloudError::internal(format!(
            "failed to query Hugging Face file headers from {file_url}: {err}"
        ))
    })?;
    if !response.status().is_success() {
        return Err(SoracloudError::conflict(format!(
            "Hugging Face file `{file_path}` for `{repo_id}@{resolved_revision}` returned {}",
            response.status()
        )));
    }
    response
        .headers()
        .get(reqwest::header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
        .ok_or_else(|| {
            SoracloudError::conflict(format!(
                "Hugging Face file `{file_path}` for `{repo_id}@{resolved_revision}` is missing Content-Length"
            ))
        })
}

async fn derive_hf_resource_profile(
    config: &iroha_config::parameters::actual::SoracloudRuntimeHuggingFace,
    repo_id: &str,
    resolved_revision: &str,
) -> Result<SoraHfResourceProfileV1, SoracloudError> {
    let client = hf_profile_http_client(config)?;
    let info_url = hf_model_info_url(config, repo_id, resolved_revision)?;
    let response = client.get(info_url.clone()).send().await.map_err(|err| {
        SoracloudError::internal(format!(
            "failed to fetch Hugging Face model info from {info_url}: {err}"
        ))
    })?;
    if !response.status().is_success() {
        return Err(SoracloudError::conflict(format!(
            "Hugging Face model info request for `{repo_id}@{resolved_revision}` returned {}",
            response.status()
        )));
    }
    let body = response.bytes().await.map_err(|err| {
        SoracloudError::internal(format!(
            "failed to read Hugging Face model info response from {info_url}: {err}"
        ))
    })?;
    let model_info: norito::json::Value = norito::json::from_slice(&body).map_err(|err| {
        SoracloudError::internal(format!(
            "failed to decode Hugging Face model info JSON for `{repo_id}@{resolved_revision}`: {err}"
        ))
    })?;
    let sibling_paths = model_info
        .get("siblings")
        .and_then(norito::json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.get("rfilename").and_then(norito::json::Value::as_str))
        .map(ToOwned::to_owned)
        .collect::<Vec<_>>();

    let select_paths = |extensions: &[&str]| {
        sibling_paths
            .iter()
            .filter(|path| {
                let normalized = path.to_ascii_lowercase();
                extensions
                    .iter()
                    .any(|extension| normalized.ends_with(extension))
            })
            .cloned()
            .collect::<Vec<_>>()
    };
    let (backend_family, model_format, weight_files) = if let files @ [_first, ..] =
        select_paths(&[".gguf"]).as_slice()
    {
        (
            SoraHfBackendFamilyV1::Gguf,
            SoraHfModelFormatV1::Gguf,
            files.to_vec(),
        )
    } else if let files @ [_first, ..] = select_paths(&[".safetensors"]).as_slice() {
        (
            SoraHfBackendFamilyV1::Transformers,
            SoraHfModelFormatV1::Safetensors,
            files.to_vec(),
        )
    } else if let files @ [_first, ..] = select_paths(&[".bin", ".pt", ".pth"]).as_slice() {
        (
            SoraHfBackendFamilyV1::Transformers,
            SoraHfModelFormatV1::PyTorch,
            files.to_vec(),
        )
    } else {
        return Err(SoracloudError::conflict(format!(
            "no supported Hugging Face model weights were found for `{repo_id}@{resolved_revision}`"
        )));
    };

    let mut required_model_bytes = 0_u64;
    for file_path in &weight_files {
        required_model_bytes = required_model_bytes.saturating_add(
            hf_content_length_bytes(&client, config, repo_id, resolved_revision, file_path).await?,
        );
    }
    if required_model_bytes == 0 {
        return Err(SoracloudError::conflict(format!(
            "derived Hugging Face model size for `{repo_id}@{resolved_revision}` was zero bytes"
        )));
    }

    let disk_cache_bytes_floor = required_model_bytes;
    let ram_bytes_floor = match backend_family {
        SoraHfBackendFamilyV1::Gguf => required_model_bytes
            .saturating_mul(3)
            .saturating_div(2)
            .max(required_model_bytes),
        SoraHfBackendFamilyV1::Transformers => required_model_bytes
            .saturating_mul(2)
            .max(required_model_bytes),
    };

    Ok(SoraHfResourceProfileV1 {
        required_model_bytes,
        backend_family,
        model_format,
        disk_cache_bytes_floor,
        ram_bytes_floor,
        vram_bytes_floor: 0,
    })
}

fn verify_auxiliary_provenance_payload(
    signer: &SoracloudMutationSigner,
    provenance: &ManifestProvenance,
    payload: Vec<u8>,
    signer_error: &'static str,
    signature_error: &'static str,
) -> Result<(), SoracloudError> {
    if provenance.signer != signer.request_signer {
        return Err(SoracloudError::unauthorized(signer_error));
    }
    verify_signature_for_signer(&provenance.signature, &provenance.signer, &payload)
        .map_err(|_| SoracloudError::bad_request(signature_error))?;
    Ok(())
}

fn verify_signature_for_signer(
    signature: &Signature,
    signer: &PublicKey,
    payload: &[u8],
) -> Result<(), iroha_crypto::Error> {
    match signer.try_algorithm() {
        Ok(Algorithm::Ed25519) => {
            iroha_crypto::ed25519_parse_signature(signature.payload())?;
        }
        Ok(Algorithm::MlDsa) => {
            iroha_crypto::mldsa65_parse_signature(signature.payload())?;
        }
        _ => {}
    }
    signature.verify(signer, payload)
}

fn verify_provenance_signature(
    provenance: &ManifestProvenance,
    payload: Result<Vec<u8>, SoracloudError>,
    error: &'static str,
) -> Result<(), SoracloudError> {
    verify_signature_for_signer(&provenance.signature, &provenance.signer, &payload?)
        .map_err(|_| SoracloudError::unauthorized(error))
}

fn required_generated_bundle_provenance(
    bundle: &SoraDeploymentBundleV1,
    signer: &SoracloudMutationSigner,
    provenance: Option<&ManifestProvenance>,
) -> Result<ManifestProvenance, SoracloudError> {
    let provenance = provenance.ok_or_else(|| {
        SoracloudError::bad_request(
            "generated_service_provenance is required when deploying a new HF-generated service",
        )
    })?;
    let payload = encode_bundle_signature_payload(bundle, &BTreeMap::new(), &BTreeMap::new())?;
    verify_auxiliary_provenance_payload(
        signer,
        provenance,
        payload,
        "generated service provenance signer must match the signed request signer",
        "generated service provenance signature verification failed",
    )?;
    Ok(provenance.clone())
}

fn required_generated_agent_deploy_provenance(
    manifest: &AgentApartmentManifestV1,
    signer: &SoracloudMutationSigner,
    provenance: Option<&ManifestProvenance>,
) -> Result<ManifestProvenance, SoracloudError> {
    let provenance = provenance.ok_or_else(|| {
        SoracloudError::bad_request(
            "generated_apartment_provenance is required when deploying a new HF-generated apartment",
        )
    })?;
    let payload = encoded_provenance_payload(
        encode_agent_deploy_provenance_payload(
            manifest.clone(),
            HF_GENERATED_AGENT_LEASE_TICKS,
            Some(HF_GENERATED_AGENT_AUTONOMY_BUDGET_UNITS),
        ),
        "generated HF agent deploy",
    )?;
    verify_auxiliary_provenance_payload(
        signer,
        provenance,
        payload,
        "generated apartment provenance signer must match the signed request signer",
        "generated apartment provenance signature verification failed",
    )?;
    Ok(provenance.clone())
}

fn authoritative_active_service_bundle(
    world: &impl WorldReadOnly,
    service_name: &Name,
) -> Result<Option<SoraDeploymentBundleV1>, SoracloudError> {
    let Some(deployment) = world
        .soracloud_service_deployments()
        .get(service_name)
        .cloned()
    else {
        return Ok(None);
    };
    world
        .soracloud_service_revisions()
        .get(&(
            service_name.to_string(),
            deployment.current_service_version.clone(),
        ))
        .cloned()
        .map(Some)
        .ok_or_else(|| {
            SoracloudError::internal(format!(
                "service `{service_name}` points to missing admitted revision `{}`",
                deployment.current_service_version
            ))
        })
}

fn ensure_hf_generated_service_instruction(
    app: &SharedAppState,
    signer: &SoracloudMutationSigner,
    bundle: &SoraDeploymentBundleV1,
    source_id: &Hash,
    repo_id: &str,
    resolved_revision: &str,
    model_name: &str,
    generated_provenance: Option<&ManifestProvenance>,
) -> Result<Option<InstructionBox>, SoracloudError> {
    let state_view = app.state.view();
    let world = state_view.world();
    if let Some(existing_bundle) =
        authoritative_active_service_bundle(world, &bundle.service.service_name)?
    {
        let Some(binding) = soracloud_hf_generated_source_binding(&existing_bundle) else {
            return Err(SoracloudError::conflict(format!(
                "service `{}` is already deployed and is not an auto-generated HF inference service",
                bundle.service.service_name
            )));
        };
        if binding.source_id == source_id.to_string()
            && binding.repo_id == repo_id
            && binding.resolved_revision == resolved_revision
            && binding.model_name == model_name
        {
            return Ok(None);
        }
        return Err(SoracloudError::conflict(format!(
            "service `{}` is already bound to HF source `{}` and cannot be reused for `{repo_id}@{resolved_revision}`",
            bundle.service.service_name, binding.source_id
        )));
    }

    admit_scr_host_bundle(bundle)?;
    let provenance = required_generated_bundle_provenance(bundle, signer, generated_provenance)?;
    Ok(Some(InstructionBox::from(
        isi::soracloud::DeploySoracloudService {
            bundle: bundle.clone(),
            initial_service_configs: BTreeMap::new(),
            initial_service_secrets: BTreeMap::new(),
            provenance,
        },
    )))
}

fn ensure_hf_generated_agent_instruction(
    app: &SharedAppState,
    signer: &SoracloudMutationSigner,
    manifest: &AgentApartmentManifestV1,
    generated_provenance: Option<&ManifestProvenance>,
) -> Result<Option<InstructionBox>, SoracloudError> {
    let state_view = app.state.view();
    let world = state_view.world();
    if let Some(record) = world
        .soracloud_agent_apartments()
        .get(manifest.apartment_name.as_ref())
        .cloned()
    {
        if record.manifest == *manifest {
            return Ok(None);
        }
        return Err(SoracloudError::conflict(format!(
            "apartment `{}` is already deployed and is not the generated HF apartment for this service",
            manifest.apartment_name
        )));
    }

    let provenance =
        required_generated_agent_deploy_provenance(manifest, signer, generated_provenance)?;
    Ok(Some(InstructionBox::from(
        isi::soracloud::DeploySoracloudAgentApartment {
            manifest: manifest.clone(),
            lease_ticks: HF_GENERATED_AGENT_LEASE_TICKS,
            autonomy_budget_units: HF_GENERATED_AGENT_AUTONOMY_BUDGET_UNITS,
            provenance,
        },
    )))
}

fn parse_training_job_id(job_id: &str) -> Result<String, SoracloudError> {
    let normalized = job_id.trim();
    if normalized.is_empty() {
        return Err(SoracloudError::bad_request("job_id must not be empty"));
    }
    if normalized.len() > TRAINING_MAX_IDENTIFIER_BYTES {
        return Err(SoracloudError::bad_request(format!(
            "job_id exceeds max bytes ({TRAINING_MAX_IDENTIFIER_BYTES})"
        )));
    }
    if normalized.chars().any(char::is_control) {
        return Err(SoracloudError::bad_request(
            "job_id must not contain control characters",
        ));
    }
    if normalized.chars().any(|ch| ch.is_ascii_whitespace()) {
        return Err(SoracloudError::bad_request(
            "job_id must not contain whitespace",
        ));
    }
    if !normalized
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.' | ':' | '#'))
    {
        return Err(SoracloudError::bad_request(
            "job_id must use only ASCII letters, digits, or [- _ . : #]",
        ));
    }
    Ok(normalized.to_owned())
}

fn parse_model_weight_version(weight_version: &str) -> Result<String, SoracloudError> {
    let normalized = weight_version.trim();
    if normalized.is_empty() {
        return Err(SoracloudError::bad_request(
            "weight_version must not be empty",
        ));
    }
    if normalized.len() > TRAINING_MAX_IDENTIFIER_BYTES {
        return Err(SoracloudError::bad_request(format!(
            "weight_version exceeds max bytes ({TRAINING_MAX_IDENTIFIER_BYTES})"
        )));
    }
    if normalized.chars().any(char::is_control) {
        return Err(SoracloudError::bad_request(
            "weight_version must not contain control characters",
        ));
    }
    if normalized.chars().any(|ch| ch.is_ascii_whitespace()) {
        return Err(SoracloudError::bad_request(
            "weight_version must not contain whitespace",
        ));
    }
    if !normalized
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.' | ':' | '#'))
    {
        return Err(SoracloudError::bad_request(
            "weight_version must use only ASCII letters, digits, or [- _ . : #]",
        ));
    }
    Ok(normalized.to_owned())
}

#[cfg(test)]
const _: () = ();

fn authoritative_training_job_status(status: SoraTrainingJobStatusV1) -> TrainingJobStatus {
    match status {
        SoraTrainingJobStatusV1::Running => TrainingJobStatus::Running,
        SoraTrainingJobStatusV1::Completed => TrainingJobStatus::Completed,
        SoraTrainingJobStatusV1::RetryPending => TrainingJobStatus::RetryPending,
        SoraTrainingJobStatusV1::Exhausted => TrainingJobStatus::Exhausted,
    }
}

fn authoritative_training_job_status_entry(
    service_name: &str,
    record: &SoraTrainingJobRecordV1,
) -> TrainingJobStatusEntry {
    TrainingJobStatusEntry {
        service_name: service_name.to_owned(),
        model_name: record.model_name.clone(),
        job_id: record.job_id.clone(),
        status: authoritative_training_job_status(record.status),
        worker_group_size: record.worker_group_size,
        target_steps: record.target_steps,
        completed_steps: record.completed_steps,
        checkpoint_interval_steps: record.checkpoint_interval_steps,
        last_checkpoint_step: record.last_checkpoint_step,
        checkpoint_count: record.checkpoint_count,
        retry_count: record.retry_count,
        max_retries: record.max_retries,
        step_compute_units: record.step_compute_units,
        compute_budget_units: record.compute_budget_units,
        compute_consumed_units: record.compute_consumed_units,
        compute_remaining_units: record
            .compute_budget_units
            .saturating_sub(record.compute_consumed_units),
        storage_budget_bytes: record.storage_budget_bytes,
        storage_consumed_bytes: record.storage_consumed_bytes,
        storage_remaining_bytes: record
            .storage_budget_bytes
            .saturating_sub(record.storage_consumed_bytes),
        latest_metrics_hash: record.latest_metrics_hash,
        last_failure_reason: record.last_failure_reason.clone(),
        created_sequence: record.created_sequence,
        updated_sequence: record.updated_sequence,
    }
}

fn authoritative_model_weight_version_entry(
    version: &SoraModelWeightVersionRecordV1,
) -> ModelWeightVersionEntry {
    ModelWeightVersionEntry {
        weight_version: version.weight_version.clone(),
        parent_version: version.parent_version.clone(),
        training_job_id: version.training_job_id.clone(),
        weight_artifact_hash: version.weight_artifact_hash,
        dataset_ref: version.dataset_ref.clone(),
        training_config_hash: version.training_config_hash,
        reproducibility_hash: version.reproducibility_hash,
        provenance_attestation_hash: version.provenance_attestation_hash,
        registered_sequence: version.registered_sequence,
        promoted_sequence: version.promoted_sequence,
        gate_report_hash: version.gate_report_hash,
    }
}

fn authoritative_model_weight_status_entry(
    service_name: &str,
    registry: &SoraModelRegistryV1,
    versions: Vec<ModelWeightVersionEntry>,
) -> ModelWeightStatusEntry {
    ModelWeightStatusEntry {
        service_name: service_name.to_owned(),
        model_name: registry.model_name.clone(),
        current_version: registry.current_version.clone(),
        version_count: u32::try_from(versions.len()).unwrap_or(u32::MAX),
        versions,
    }
}

fn authoritative_model_artifact_status_entry(
    service_name: &str,
    artifact: &SoraModelArtifactRecordV1,
) -> ModelArtifactStatusEntry {
    ModelArtifactStatusEntry {
        service_name: service_name.to_owned(),
        model_name: artifact.model_name.clone(),
        artifact_id: artifact.artifact_id.clone(),
        training_job_id: artifact.training_job_id.clone(),
        weight_version: artifact.weight_version.clone(),
        weight_artifact_hash: artifact.weight_artifact_hash,
        dataset_ref: artifact.dataset_ref.clone(),
        training_config_hash: artifact.training_config_hash,
        reproducibility_hash: artifact.reproducibility_hash,
        provenance_attestation_hash: artifact.provenance_attestation_hash,
        registered_sequence: artifact.registered_sequence,
        consumed_by_version: artifact.consumed_by_version.clone(),
        chunk_manifest_root: artifact.chunk_manifest_root,
    }
}

fn agent_runtime_status_for_sequence(
    state: &AgentApartmentRuntimeState,
    current_sequence: u64,
) -> AgentRuntimeStatus {
    if current_sequence >= state.lease_expires_sequence {
        AgentRuntimeStatus::LeaseExpired
    } else {
        state.status
    }
}

fn agent_lease_remaining_ticks(state: &AgentApartmentRuntimeState, current_sequence: u64) -> u64 {
    state
        .lease_expires_sequence
        .saturating_sub(current_sequence)
}

fn agent_revoked_capability_count(state: &AgentApartmentRuntimeState) -> u32 {
    u32::try_from(state.revoked_policy_capabilities.len()).unwrap_or(u32::MAX)
}

fn agent_pending_wallet_request_count(state: &AgentApartmentRuntimeState) -> u32 {
    u32::try_from(state.pending_wallet_requests.len()).unwrap_or(u32::MAX)
}

fn agent_pending_mailbox_message_count(state: &AgentApartmentRuntimeState) -> u32 {
    u32::try_from(state.mailbox_queue.len()).unwrap_or(u32::MAX)
}

fn agent_allowlist_count(state: &AgentApartmentRuntimeState) -> u32 {
    u32::try_from(state.artifact_allowlist.len()).unwrap_or(u32::MAX)
}

fn agent_run_count(state: &AgentApartmentRuntimeState) -> u32 {
    u32::try_from(state.autonomy_run_history.len()).unwrap_or(u32::MAX)
}

fn agent_persistent_state_key_count(state: &AgentApartmentRuntimeState) -> u32 {
    u32::try_from(state.persistent_state.key_sizes.len()).unwrap_or(u32::MAX)
}

fn rollout_handle(service_name: &str, sequence: u64) -> String {
    format!("{service_name}:rollout:{sequence}")
}

fn derive_state_key_digest(service_name: &str, binding_name: &str, state_key: &str) -> Hash {
    Hash::new(Encode::encode(&(
        "soracloud.ciphertext.query.key_digest.v1",
        service_name,
        binding_name,
        state_key,
    )))
}

fn soracloud_action_label(action: SoracloudAction) -> &'static str {
    match action {
        SoracloudAction::Deploy => "deploy",
        SoracloudAction::Upgrade => "upgrade",
        SoracloudAction::Rollback => "rollback",
        SoracloudAction::ConfigMutation => "config_mutation",
        SoracloudAction::SecretMutation => "secret_mutation",
        SoracloudAction::StateMutation => "state_mutation",
        SoracloudAction::FheJobRun => "fhe_job_run",
        SoracloudAction::DecryptionRequest => "decryption_request",
        SoracloudAction::CiphertextQuery => "ciphertext_query",
        SoracloudAction::Rollout => "rollout",
    }
}

fn audit_event_leaf_hash(event: &ControlPlaneAuditEvent) -> Hash {
    Hash::new(Encode::encode(&(
        "soracloud.audit.leaf.v1",
        event.sequence,
        soracloud_action_label(event.action),
        (
            event.service_name.as_str(),
            event.from_version.as_deref(),
            event.to_version.as_str(),
            event.service_manifest_hash,
            event.container_manifest_hash,
        ),
        (
            (
                event.binding_name.as_deref(),
                event.state_key.as_deref(),
                event.config_name.as_deref(),
                event.secret_name.as_deref(),
                event.governance_tx_hash,
                event.rollout_handle.as_deref(),
            ),
            (
                event.policy_name.as_deref(),
                event.policy_snapshot_hash,
                event.jurisdiction_tag.as_deref(),
                event.consent_evidence_hash,
                event.break_glass,
                event.break_glass_reason.as_deref(),
                event.signed_by.as_str(),
            ),
        ),
    )))
}

fn audit_anchor_hash(audit_log: &[ControlPlaneAuditEvent], anchor_sequence: u64) -> Hash {
    let mut accumulator = Hash::new(Encode::encode(&"soracloud.audit.anchor.seed.v1"));
    for event in audit_log
        .iter()
        .filter(|event| event.sequence <= anchor_sequence)
    {
        let leaf_hash = audit_event_leaf_hash(event);
        accumulator = Hash::new(Encode::encode(&(
            "soracloud.audit.anchor.step.v1",
            accumulator,
            event.sequence,
            leaf_hash,
        )));
    }
    accumulator
}

fn build_ciphertext_inclusion_proof(
    audit_log: &[ControlPlaneAuditEvent],
    service_name: &str,
    binding_name: &str,
    state_key: &str,
    record: &CiphertextRuntimeRecord,
    anchor_sequence: u64,
    anchor_hash: Hash,
) -> CiphertextInclusionProofV1 {
    let maybe_event = audit_log.iter().find(|event| {
        event.sequence == record.last_update_sequence
            && event.service_name == service_name
            && event.binding_name.as_deref() == Some(binding_name)
            && event.state_key.as_deref() == Some(state_key)
    });
    let (leaf_hash, event_sequence) = if let Some(event) = maybe_event {
        (audit_event_leaf_hash(event), event.sequence)
    } else {
        (
            Hash::new(Encode::encode(&(
                "soracloud.audit.synthetic_leaf.v1",
                service_name,
                binding_name,
                state_key,
                record.payload_bytes,
                record.commitment,
                record.last_update_sequence,
                record.governance_tx_hash,
                soracloud_action_label(record.source_action),
            ))),
            record.last_update_sequence,
        )
    };
    CiphertextInclusionProofV1 {
        schema_version: CIPHERTEXT_QUERY_PROOF_VERSION_V1,
        proof_scheme: CIPHERTEXT_QUERY_PROOF_SCHEME_V1.to_string(),
        leaf_hash,
        anchor_hash,
        anchor_sequence,
        event_sequence,
    }
}

fn verify_bundle_signature(request: &SignedBundleRequest) -> Result<(), SoracloudError> {
    verify_provenance_signature(
        &request.provenance,
        encode_bundle_signature_payload(
            &request.bundle,
            &request.initial_service_configs,
            &request.initial_service_secrets,
        ),
        "bundle provenance signature verification failed",
    )
}

fn verify_app_infra_signature(request: &SignedAppInfraRequest) -> Result<(), SoracloudError> {
    request
        .manifest
        .validate()
        .map_err(|err| SoracloudError::bad_request(err.to_string()))?;
    verify_provenance_signature(
        &request.provenance,
        encoded_provenance_payload(
            encode_app_infra_provenance_payload(&request.manifest),
            "app infra",
        ),
        "app infra provenance signature verification failed",
    )
}

fn app_service_bundle_instruction(
    request: SignedBundleRequest,
    mode: MutationMode,
    app_signer: &PublicKey,
) -> Result<InstructionBox, SoracloudError> {
    if &request.provenance.signer != app_signer {
        return Err(SoracloudError::unauthorized(
            "app infra service bundle signer must match the app infra provenance signer",
        ));
    }
    verify_bundle_signature(&request)?;
    admit_scr_host_bundle(&request.bundle)?;
    Ok(match mode {
        MutationMode::Deploy => InstructionBox::from(isi::soracloud::DeploySoracloudService {
            bundle: request.bundle,
            initial_service_configs: request.initial_service_configs,
            initial_service_secrets: request.initial_service_secrets,
            provenance: request.provenance,
        }),
        MutationMode::Upgrade => InstructionBox::from(isi::soracloud::UpgradeSoracloudService {
            bundle: request.bundle,
            initial_service_configs: request.initial_service_configs,
            initial_service_secrets: request.initial_service_secrets,
            provenance: request.provenance,
        }),
    })
}

fn encode_bundle_signature_payload(
    bundle: &SoraDeploymentBundleV1,
    initial_service_configs: &BTreeMap<String, Json>,
    initial_service_secrets: &BTreeMap<String, SecretEnvelopeV1>,
) -> Result<Vec<u8>, SoracloudError> {
    encoded_provenance_payload(
        iroha_data_model::soracloud::encode_bundle_with_materials_provenance_payload(
            bundle,
            initial_service_configs,
            initial_service_secrets,
        ),
        "bundle",
    )
}

fn encoded_provenance_payload(
    payload: Result<Vec<u8>, norito::Error>,
    label: &str,
) -> Result<Vec<u8>, SoracloudError> {
    payload
        .map_err(|err| SoracloudError::internal(format!("failed to encode {label} payload: {err}")))
}

fn encode_rollback_signature_payload(payload: &RollbackPayload) -> Result<Vec<u8>, SoracloudError> {
    encoded_provenance_payload(
        encode_rollback_provenance_payload(
            payload.service_name.as_str(),
            payload.target_version.as_deref(),
        ),
        "rollback",
    )
}

fn encode_service_config_set_signature_payload(
    payload: &ServiceConfigSetRequest,
) -> Result<Vec<u8>, SoracloudError> {
    encoded_provenance_payload(
        encode_set_service_config_provenance_payload(
            payload.service_name.as_str(),
            payload.config_name.as_str(),
            &payload.value_json,
        ),
        "service config",
    )
}

fn encode_service_config_delete_signature_payload(
    payload: &ServiceConfigDeleteRequest,
) -> Result<Vec<u8>, SoracloudError> {
    encoded_provenance_payload(
        encode_delete_service_config_provenance_payload(
            payload.service_name.as_str(),
            payload.config_name.as_str(),
        ),
        "service config delete",
    )
}

fn encode_service_secret_set_signature_payload(
    payload: &ServiceSecretSetRequest,
) -> Result<Vec<u8>, SoracloudError> {
    encoded_provenance_payload(
        encode_set_service_secret_provenance_payload(
            payload.service_name.as_str(),
            payload.secret_name.as_str(),
            &payload.secret,
        ),
        "service secret",
    )
}

fn encode_service_secret_delete_signature_payload(
    payload: &ServiceSecretDeleteRequest,
) -> Result<Vec<u8>, SoracloudError> {
    encoded_provenance_payload(
        encode_delete_service_secret_provenance_payload(
            payload.service_name.as_str(),
            payload.secret_name.as_str(),
        ),
        "service secret delete",
    )
}

fn encode_state_mutation_signature_payload(
    payload: &StateMutationRequest,
) -> Result<Vec<u8>, SoracloudError> {
    let (value_size_bytes, payload_commitment) = state_mutation_payload_metadata(payload)?;
    encoded_provenance_payload(
        encode_state_mutation_provenance_payload(
            payload.service_name.as_str(),
            payload.binding_name.as_str(),
            payload.key.as_str(),
            state_mutation_operation_label(payload.operation),
            value_size_bytes,
            payload_commitment,
            payload.encryption,
            payload.governance_tx_hash,
            payload.fhe_input_admission_proof.clone(),
        ),
        "state mutation",
    )
}

fn decode_state_mutation_payload(
    payload: &StateMutationRequest,
) -> Result<Option<Vec<u8>>, SoracloudError> {
    match payload.operation {
        StateMutationOperation::Upsert => {
            let Some(payload_hex) = payload.value_payload_hex.as_deref() else {
                return Err(SoracloudError::bad_request(
                    "value_payload_hex is required for state upserts",
                ));
            };
            let bytes = hex::decode(payload_hex).map_err(|err| {
                SoracloudError::bad_request(format!("invalid value_payload_hex: {err}"))
            })?;
            if bytes.is_empty() {
                return Err(SoracloudError::bad_request(
                    "value_payload_hex must encode a non-empty payload",
                ));
            }
            let actual_size = u64::try_from(bytes.len())
                .map_err(|_| SoracloudError::bad_request("value_payload_hex is too large"))?;
            if let Some(declared_size) = payload.value_size_bytes
                && declared_size != actual_size
            {
                return Err(SoracloudError::bad_request(format!(
                    "value_size_bytes {declared_size} does not match value_payload_hex length {actual_size}",
                )));
            }
            Ok(Some(bytes))
        }
        StateMutationOperation::Delete => {
            if payload.value_size_bytes.is_some() || payload.value_payload_hex.is_some() {
                return Err(SoracloudError::bad_request(
                    "delete mutations must not include value_size_bytes or value_payload_hex",
                ));
            }
            Ok(None)
        }
    }
}

fn state_mutation_payload_metadata(
    payload: &StateMutationRequest,
) -> Result<(Option<u64>, Option<Hash>), SoracloudError> {
    Ok(match decode_state_mutation_payload(payload)? {
        Some(bytes) => (
            Some(
                u64::try_from(bytes.len())
                    .map_err(|_| SoracloudError::bad_request("value_payload_hex is too large"))?,
            ),
            Some(Hash::new(&bytes)),
        ),
        None => (None, None),
    })
}

fn state_mutation_operation_label(operation: StateMutationOperation) -> &'static str {
    match operation {
        StateMutationOperation::Upsert => "upsert",
        StateMutationOperation::Delete => "delete",
    }
}

fn verify_fhe_job_run_signature(request: &SignedFheJobRunRequest) -> Result<(), SoracloudError> {
    verify_provenance_signature(
        &request.provenance,
        encode_fhe_job_run_signature_payload(&request.payload),
        "fhe job run provenance signature verification failed",
    )
}

fn require_full_bootstrap_job_key<'a>(
    payload: &'a FheJobRunPayload,
    field: &'static str,
) -> Result<&'a BfvBootstrapKey, SoracloudError> {
    if payload.job.operation != FheJobOperationV1::Bootstrap || payload.job.bootstrap_count == 0 {
        return Err(SoracloudError::bad_request(format!(
            "invalid {field}: only accepted for full-bootstrap operations"
        )));
    }
    let bootstrap_key = payload
        .evaluation_keys
        .bootstrap_key
        .as_ref()
        .ok_or_else(|| {
            SoracloudError::bad_request(format!("invalid {field}: requires bootstrap key material"))
        })?;
    if bootstrap_key.mode != BfvBootstrapKeyMode::FullBootstrapV1 {
        return Err(SoracloudError::bad_request(format!(
            "invalid {field}: requires FullBootstrapV1 bootstrap key"
        )));
    }
    validate_full_bootstrap_single_count_for_torii(payload, field)?;
    Ok(bootstrap_key)
}

fn validate_full_bootstrap_single_count_for_torii(
    payload: &FheJobRunPayload,
    field: &'static str,
) -> Result<(), SoracloudError> {
    if payload.job.bootstrap_count != 1 {
        return Err(SoracloudError::bad_request(format!(
            "invalid {field}: full-bootstrap operations require bootstrap_count exactly 1"
        )));
    }
    Ok(())
}

fn require_full_bootstrap_job_material<'a>(
    payload: &'a FheJobRunPayload,
    field: &'static str,
) -> Result<&'a BfvFullBootstrapCircuitMaterialV1, SoracloudError> {
    let bootstrap_key = require_full_bootstrap_job_key(payload, field)?;
    bootstrap_key
        .full_bootstrap_material
        .as_ref()
        .ok_or_else(|| {
            SoracloudError::bad_request(format!(
                "invalid {field}: requires full-bootstrap material"
            ))
        })
}

fn u64_bit_width(value: u64) -> u16 {
    (u64::BITS - value.leading_zeros()) as u16
}

fn validate_registered_soracloud_bfv_descriptor_for_torii(
    param_set: &FheParamSetV1,
    params: &BfvParameters,
) -> Result<(), SoracloudError> {
    let expected_degree = u32::from(params.polynomial_degree);
    if param_set.polynomial_modulus_degree.get() != expected_degree {
        return Err(SoracloudError::bad_request(
            "invalid FHE parameter set: polynomial degree does not match the registered BFV profile",
        ));
    }

    if param_set.slot_count.get() != expected_degree {
        return Err(SoracloudError::bad_request(
            "invalid FHE parameter set: slot count does not match the registered BFV profile",
        ));
    }

    let plaintext_bits = u64_bit_width(params.plaintext_modulus);
    if param_set.plaintext_modulus_bits.get() != plaintext_bits {
        return Err(SoracloudError::bad_request(
            "invalid FHE parameter set: plaintext modulus bits do not match the registered BFV profile",
        ));
    }

    let ciphertext_bits = u64_bit_width(params.ciphertext_modulus);
    let largest_declared_limb = param_set
        .ciphertext_modulus_bits
        .first()
        .ok_or_else(|| {
            SoracloudError::bad_request(
                "invalid FHE parameter set: ciphertext modulus bits must declare at least one limb",
            )
        })?
        .get();
    if largest_declared_limb > ciphertext_bits {
        return Err(SoracloudError::bad_request(
            "invalid FHE parameter set: ciphertext modulus bits exceed the registered BFV profile",
        ));
    }
    let declared_chain_bits = param_set
        .ciphertext_modulus_bits
        .iter()
        .map(|bits| u32::from(bits.get()))
        .sum::<u32>();
    if declared_chain_bits < u32::from(ciphertext_bits) {
        return Err(SoracloudError::bad_request(
            "invalid FHE parameter set: ciphertext modulus chain under-declares the registered BFV profile",
        ));
    }

    let rns_modulus_chain_digest =
        registered_bfv_rns_modulus_chain_digest(params).map_err(|err| {
            SoracloudError::bad_request(format!(
                "invalid FHE parameter set: failed to digest BFV RNS chain: {err}"
            ))
        })?;
    if param_set.rns_modulus_chain_digest != rns_modulus_chain_digest {
        return Err(SoracloudError::bad_request(
            "invalid FHE parameter set: RNS modulus-chain digest does not match the registered BFV profile",
        ));
    }

    let key_switch_decomposition_chain_digest =
        registered_bfv_key_switch_decomposition_chain_digest(params).map_err(|err| {
            SoracloudError::bad_request(format!(
                "invalid FHE parameter set: failed to digest BFV key-switch decomposition chain: {err}"
            ))
        })?;
    if param_set.key_switch_decomposition_chain_digest != key_switch_decomposition_chain_digest {
        return Err(SoracloudError::bad_request(
            "invalid FHE parameter set: key-switch decomposition-chain digest does not match the registered BFV profile",
        ));
    }

    Ok(())
}

fn registered_soracloud_bfv_parameters_for_torii(
    param_set: &FheParamSetV1,
) -> Result<BfvParameters, SoracloudError> {
    param_set
        .validate()
        .map_err(|err| SoracloudError::bad_request(format!("invalid FHE parameter set: {err}")))?;
    if param_set.scheme != FheSchemeV1::Bfv {
        return Err(SoracloudError::bad_request(
            "invalid FHE parameter set: Soracloud FHE jobs currently require the registered BFV parameter profile",
        ));
    }

    let params = ram_lfe_bfv_parameters_v1();
    validate_registered_bfv_parameters(&params).map_err(|err| {
        SoracloudError::bad_request(format!("invalid registered BFV parameters: {err}"))
    })?;
    let parameter_digest = registered_bfv_parameter_digest(&params).map_err(|err| {
        SoracloudError::bad_request(format!(
            "invalid FHE parameter set: failed to digest BFV parameters: {err}"
        ))
    })?;
    if param_set.parameter_digest != parameter_digest {
        return Err(SoracloudError::bad_request(
            "invalid FHE parameter set: digest does not match the registered BFV profile",
        ));
    }
    validate_registered_soracloud_bfv_descriptor_for_torii(param_set, &params)?;
    Ok(params)
}

fn validate_fhe_job_run_evaluation_material_for_torii(
    params: &BfvParameters,
    payload: &FheJobRunPayload,
) -> Result<(), SoracloudError> {
    payload.evaluation_keys.validate(params).map_err(|err| {
        SoracloudError::bad_request(format!("invalid BFV evaluation keys: {err}"))
    })?;
    let evaluation_key_digest = payload.evaluation_keys.digest(params).map_err(|err| {
        SoracloudError::bad_request(format!("invalid BFV evaluation keys: {err}"))
    })?;
    if evaluation_key_digest != payload.policy.evaluation_key_digest {
        return Err(SoracloudError::bad_request(
            "invalid FHE execution policy: evaluation-key digest does not match signed evaluation keys",
        ));
    }

    let refresh_transcript_digest = payload
        .evaluation_key_refresh_transcript
        .digest_for_evaluation_keys_with_mode(
            params,
            &payload.evaluation_keys,
            payload.policy.refresh_transcript_mode,
        )
        .map_err(|err| {
            SoracloudError::bad_request(format!(
                "invalid FHE evaluation-key refresh transcript: {err}"
            ))
        })?;
    if refresh_transcript_digest != payload.policy.evaluation_key_refresh_transcript_digest {
        return Err(SoracloudError::bad_request(
            "invalid FHE execution policy: evaluation-key refresh transcript digest does not match signed transcript",
        ));
    }

    let actual_public_key_statement = payload
        .evaluation_key_refresh_transcript
        .public_key_proof_statement_digest_with_mode(params, payload.policy.refresh_transcript_mode)
        .map_err(|err| {
            SoracloudError::bad_request(format!("invalid FHE execution policy: {err}"))
        })?;
    let Some(expected_public_key_statement) = payload.policy.public_key_proof_statement_digest
    else {
        return Err(SoracloudError::bad_request(
            "invalid FHE execution policy: public-key proof statement digest is required",
        ));
    };
    if actual_public_key_statement != expected_public_key_statement {
        return Err(SoracloudError::bad_request(
            "invalid FHE execution policy: public-key proof statement digest does not match signed evaluation material",
        ));
    }

    let actual_full_bootstrap_statement = payload
        .evaluation_key_refresh_transcript
        .full_bootstrap_material_proof_statement_digest_for_evaluation_keys(
            params,
            &payload.evaluation_keys,
        )
        .map_err(|err| {
            SoracloudError::bad_request(format!("invalid FHE execution policy: {err}"))
        })?;
    match actual_full_bootstrap_statement {
        Some(actual_full_bootstrap_statement) => {
            let Some(expected_full_bootstrap_statement) = payload
                .policy
                .full_bootstrap_material_proof_statement_digest
            else {
                return Err(SoracloudError::bad_request(
                    "invalid FHE execution policy: full-bootstrap policy must bind full-bootstrap material proof statement digest",
                ));
            };
            if payload
                .policy
                .bootstrap_key_zero_refresh_proof_statement_digest
                .is_some()
            {
                return Err(SoracloudError::bad_request(
                    "invalid FHE execution policy: full-bootstrap policy must not bind bootstrap-key zero-refresh proof statement digest",
                ));
            }
            if actual_full_bootstrap_statement != expected_full_bootstrap_statement {
                return Err(SoracloudError::bad_request(
                    "invalid FHE execution policy: full-bootstrap material proof statement digest does not match signed evaluation material",
                ));
            }
        }
        None => {
            if payload
                .policy
                .full_bootstrap_material_proof_statement_digest
                .is_some()
            {
                return Err(SoracloudError::bad_request(
                    "invalid FHE execution policy: full-bootstrap material proof statement digest requires full-bootstrap key material",
                ));
            }
            if let Some(expected) = payload
                .policy
                .bootstrap_key_zero_refresh_proof_statement_digest
            {
                let actual = payload
                    .evaluation_key_refresh_transcript
                    .bootstrap_key_zero_refresh_proof_statement_digest_for_evaluation_keys_with_mode(
                        params,
                        &payload.evaluation_keys,
                        payload.policy.refresh_transcript_mode,
                    )
                    .map_err(|err| {
                        SoracloudError::bad_request(format!(
                            "invalid FHE execution policy: {err}"
                        ))
                    })?
                    .ok_or_else(|| {
                        SoracloudError::bad_request(
                            "invalid FHE execution policy: bootstrap-key proof statement digest requires bootstrap key material",
                        )
                    })?;
                if actual != expected {
                    return Err(SoracloudError::bad_request(
                        "invalid FHE execution policy: bootstrap-key proof statement digest does not match signed evaluation material",
                    ));
                }
            }
        }
    }

    Ok(())
}

fn validate_fhe_job_run_required_proofs_for_torii(
    payload: &FheJobRunPayload,
) -> Result<(), SoracloudError> {
    let public_key_expected = payload
        .policy
        .public_key_proof_statement_digest
        .ok_or_else(|| {
            SoracloudError::bad_request(
                "invalid public_key_proof: requires public-key proof statement digest",
            )
        })?;
    if let Some(proof) = payload.public_key_proof.as_ref() {
        if proof.statement_hash != public_key_expected {
            return Err(SoracloudError::bad_request(
                "invalid public_key_proof: statement hash mismatch",
            ));
        }
    }

    let bootstrap_expected = payload
        .policy
        .bootstrap_key_zero_refresh_proof_statement_digest;
    let requires_bootstrap_proof = payload.job.bootstrap_count > 0 && bootstrap_expected.is_some();
    match (
        requires_bootstrap_proof,
        bootstrap_expected,
        payload.bootstrap_key_zero_refresh_proof.as_ref(),
    ) {
        (false, _, Some(_)) => {
            return Err(SoracloudError::bad_request(
                "invalid bootstrap_key_zero_refresh_proof: only accepted for bootstrap operations",
            ));
        }
        (true, Some(expected), Some(proof)) => {
            if proof.statement_hash != expected {
                return Err(SoracloudError::bad_request(
                    "invalid bootstrap_key_zero_refresh_proof: statement hash mismatch",
                ));
            }
        }
        (true, Some(_), None) => {
            return Err(SoracloudError::bad_request(
                "invalid bootstrap_key_zero_refresh_proof: requires bootstrap-key proof",
            ));
        }
        (true, None, _) => {
            return Err(SoracloudError::bad_request(
                "invalid bootstrap_key_zero_refresh_proof: requires bootstrap-key proof statement digest",
            ));
        }
        (false, _, None) => {}
    }

    let full_bootstrap_expected = payload
        .policy
        .full_bootstrap_material_proof_statement_digest;
    let requires_full_bootstrap_proof =
        payload.job.bootstrap_count > 0 && full_bootstrap_expected.is_some();
    match (
        requires_full_bootstrap_proof,
        full_bootstrap_expected,
        payload.full_bootstrap_material_proof.as_ref(),
    ) {
        (false, _, Some(_)) => {
            return Err(SoracloudError::bad_request(
                "invalid full_bootstrap_material_proof: only accepted for full-bootstrap operations",
            ));
        }
        (true, Some(expected), Some(proof)) => {
            if proof.statement_hash != expected {
                return Err(SoracloudError::bad_request(
                    "invalid full_bootstrap_material_proof: statement hash mismatch",
                ));
            }
        }
        (true, Some(_), None) => {
            return Err(SoracloudError::bad_request(
                "invalid full_bootstrap_material_proof: requires full-bootstrap material proof",
            ));
        }
        (true, None, _) => {
            return Err(SoracloudError::bad_request(
                "invalid full_bootstrap_material_proof: requires full-bootstrap material proof statement digest",
            ));
        }
        (false, _, None) => {}
    }

    if payload.public_key_proof.is_none() {
        return Err(SoracloudError::bad_request(
            "invalid public_key_proof: requires public-key proof",
        ));
    }

    Ok(())
}

fn validate_full_bootstrap_material_proof_profile_for_torii(
    params: &BfvParameters,
    payload: &FheJobRunPayload,
    expected_public_input_schema_digest: &Hash,
) -> Result<(), SoracloudError> {
    let Some(proof) = payload.full_bootstrap_material_proof.as_ref() else {
        return Ok(());
    };
    let Some(material) = payload
        .evaluation_keys
        .bootstrap_key
        .as_ref()
        .filter(|bootstrap_key| bootstrap_key.mode == BfvBootstrapKeyMode::FullBootstrapV1)
        .and_then(|bootstrap_key| bootstrap_key.full_bootstrap_material.as_ref())
    else {
        return Ok(());
    };
    let vk_commitment = proof
        .proof
        .vk_commitment
        .map(Hash::prehashed)
        .ok_or_else(|| {
            SoracloudError::bad_request(
                "invalid full_bootstrap_material_proof: requires vk_commitment",
            )
        })?;
    validate_bfv_full_bootstrap_material_proof_profile_v1(
        params,
        material,
        expected_public_input_schema_digest,
        Some(&vk_commitment),
    )
    .map_err(|err| {
        SoracloudError::bad_request(format!("invalid full_bootstrap_material_proof: {err}"))
    })
}

fn validate_full_bootstrap_release_audit_for_torii(
    params: &BfvParameters,
    payload: &FheJobRunPayload,
    material: &BfvFullBootstrapCircuitMaterialV1,
    artifacts: &BfvFullBootstrapCircuitArtifactBundleV1,
) -> Result<(), SoracloudError> {
    let package = payload
        .policy
        .full_bootstrap_release_audit_package
        .as_ref()
        .ok_or_else(|| {
            SoracloudError::bad_request(
                "invalid FHE execution policy: full-bootstrap execution requires release audit package",
            )
        })?;
    let expected_package_digest = payload
        .policy
        .full_bootstrap_release_audit_package_digest
        .ok_or_else(|| {
            SoracloudError::bad_request(
                "invalid FHE execution policy: full-bootstrap execution requires release audit package digest",
            )
        })?;
    let trusted_reviewer_id = payload
        .policy
        .full_bootstrap_release_audit_trusted_reviewer_id
        .as_deref()
        .ok_or_else(|| {
            SoracloudError::bad_request(
                "invalid FHE execution policy: full-bootstrap execution requires trusted release audit reviewer id",
            )
        })?;
    let trusted_reviewer_public_key = payload
        .policy
        .full_bootstrap_release_audit_trusted_reviewer_public_key
        .as_ref()
        .ok_or_else(|| {
            SoracloudError::bad_request(
                "invalid FHE execution policy: full-bootstrap execution requires trusted release audit reviewer public key",
            )
        })?;
    admit_bfv_full_bootstrap_release_audit_package_v1(
        params,
        material,
        artifacts,
        package,
        expected_package_digest,
        trusted_reviewer_id,
        trusted_reviewer_public_key,
    )
    .map_err(|err| {
        SoracloudError::bad_request(format!(
            "invalid FHE execution policy: full-bootstrap release audit package failed validation: {err}"
        ))
    })
    .map(|_| ())
}

fn requires_full_bootstrap_execution_material_for_torii(payload: &FheJobRunPayload) -> bool {
    if payload.job.operation != FheJobOperationV1::Bootstrap || payload.job.bootstrap_count == 0 {
        return false;
    }
    payload
        .evaluation_keys
        .bootstrap_key
        .as_ref()
        .is_some_and(|bootstrap_key| bootstrap_key.mode == BfvBootstrapKeyMode::FullBootstrapV1)
}

fn validate_fhe_job_run_proof_attachments(
    payload: &FheJobRunPayload,
) -> Result<(), SoracloudError> {
    payload
        .policy
        .validate_for_param_set(&payload.param_set)
        .map_err(|err| {
            SoracloudError::bad_request(format!("invalid FHE execution policy: {err}"))
        })?;
    payload
        .job
        .validate_for_execution(&payload.policy, &payload.param_set)
        .map_err(|err| SoracloudError::bad_request(format!("invalid FHE job spec: {err}")))?;
    let registered_bfv_params = registered_soracloud_bfv_parameters_for_torii(&payload.param_set)?;
    validate_fhe_job_run_evaluation_material_for_torii(&registered_bfv_params, payload)?;
    if requires_full_bootstrap_execution_material_for_torii(payload) {
        validate_full_bootstrap_single_count_for_torii(payload, "FHE job spec")?;
    }
    validate_fhe_job_run_required_proofs_for_torii(payload)?;
    if let Some(proof) = &payload.public_key_proof {
        proof.validate().map_err(|err| {
            SoracloudError::bad_request(format!("invalid public_key_proof: {err}"))
        })?;
    }
    if let Some(proof) = &payload.bootstrap_key_zero_refresh_proof {
        proof.validate().map_err(|err| {
            SoracloudError::bad_request(format!("invalid bootstrap_key_zero_refresh_proof: {err}"))
        })?;
    }
    if let Some(proof) = &payload.full_bootstrap_material_proof {
        require_full_bootstrap_job_material(payload, "full_bootstrap_material_proof")?;
        proof.validate().map_err(|err| {
            SoracloudError::bad_request(format!("invalid full_bootstrap_material_proof: {err}"))
        })?;
    }
    let requires_full_bootstrap_execution_material =
        requires_full_bootstrap_execution_material_for_torii(payload);
    if requires_full_bootstrap_execution_material
        && payload.full_bootstrap_circuit_artifacts.is_none()
        && payload.full_bootstrap_execution_proofs.is_empty()
    {
        return Err(SoracloudError::bad_request(
            "invalid full_bootstrap_circuit_artifacts: requires full-bootstrap circuit artifacts",
        ));
    }
    if !payload.full_bootstrap_execution_proofs.is_empty() {
        require_full_bootstrap_job_material(payload, "full_bootstrap_execution_proofs")?;
        if payload.full_bootstrap_circuit_artifacts.is_none() {
            return Err(SoracloudError::bad_request(
                "invalid full_bootstrap_execution_proofs: requires full_bootstrap_circuit_artifacts",
            ));
        }
        let max_execution_proofs =
            usize::try_from(payload.param_set.slot_count.get()).map_err(|_| {
                SoracloudError::bad_request(
                    "invalid full_bootstrap_execution_proofs: parameter-set slot count exceeds platform capacity",
                )
            })?;
        if payload.full_bootstrap_execution_proofs.len() > max_execution_proofs {
            return Err(SoracloudError::bad_request(
                "invalid full_bootstrap_execution_proofs: proof count exceeds parameter-set slot count",
            ));
        }
    }
    for (index, proof) in payload.full_bootstrap_execution_proofs.iter().enumerate() {
        proof.validate().map_err(|err| {
            SoracloudError::bad_request(format!(
                "invalid full_bootstrap_execution_proofs[{index}]: {err}"
            ))
        })?;
    }
    if let Some(artifacts) = &payload.full_bootstrap_circuit_artifacts {
        let material =
            require_full_bootstrap_job_material(payload, "full_bootstrap_circuit_artifacts")?;
        validate_bfv_full_bootstrap_circuit_artifact_bundle_v1(
            &registered_bfv_params,
            material,
            artifacts,
        )
        .map_err(|err| {
            SoracloudError::bad_request(format!("invalid full_bootstrap_circuit_artifacts: {err}"))
        })?;
        let expected_public_input_schema_digest = Hash::new(&artifacts.proof_public_input_schema);
        validate_full_bootstrap_material_proof_profile_for_torii(
            &registered_bfv_params,
            payload,
            &expected_public_input_schema_digest,
        )?;
        if requires_full_bootstrap_execution_material {
            validate_full_bootstrap_release_audit_for_torii(
                &registered_bfv_params,
                payload,
                material,
                artifacts,
            )?;
        }
    }
    if requires_full_bootstrap_execution_material
        && payload.full_bootstrap_execution_proofs.is_empty()
    {
        return Err(SoracloudError::bad_request(
            "invalid full_bootstrap_execution_proofs: requires at least one full-bootstrap execution proof",
        ));
    }
    Ok(())
}

fn verify_uploaded_model_register_signature(
    request: &SignedUploadedModelRegisterRequest,
) -> Result<(), SoracloudError> {
    if request.bundle_provenance.signer != request.finalize_provenance.signer {
        return Err(SoracloudError::unauthorized(
            "uploaded model register bundle and finalize provenance signers must match",
        ));
    }
    verify_provenance_signature(
        &request.bundle_provenance,
        encode_uploaded_model_register_bundle_signature_payload(&request.payload),
        "uploaded model register bundle provenance signature verification failed",
    )?;
    verify_provenance_signature(
        &request.finalize_provenance,
        encode_uploaded_model_register_finalize_signature_payload(&request.payload),
        "uploaded model register finalize provenance signature verification failed",
    )
}

fn verify_ciphertext_query_signature(
    request: &SignedCiphertextQueryRequest,
) -> Result<(), SoracloudError> {
    verify_provenance_signature(
        &request.provenance,
        encode_ciphertext_query_signature_payload(&request.query),
        "ciphertext query provenance signature verification failed",
    )
}

fn verify_hf_deploy_signature(request: &SignedHfDeployRequest) -> Result<(), SoracloudError> {
    verify_provenance_signature(
        &request.provenance,
        encode_hf_deploy_signature_payload(&request.payload),
        "hf deploy provenance signature verification failed",
    )
}

fn verify_hf_lease_renew_signature(
    request: &SignedHfLeaseRenewRequest,
) -> Result<(), SoracloudError> {
    verify_provenance_signature(
        &request.provenance,
        encode_hf_lease_renew_signature_payload(&request.payload),
        "hf shared-lease renew provenance signature verification failed",
    )
}

fn encode_rollout_signature_payload(
    payload: &RolloutAdvancePayload,
) -> Result<Vec<u8>, SoracloudError> {
    encoded_provenance_payload(
        encode_rollout_provenance_payload(
            payload.service_name.as_str(),
            payload.rollout_handle.as_str(),
            payload.healthy,
            payload.promote_to_percent,
            payload.governance_tx_hash.clone(),
        ),
        "rollout",
    )
}

fn encode_fhe_job_run_signature_payload(
    payload: &FheJobRunPayload,
) -> Result<Vec<u8>, SoracloudError> {
    encoded_provenance_payload(
        encode_fhe_job_run_provenance_payload(
            payload.service_name.as_str(),
            payload.binding_name.as_str(),
            payload.job.clone(),
            payload.policy.clone(),
            payload.param_set.clone(),
            payload.evaluation_keys.clone(),
            payload.evaluation_key_refresh_transcript.clone(),
            payload.public_key_proof.clone(),
            payload.bootstrap_key_zero_refresh_proof.clone(),
            payload.full_bootstrap_material_proof.clone(),
            payload.full_bootstrap_circuit_artifacts.clone(),
            payload.full_bootstrap_execution_proofs.clone(),
            payload.governance_tx_hash.clone(),
        ),
        "fhe job",
    )
}

fn encode_training_job_start_signature_payload(
    payload: &TrainingJobStartPayload,
) -> Result<Vec<u8>, SoracloudError> {
    encoded_provenance_payload(
        encode_training_job_start_provenance_payload(
            payload.service_name.as_str(),
            payload.model_name.as_str(),
            payload.job_id.as_str(),
            payload.worker_group_size,
            payload.target_steps,
            payload.checkpoint_interval_steps,
            payload.max_retries,
            payload.step_compute_units,
            payload.compute_budget_units,
            payload.storage_budget_bytes,
        ),
        "training start",
    )
}

fn encode_training_job_checkpoint_signature_payload(
    payload: &TrainingJobCheckpointPayload,
) -> Result<Vec<u8>, SoracloudError> {
    encoded_provenance_payload(
        encode_training_job_checkpoint_provenance_payload(
            payload.service_name.as_str(),
            payload.job_id.as_str(),
            payload.completed_step,
            payload.checkpoint_size_bytes,
            payload.metrics_hash.clone(),
        ),
        "training checkpoint",
    )
}

fn encode_training_job_retry_signature_payload(
    payload: &TrainingJobRetryPayload,
) -> Result<Vec<u8>, SoracloudError> {
    encoded_provenance_payload(
        encode_training_job_retry_provenance_payload(
            payload.service_name.as_str(),
            payload.job_id.as_str(),
            payload.reason.as_str(),
        ),
        "training retry",
    )
}

fn encode_model_weight_register_signature_payload(
    payload: &ModelWeightRegisterPayload,
) -> Result<Vec<u8>, SoracloudError> {
    encoded_provenance_payload(
        encode_model_weight_register_provenance_payload(
            payload.service_name.as_str(),
            payload.model_name.as_str(),
            payload.weight_version.as_str(),
            payload.training_job_id.as_str(),
            payload.parent_version.as_deref(),
            payload.weight_artifact_hash.clone(),
            payload.dataset_ref.as_str(),
            payload.training_config_hash.clone(),
            payload.reproducibility_hash.clone(),
            payload.provenance_attestation_hash.clone(),
        ),
        "model weight register",
    )
}

fn encode_model_weight_promote_signature_payload(
    payload: &ModelWeightPromotePayload,
) -> Result<Vec<u8>, SoracloudError> {
    encoded_provenance_payload(
        encode_model_weight_promote_provenance_payload(
            payload.service_name.as_str(),
            payload.model_name.as_str(),
            payload.weight_version.as_str(),
            payload.gate_approved,
            payload.gate_report_hash.clone(),
        ),
        "model weight promote",
    )
}

fn encode_model_weight_rollback_signature_payload(
    payload: &ModelWeightRollbackPayload,
) -> Result<Vec<u8>, SoracloudError> {
    encoded_provenance_payload(
        encode_model_weight_rollback_provenance_payload(
            payload.service_name.as_str(),
            payload.model_name.as_str(),
            payload.target_version.as_str(),
            payload.reason.as_str(),
        ),
        "model weight rollback",
    )
}

fn encode_model_artifact_register_signature_payload(
    payload: &ModelArtifactRegisterPayload,
) -> Result<Vec<u8>, SoracloudError> {
    encoded_provenance_payload(
        encode_model_artifact_register_provenance_payload(
            payload.service_name.as_str(),
            payload.model_name.as_str(),
            payload.training_job_id.as_str(),
            payload.weight_artifact_hash.clone(),
            payload.dataset_ref.as_str(),
            payload.training_config_hash.clone(),
            payload.reproducibility_hash.clone(),
            payload.provenance_attestation_hash.clone(),
        ),
        "model artifact register",
    )
}

fn encode_uploaded_model_register_bundle_signature_payload(
    payload: &UploadedModelRegisterPayload,
) -> Result<Vec<u8>, SoracloudError> {
    encoded_provenance_payload(
        encode_uploaded_model_bundle_register_provenance_payload(payload.bundle.clone()),
        "uploaded model register bundle",
    )
}

fn encode_uploaded_model_register_finalize_signature_payload(
    payload: &UploadedModelRegisterPayload,
) -> Result<Vec<u8>, SoracloudError> {
    encoded_provenance_payload(
        encode_uploaded_model_finalize_provenance_payload(
            payload.bundle.service_name.as_ref(),
            payload.model_name.as_str(),
            payload.bundle.model_id.as_str(),
            payload.artifact_id.as_str(),
            payload.bundle.weight_version.as_str(),
            payload.bundle.bundle_root,
            payload.weight_artifact_hash,
            payload.dataset_ref.as_str(),
            payload.training_config_hash,
            payload.reproducibility_hash,
            payload.provenance_attestation_hash,
        ),
        "uploaded model register finalize",
    )
}

fn encode_decryption_request_signature_payload(
    payload: &DecryptionRequestPayload,
) -> Result<Vec<u8>, SoracloudError> {
    encoded_provenance_payload(
        encode_decryption_request_provenance_payload(
            payload.service_name.as_str(),
            payload.policy.clone(),
            payload.request.clone(),
        ),
        "decryption request",
    )
}

fn encode_ciphertext_query_signature_payload(
    payload: &CiphertextQuerySpecV1,
) -> Result<Vec<u8>, SoracloudError> {
    encoded_provenance_payload(
        encode_ciphertext_query_provenance_payload(payload),
        "ciphertext query",
    )
}

fn encode_agent_deploy_signature_payload(
    payload: &AgentDeployPayload,
) -> Result<Vec<u8>, SoracloudError> {
    encoded_provenance_payload(
        encode_agent_deploy_provenance_payload(
            payload.manifest.clone(),
            payload.lease_ticks,
            payload.autonomy_budget_units,
        ),
        "agent deploy",
    )
}

fn encode_agent_lease_renew_signature_payload(
    payload: &AgentLeaseRenewPayload,
) -> Result<Vec<u8>, SoracloudError> {
    encoded_provenance_payload(
        encode_agent_lease_renew_provenance_payload(
            payload.apartment_name.as_str(),
            payload.lease_ticks,
        ),
        "agent lease renew",
    )
}

fn encode_agent_restart_signature_payload(
    payload: &AgentRestartPayload,
) -> Result<Vec<u8>, SoracloudError> {
    encoded_provenance_payload(
        encode_agent_restart_provenance_payload(
            payload.apartment_name.as_str(),
            payload.reason.as_str(),
        ),
        "agent restart",
    )
}

fn encode_agent_policy_revoke_signature_payload(
    payload: &AgentPolicyRevokePayload,
) -> Result<Vec<u8>, SoracloudError> {
    encoded_provenance_payload(
        encode_agent_policy_revoke_provenance_payload(
            payload.apartment_name.as_str(),
            payload.capability.as_str(),
            payload.reason.as_deref(),
        ),
        "agent policy revoke",
    )
}

fn encode_agent_wallet_spend_signature_payload(
    payload: &AgentWalletSpendPayload,
) -> Result<Vec<u8>, SoracloudError> {
    encoded_provenance_payload(
        encode_agent_wallet_spend_provenance_payload(
            payload.apartment_name.as_str(),
            payload.asset_definition.as_str(),
            &payload.amount,
        ),
        "agent wallet spend",
    )
}

fn encode_agent_wallet_approve_signature_payload(
    payload: &AgentWalletApprovePayload,
) -> Result<Vec<u8>, SoracloudError> {
    encoded_provenance_payload(
        encode_agent_wallet_approve_provenance_payload(
            payload.apartment_name.as_str(),
            payload.request_id.as_str(),
        ),
        "agent wallet approve",
    )
}

fn encode_agent_message_send_signature_payload(
    payload: &AgentMessageSendPayload,
) -> Result<Vec<u8>, SoracloudError> {
    encoded_provenance_payload(
        encode_agent_message_send_provenance_payload(
            payload.from_apartment.as_str(),
            payload.to_apartment.as_str(),
            payload.channel.as_str(),
            payload.payload.as_str(),
        ),
        "agent message send",
    )
}

fn encode_agent_message_ack_signature_payload(
    payload: &AgentMessageAckPayload,
) -> Result<Vec<u8>, SoracloudError> {
    encoded_provenance_payload(
        encode_agent_message_ack_provenance_payload(
            payload.apartment_name.as_str(),
            payload.message_id.as_str(),
        ),
        "agent message ack",
    )
}

fn encode_agent_artifact_allow_signature_payload(
    payload: &AgentArtifactAllowPayload,
) -> Result<Vec<u8>, SoracloudError> {
    encoded_provenance_payload(
        encode_agent_artifact_allow_provenance_payload(
            payload.apartment_name.as_str(),
            payload.artifact_hash.as_str(),
            payload.provenance_hash.as_deref(),
        ),
        "agent artifact allow",
    )
}

fn encode_agent_autonomy_run_signature_payload(
    payload: &AgentAutonomyRunPayload,
) -> Result<Vec<u8>, SoracloudError> {
    encoded_provenance_payload(
        encode_agent_autonomy_run_provenance_payload(
            payload.apartment_name.as_str(),
            payload.artifact_hash.as_str(),
            payload.provenance_hash.as_deref(),
            payload.budget_units,
            payload.run_label.as_str(),
            payload.workflow_input_json.as_deref(),
        ),
        "agent autonomy run",
    )
}

fn encode_hf_deploy_signature_payload(
    payload: &HfDeployPayload,
) -> Result<Vec<u8>, SoracloudError> {
    let repo_id = parse_hf_repo_id(&payload.repo_id)?;
    let resolved_revision = parse_hf_resolved_revision(payload.revision.as_deref())?;
    let model_name = parse_hf_model_name(&payload.model_name)?;
    let service_name = parse_service_name(&payload.service_name)?.to_string();
    let apartment_name = payload
        .apartment_name
        .as_deref()
        .map(parse_agent_apartment_name)
        .transpose()?;
    if payload.lease_term_ms == 0 {
        return Err(SoracloudError::bad_request(
            "lease_term_ms must be greater than zero",
        ));
    }
    if payload.base_fee.is_zero() {
        return Err(SoracloudError::bad_request(
            "base_fee must be greater than zero",
        ));
    }
    encoded_provenance_payload(
        encode_hf_shared_lease_join_provenance_payload(
            &repo_id,
            &resolved_revision,
            &model_name,
            &service_name,
            apartment_name.as_deref(),
            payload.storage_class,
            payload.lease_term_ms,
            &payload.lease_asset_definition_id,
            &payload.base_fee,
        ),
        "hf deploy",
    )
}

fn encode_hf_lease_leave_signature_payload(
    payload: &HfLeaseLeavePayload,
) -> Result<Vec<u8>, SoracloudError> {
    let repo_id = parse_hf_repo_id(&payload.repo_id)?;
    let resolved_revision = parse_hf_resolved_revision(payload.revision.as_deref())?;
    let service_name = payload
        .service_name
        .as_deref()
        .map(|value| parse_service_name(value).map(|name| name.to_string()))
        .transpose()?;
    let apartment_name = payload
        .apartment_name
        .as_deref()
        .map(parse_agent_apartment_name)
        .transpose()?;
    if payload.lease_term_ms == 0 {
        return Err(SoracloudError::bad_request(
            "lease_term_ms must be greater than zero",
        ));
    }
    encoded_provenance_payload(
        encode_hf_shared_lease_leave_provenance_payload(
            &repo_id,
            &resolved_revision,
            payload.storage_class,
            payload.lease_term_ms,
            service_name.as_deref(),
            apartment_name.as_deref(),
        ),
        "hf shared-lease leave",
    )
}

fn encode_hf_lease_renew_signature_payload(
    payload: &HfLeaseRenewPayload,
) -> Result<Vec<u8>, SoracloudError> {
    let repo_id = parse_hf_repo_id(&payload.repo_id)?;
    let resolved_revision = parse_hf_resolved_revision(payload.revision.as_deref())?;
    let model_name = parse_hf_model_name(&payload.model_name)?;
    let service_name = parse_service_name(&payload.service_name)?.to_string();
    let apartment_name = payload
        .apartment_name
        .as_deref()
        .map(parse_agent_apartment_name)
        .transpose()?;
    if payload.lease_term_ms == 0 {
        return Err(SoracloudError::bad_request(
            "lease_term_ms must be greater than zero",
        ));
    }
    if payload.base_fee.is_zero() {
        return Err(SoracloudError::bad_request(
            "base_fee must be greater than zero",
        ));
    }
    encoded_provenance_payload(
        encode_hf_shared_lease_renew_provenance_payload(
            &repo_id,
            &resolved_revision,
            &model_name,
            &service_name,
            apartment_name.as_deref(),
            payload.storage_class,
            payload.lease_term_ms,
            &payload.lease_asset_definition_id,
            &payload.base_fee,
        ),
        "hf shared-lease renew",
    )
}

fn encode_model_host_advertise_signature_payload(
    payload: &ModelHostAdvertisePayload,
) -> Result<Vec<u8>, SoracloudError> {
    payload
        .capability
        .validate()
        .map_err(|err| SoracloudError::bad_request(err.to_string()))?;
    encoded_provenance_payload(
        encode_model_host_advertise_provenance_payload(&payload.capability),
        "model host advertise",
    )
}

fn encode_model_host_heartbeat_signature_payload(
    payload: &ModelHostHeartbeatPayload,
) -> Result<Vec<u8>, SoracloudError> {
    if payload.heartbeat_expires_at_ms == 0 {
        return Err(SoracloudError::bad_request(
            "heartbeat_expires_at_ms must be greater than zero",
        ));
    }
    encoded_provenance_payload(
        encode_model_host_heartbeat_provenance_payload(
            &payload.validator_account_id,
            payload.heartbeat_expires_at_ms,
        ),
        "model host heartbeat",
    )
}

fn encode_model_host_withdraw_signature_payload(
    payload: &ModelHostWithdrawPayload,
) -> Result<Vec<u8>, SoracloudError> {
    encoded_provenance_payload(
        encode_model_host_withdraw_provenance_payload(&payload.validator_account_id),
        "model host withdraw",
    )
}

#[derive(Clone)]
struct SoracloudMutationSigner {
    authority: AccountId,
    request_signer: PublicKey,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
struct SoracloudMutationDraftResponse {
    ok: bool,
    authority: String,
    signed_by: String,
    tx_instructions: Vec<SoracloudTxInstr>,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct SoracloudTxInstr {
    wire_id: String,
    payload_hex: String,
}

#[derive(Clone, Copy, Debug, Default)]
struct SoracloudAuditBaseline {
    hf_shared_lease_max: u64,
}

fn verified_soracloud_request_identity(
    headers: &HeaderMap,
) -> Result<(AccountId, PublicKey, Vec<PublicKey>), SoracloudError> {
    let account = headers
        .get(VERIFIED_ACCOUNT_HEADER)
        .ok_or_else(|| {
            SoracloudError::unauthorized(
                "signed request headers are required for Soracloud mutation endpoints",
            )
        })
        .and_then(|value| {
            std::str::from_utf8(value.as_bytes()).map_err(|_| {
                SoracloudError::internal(
                    "failed to decode verified Soracloud account header".to_owned(),
                )
            })
        })
        .and_then(|literal| {
            AccountId::parse_encoded(literal.trim())
                .map(iroha_data_model::account::ParsedAccountId::into_account_id)
                .map_err(|_| {
                    SoracloudError::internal(
                        "failed to parse verified Soracloud account header".to_owned(),
                    )
                })
        })?;
    let signer = headers
        .get(VERIFIED_SIGNER_HEADER)
        .and_then(|value| value.to_str().ok())
        .ok_or_else(|| {
            SoracloudError::unauthorized(
                "signed request headers are required for Soracloud mutation endpoints",
            )
        })
        .and_then(|literal| {
            literal.trim().parse::<PublicKey>().map_err(|_| {
                SoracloudError::internal(
                    "failed to parse verified Soracloud signer header".to_owned(),
                )
            })
        })?;
    let verified_signers = match headers.get(VERIFIED_SIGNERS_HEADER) {
        Some(value) => {
            let literal = value.to_str().map(str::trim).map_err(|_| {
                SoracloudError::internal(
                    "failed to parse verified Soracloud signer-set header".to_owned(),
                )
            })?;
            let decoded = BASE64_STANDARD.decode(literal).map_err(|_| {
                SoracloudError::internal(
                    "failed to decode verified Soracloud signer-set header".to_owned(),
                )
            })?;
            let signers: Vec<PublicKey> = norito::decode_from_bytes(&decoded).map_err(|_| {
                SoracloudError::internal(
                    "failed to decode verified Soracloud signer-set payload".to_owned(),
                )
            })?;
            if signers.is_empty() {
                return Err(SoracloudError::internal(
                    "verified Soracloud signer-set header must not be empty".to_owned(),
                ));
            }
            signers
        }
        None => vec![signer.clone()],
    };
    if !verified_signers.iter().any(|verified| verified == &signer) {
        return Err(SoracloudError::internal(
            "verified Soracloud signer-set header does not include the primary signer".to_owned(),
        ));
    }
    Ok((account, signer, verified_signers))
}

fn require_soracloud_mutation_signer(
    headers: &HeaderMap,
    provenance: &ManifestProvenance,
) -> Result<SoracloudMutationSigner, SoracloudError> {
    let (authority, _request_signer, verified_signers) =
        verified_soracloud_request_identity(headers)?;
    if !verified_signers
        .iter()
        .any(|verified_signer| verified_signer == &provenance.signer)
    {
        return Err(SoracloudError::unauthorized(
            "mutation provenance signer must match one of the verified request signers",
        ));
    }
    Ok(SoracloudMutationSigner {
        authority,
        request_signer: provenance.signer.clone(),
    })
}

fn require_soracloud_request_signer(
    headers: &HeaderMap,
) -> Result<SoracloudMutationSigner, SoracloudError> {
    let (authority, request_signer, _verified_signers) =
        verified_soracloud_request_identity(headers)?;
    Ok(SoracloudMutationSigner {
        authority,
        request_signer,
    })
}

fn soracloud_draft_response(
    signer: &SoracloudMutationSigner,
    instructions: Vec<InstructionBox>,
) -> Response {
    let tx_instructions = instructions
        .into_iter()
        .map(soracloud_tx_instr_from_box)
        .collect();
    JsonBody(SoracloudMutationDraftResponse {
        ok: true,
        authority: signer.authority.to_string(),
        signed_by: signer.request_signer.to_string(),
        tx_instructions,
    })
    .into_response()
}

fn soracloud_instruction_draft_response(
    signer: &SoracloudMutationSigner,
    instruction: InstructionBox,
) -> Response {
    soracloud_draft_response(signer, vec![instruction])
}

async fn soracloud_access_error(
    app: &SharedAppState,
    headers: &HeaderMap,
    remote_ip: std::net::IpAddr,
    endpoint: &'static str,
) -> Option<Response> {
    crate::check_access(app, headers, Some(remote_ip), endpoint)
        .await
        .err()
        .map(IntoResponse::into_response)
}

fn soracloud_tx_instr_from_box(boxed: InstructionBox) -> SoracloudTxInstr {
    use iroha_data_model::isi::Instruction;

    let type_name = Instruction::id(&*boxed);
    let payload = Instruction::dyn_encode(&*boxed);
    let framed = iroha_data_model::isi::frame_instruction_payload(type_name, &payload)
        .expect("instruction payload must use canonical Norito framing");
    SoracloudTxInstr {
        wire_id: type_name.to_string(),
        payload_hex: hex::encode(framed),
    }
}

fn latest_hf_shared_lease_audit_event_after<'a, P>(
    world: &'a impl WorldReadOnly,
    after_sequence: u64,
    predicate: P,
) -> Option<&'a SoraHfSharedLeaseAuditEventV1>
where
    P: Fn(&SoraHfSharedLeaseAuditEventV1) -> bool,
{
    world
        .soracloud_hf_shared_lease_audit_events()
        .iter()
        .filter(|(_sequence, event)| event.sequence > after_sequence && predicate(event))
        .map(|(_sequence, event)| event)
        .max_by_key(|event| event.sequence)
}

#[cfg(test)]
fn error_chain_message(error: &(dyn std::error::Error + 'static)) -> String {
    let mut parts = Vec::new();
    let mut current = Some(error);
    while let Some(err) = current {
        let message = err.to_string();
        if !message.is_empty() && parts.last() != Some(&message) {
            parts.push(message);
        }
        current = err.source();
    }
    parts.join(": ")
}

#[cfg(test)]
fn join_nested_message(primary: String, nested: String) -> String {
    if nested.is_empty() || nested == primary {
        primary
    } else if nested.starts_with(&primary) {
        nested
    } else {
        format!("{primary}: {nested}")
    }
}

#[cfg(test)]
fn instruction_execution_message(
    error: &iroha_data_model::isi::error::InstructionExecutionError,
) -> String {
    use iroha_data_model::isi::error::InstructionExecutionError;

    match error {
        InstructionExecutionError::InvalidParameter(inner) => {
            join_nested_message(error.to_string(), inner.to_string())
        }
        _ => error_chain_message(error),
    }
}

#[cfg(test)]
fn validation_fail_message(validation: &iroha_data_model::ValidationFail) -> String {
    match validation {
        iroha_data_model::ValidationFail::InstructionFailed(error) => {
            join_nested_message(validation.to_string(), instruction_execution_message(error))
        }
        _ => error_chain_message(validation),
    }
}

#[cfg(test)]
fn transaction_rejection_message(
    reason: &iroha_data_model::transaction::error::TransactionRejectionReason,
) -> String {
    use iroha_data_model::transaction::error::TransactionRejectionReason;

    match reason {
        TransactionRejectionReason::Validation(validation) => {
            join_nested_message(reason.to_string(), validation_fail_message(validation))
        }
        TransactionRejectionReason::InstructionExecution(error) => {
            join_nested_message(reason.to_string(), error.to_string())
        }
        _ => error_chain_message(reason),
    }
}

fn audit_action_to_control_plane_action(action: SoraServiceLifecycleActionV1) -> SoracloudAction {
    match action {
        SoraServiceLifecycleActionV1::Deploy => SoracloudAction::Deploy,
        SoraServiceLifecycleActionV1::Upgrade => SoracloudAction::Upgrade,
        SoraServiceLifecycleActionV1::ConfigMutation => SoracloudAction::ConfigMutation,
        SoraServiceLifecycleActionV1::SecretMutation => SoracloudAction::SecretMutation,
        SoraServiceLifecycleActionV1::StateMutation => SoracloudAction::StateMutation,
        SoraServiceLifecycleActionV1::FheJobRun => SoracloudAction::FheJobRun,
        SoraServiceLifecycleActionV1::DecryptionRequest => SoracloudAction::DecryptionRequest,
        SoraServiceLifecycleActionV1::CiphertextQuery => SoracloudAction::CiphertextQuery,
        SoraServiceLifecycleActionV1::Rollout => SoracloudAction::Rollout,
        SoraServiceLifecycleActionV1::Rollback => SoracloudAction::Rollback,
    }
}

fn rollout_stage_to_control_plane_stage(stage: SoraRolloutStageV1) -> RolloutStage {
    match stage {
        SoraRolloutStageV1::Canary => RolloutStage::Canary,
        SoraRolloutStageV1::Promoted => RolloutStage::Promoted,
        SoraRolloutStageV1::RolledBack => RolloutStage::RolledBack,
    }
}

fn rollout_state_to_runtime_state(state: &SoraServiceRolloutStateV1) -> RolloutRuntimeState {
    RolloutRuntimeState {
        rollout_handle: state.rollout_handle.clone(),
        baseline_version: state.baseline_version.clone(),
        candidate_version: state.candidate_version.clone(),
        canary_percent: state.canary_percent,
        traffic_percent: state.traffic_percent,
        stage: rollout_stage_to_control_plane_stage(state.stage),
        health_failures: state.health_failures,
        max_health_failures: state.max_health_failures,
        health_window_secs: state.health_window_secs,
        created_sequence: state.created_sequence,
        updated_sequence: state.updated_sequence,
    }
}

fn audit_event_to_control_plane_audit_event(
    event: &SoraServiceAuditEventV1,
) -> ControlPlaneAuditEvent {
    ControlPlaneAuditEvent {
        sequence: event.sequence,
        action: audit_action_to_control_plane_action(event.action),
        service_name: event.service_name.to_string(),
        from_version: event.from_version.clone(),
        to_version: event.to_version.clone(),
        service_manifest_hash: event.service_manifest_hash,
        container_manifest_hash: event.container_manifest_hash,
        binding_name: event.binding_name.as_ref().map(ToString::to_string),
        state_key: event.state_key.clone(),
        config_name: event.config_name.clone(),
        secret_name: event.secret_name.clone(),
        governance_tx_hash: event.governance_tx_hash,
        rollout_handle: event.rollout_handle.clone(),
        policy_name: event.policy_name.as_ref().map(ToString::to_string),
        policy_snapshot_hash: event.policy_snapshot_hash,
        jurisdiction_tag: event.jurisdiction_tag.clone(),
        consent_evidence_hash: event.consent_evidence_hash,
        break_glass: event.break_glass,
        break_glass_reason: event.break_glass_reason.clone(),
        signed_by: event.signer.to_string(),
    }
}

fn state_mutation_operation_to_model(
    operation: StateMutationOperation,
) -> SoraStateMutationOperationV1 {
    match operation {
        StateMutationOperation::Upsert => SoraStateMutationOperationV1::Upsert,
        StateMutationOperation::Delete => SoraStateMutationOperationV1::Delete,
    }
}

fn authoritative_audit_log(app: &SharedAppState) -> Vec<ControlPlaneAuditEvent> {
    let state_view = app.state.view();
    let world = state_view.world();
    let mut audit_log = world
        .soracloud_service_audit_events()
        .iter()
        .map(|(_sequence, event)| audit_event_to_control_plane_audit_event(event))
        .collect::<Vec<_>>();
    audit_log.sort_by_key(|event| event.sequence);
    audit_log
}

fn authoritative_training_job_status_response(
    app: &SharedAppState,
    service_name: &str,
    job_id: &str,
) -> Result<TrainingJobStatusResponse, SoracloudError> {
    let service_name: Name = service_name
        .parse()
        .map_err(|err| SoracloudError::bad_request(format!("invalid service_name: {err}")))?;
    let service_name = service_name.to_string();
    let job_id = parse_training_job_id(job_id)?;
    let state_view = app.state.view();
    let world = state_view.world();

    let record = world
        .soracloud_training_jobs()
        .get(&(service_name.clone(), job_id))
        .cloned()
        .ok_or_else(|| {
            SoracloudError::not_found(format!(
                "training job not found for service `{service_name}` in authoritative Soracloud state"
            ))
        })?;

    Ok(TrainingJobStatusResponse {
        schema_version: TRAINING_JOB_STATUS_SCHEMA_VERSION_V1,
        job: authoritative_training_job_status_entry(&service_name, &record),
    })
}

fn authoritative_model_weight_status_response(
    app: &SharedAppState,
    service_name: &str,
    model_name: &str,
) -> Result<ModelWeightStatusResponse, SoracloudError> {
    let service_name: Name = service_name
        .parse()
        .map_err(|err| SoracloudError::bad_request(format!("invalid service_name: {err}")))?;
    let service_name = service_name.to_string();
    let model_name = parse_training_model_name(model_name)?;
    let state_view = app.state.view();
    let world = state_view.world();

    let registry = world
        .soracloud_model_registries()
        .get(&(service_name.clone(), model_name.clone()))
        .cloned()
        .ok_or_else(|| {
            SoracloudError::not_found(format!(
                "model `{model_name}` is not registered for service `{service_name}` in authoritative Soracloud state"
            ))
        })?;
    let versions = world
        .soracloud_model_weight_versions()
        .iter()
        .filter(|((stored_service, stored_model, _version), _record)| {
            stored_service == &service_name && stored_model == &model_name
        })
        .map(|(_key, record)| authoritative_model_weight_version_entry(record))
        .collect::<Vec<_>>();

    Ok(ModelWeightStatusResponse {
        schema_version: MODEL_WEIGHT_STATUS_SCHEMA_VERSION_V1,
        model: authoritative_model_weight_status_entry(&service_name, &registry, versions),
    })
}

fn authoritative_model_artifact_status_response(
    app: &SharedAppState,
    service_name: &str,
    model_name: Option<&str>,
    artifact_id: Option<&str>,
    training_job_id: Option<&str>,
    weight_version: Option<&str>,
) -> Result<ModelArtifactStatusResponse, SoracloudError> {
    let service_name: Name = service_name
        .parse()
        .map_err(|err| SoracloudError::bad_request(format!("invalid service_name: {err}")))?;
    let service_name = service_name.to_string();
    let model_name = model_name.map(parse_training_model_name).transpose()?;
    let training_job_id = training_job_id.map(parse_training_job_id).transpose()?;
    let artifact_id = artifact_id
        .map(parse_training_job_id)
        .transpose()?
        .or_else(|| training_job_id.clone());
    let weight_version = weight_version.map(parse_model_weight_version).transpose()?;
    if model_name.is_none() && artifact_id.is_none() && training_job_id.is_none() {
        return Err(SoracloudError::bad_request(
            "model artifact status requires at least one of model_name, artifact_id, or training_job_id",
        ));
    }
    let state_view = app.state.view();
    let world = state_view.world();

    let mut artifacts = world
        .soracloud_model_artifacts()
        .iter()
        .filter(|((stored_service, stored_artifact_id), record)| {
            if stored_service != &service_name {
                return false;
            }
            if let Some(expected_model_name) = model_name.as_ref()
                && &record.model_name != expected_model_name
            {
                return false;
            }
            if let Some(expected_artifact_id) = artifact_id.as_ref()
                && stored_artifact_id != expected_artifact_id
            {
                return false;
            }
            if let Some(expected_training_job_id) = training_job_id.as_ref()
                && &record.training_job_id != expected_training_job_id
            {
                return false;
            }
            if let Some(expected_weight_version) = weight_version.as_ref()
                && record.weight_version.as_deref() != Some(expected_weight_version.as_str())
            {
                return false;
            }
            true
        })
        .map(|(_key, record)| record.clone())
        .collect::<Vec<_>>();
    artifacts.sort_by(|left, right| {
        right
            .registered_sequence
            .cmp(&left.registered_sequence)
            .then_with(|| left.artifact_id.cmp(&right.artifact_id))
    });
    let artifact = artifacts.first().cloned().ok_or_else(|| {
        SoracloudError::not_found(format!(
            "model artifact status not found for service `{service_name}` in authoritative Soracloud state"
        ))
    })?;
    let artifact_entries = artifacts
        .iter()
        .map(|entry| authoritative_model_artifact_status_entry(&service_name, entry))
        .collect::<Vec<_>>();

    Ok(ModelArtifactStatusResponse {
        schema_version: MODEL_ARTIFACT_STATUS_SCHEMA_VERSION_V1,
        service_name: service_name.clone(),
        model_name: artifact.model_name.clone(),
        artifact_count: u32::try_from(artifact_entries.len()).unwrap_or(u32::MAX),
        artifact: authoritative_model_artifact_status_entry(&service_name, &artifact),
        artifacts: artifact_entries,
    })
}

fn authoritative_uploaded_model_status_response(
    app: &SharedAppState,
    service_name: &str,
    model_id: &str,
    weight_version: &str,
) -> Result<UploadedModelStatusResponse, SoracloudError> {
    let service_name: Name = service_name
        .parse()
        .map_err(|err| SoracloudError::bad_request(format!("invalid service_name: {err}")))?;
    let service_name = service_name.to_string();
    let model_id = parse_training_job_id(model_id)?;
    let weight_version = parse_model_weight_version(weight_version)?;
    let state_view = app.state.view();
    let world = state_view.world();

    let bundle = world
        .soracloud_uploaded_model_bundles()
        .get(&(service_name.clone(), model_id.clone(), weight_version.clone()))
        .cloned()
        .ok_or_else(|| {
            SoracloudError::not_found(format!(
                "uploaded model `{model_id}` version `{weight_version}` not found for service `{service_name}`"
            ))
        })?;
    let artifact = world.soracloud_model_artifacts().iter().find_map(
        |((stored_service, _artifact_id), record)| {
            (stored_service == &service_name
                && record.weight_version.as_deref() == Some(weight_version.as_str())
                && record.source_provenance.as_ref().is_some_and(|provenance| {
                    provenance.kind == SoraModelProvenanceKindV1::UserUpload
                        && provenance.id == model_id
                }))
            .then(|| authoritative_model_artifact_status_entry(&service_name, record))
        },
    );

    Ok(UploadedModelStatusResponse {
        schema_version: UPLOADED_MODEL_STATUS_SCHEMA_VERSION_V1,
        bundle,
        artifact,
    })
}

fn require_active_sorafs_uploaded_model_pin(
    app: &SharedAppState,
    bundle: &SoraUploadedModelBundleV1,
) -> Result<(), SoracloudError> {
    let state_view = app.state.view();
    let world = state_view.world();
    let Some(pin) = world.pin_manifests().get(&bundle.sorafs_manifest_digest) else {
        return Err(SoracloudError::conflict(format!(
            "SoraFS manifest {:?} for uploaded model `{}` version `{}` is not registered",
            bundle.sorafs_manifest_digest, bundle.model_id, bundle.weight_version
        )));
    };
    require_active_sorafs_uploaded_model_pin_record(pin, bundle)
}

fn require_active_sorafs_uploaded_model_pin_record(
    pin: &PinManifestRecord,
    bundle: &SoraUploadedModelBundleV1,
) -> Result<(), SoracloudError> {
    match pin.status {
        PinStatus::Approved(_) => Ok(()),
        PinStatus::Pending => Err(SoracloudError::conflict(format!(
            "SoraFS manifest {:?} for uploaded model `{}` version `{}` is not approved",
            bundle.sorafs_manifest_digest, bundle.model_id, bundle.weight_version
        ))),
        PinStatus::Retired(epoch) => Err(SoracloudError::conflict(format!(
            "SoraFS manifest {:?} for uploaded model `{}` version `{}` retired at epoch {epoch}",
            bundle.sorafs_manifest_digest, bundle.model_id, bundle.weight_version
        ))),
    }?;
    if pin.digest != bundle.sorafs_manifest_digest {
        return Err(SoracloudError::conflict(format!(
            "SoraFS manifest record digest {:?} does not match uploaded model digest {:?}",
            pin.digest, bundle.sorafs_manifest_digest
        )));
    }
    if pin.content_length != bundle.ciphertext_bytes {
        return Err(SoracloudError::conflict(format!(
            "SoraFS manifest {:?} content_length {} does not match uploaded model ciphertext_bytes {}",
            bundle.sorafs_manifest_digest, pin.content_length, bundle.ciphertext_bytes
        )));
    }
    Ok(())
}

fn require_active_private_model_artifact_pin(
    app: &SharedAppState,
    artifact: &SoraPrivateModelArtifactRefV1,
) -> Result<(), SoracloudError> {
    artifact.validate().map_err(|err| {
        SoracloudError::bad_request(format!("invalid private artifact ref: {err}"))
    })?;
    let state_view = app.state.view();
    let world = state_view.world();
    let Some(pin) = world.pin_manifests().get(&artifact.sorafs_manifest_digest) else {
        return Err(SoracloudError::conflict(format!(
            "SoraFS manifest {:?} for private `{}` artifact is not registered",
            artifact.sorafs_manifest_digest, artifact.artifact_role
        )));
    };
    match pin.status {
        PinStatus::Approved(_) => {}
        PinStatus::Pending => {
            return Err(SoracloudError::conflict(format!(
                "SoraFS manifest {:?} for private `{}` artifact is not approved",
                artifact.sorafs_manifest_digest, artifact.artifact_role
            )));
        }
        PinStatus::Retired(epoch) => {
            return Err(SoracloudError::conflict(format!(
                "SoraFS manifest {:?} for private `{}` artifact retired at epoch {epoch}",
                artifact.sorafs_manifest_digest, artifact.artifact_role
            )));
        }
    }
    if pin.digest != artifact.sorafs_manifest_digest {
        return Err(SoracloudError::conflict(format!(
            "SoraFS manifest record digest {:?} does not match private artifact digest {:?}",
            pin.digest, artifact.sorafs_manifest_digest
        )));
    }
    if pin.content_length != artifact.ciphertext_bytes {
        return Err(SoracloudError::conflict(format!(
            "SoraFS manifest {:?} content_length {} does not match private artifact ciphertext_bytes {}",
            artifact.sorafs_manifest_digest, pin.content_length, artifact.ciphertext_bytes
        )));
    }
    Ok(())
}

fn private_quantized_model_from_dto(
    model: PrivateUploadedModelQuantizedCpuModelDto,
) -> Result<SoracloudQuantizedCpuModelV1, SoracloudError> {
    let input_len = usize::try_from(model.input_len)
        .map_err(|_| SoracloudError::bad_request("model.input_len exceeds platform usize"))?;
    let output_len = usize::try_from(model.output_len)
        .map_err(|_| SoracloudError::bad_request("model.output_len exceeds platform usize"))?;
    Ok(SoracloudQuantizedCpuModelV1 {
        input_len,
        output_len,
        weights_i8: model.weights_i8,
        bias_i32: model.bias_i32,
        output_shift: model.output_shift,
        output_min: model.output_min,
        output_max: model.output_max,
        rounding: SoracloudQuantizedRoundingV1::NearestAwayFromZero,
    })
}

fn map_private_runtime_error(
    err: iroha_core::soracloud_runtime::SoracloudRuntimeExecutionError,
) -> SoracloudError {
    match err.kind {
        SoracloudRuntimeExecutionErrorKind::Unavailable => SoracloudError::conflict(err.message),
        SoracloudRuntimeExecutionErrorKind::InvalidRequest => {
            SoracloudError::bad_request(err.message)
        }
        SoracloudRuntimeExecutionErrorKind::Internal => SoracloudError::internal(err.message),
    }
}

fn require_private_uploaded_model_release_policy(
    app: &SharedAppState,
    bundle: &SoraUploadedModelBundleV1,
    request: &PrivateUploadedModelExecuteRequest,
) -> Result<(), SoracloudError> {
    if request.policy_id != bundle.decryption_policy_ref {
        return Err(SoracloudError::conflict(format!(
            "private execution policy `{}` does not match uploaded model policy `{}`",
            request.policy_id, bundle.decryption_policy_ref
        )));
    }

    let Some(decryption_request_id) = request.decryption_request_id.as_deref() else {
        return Ok(());
    };
    let decryption_request_id = decryption_request_id.trim();
    if decryption_request_id.is_empty() {
        return Err(SoracloudError::bad_request(
            "decryption_request_id must not be empty when supplied",
        ));
    }

    let state_view = app.state.view();
    let world = state_view.world();
    let record = world
        .soracloud_decryption_request_records()
        .get(&(request.service_name.clone(), decryption_request_id.to_owned()))
        .cloned()
        .ok_or_else(|| {
            SoracloudError::conflict(format!(
                "decryption request `{decryption_request_id}` for private execution service `{}` is not committed in authoritative state",
                request.service_name
            ))
        })?;
    record.validate().map_err(|err| {
        SoracloudError::conflict(format!(
            "decryption request `{decryption_request_id}` for private execution is invalid: {err}"
        ))
    })?;
    if record.service_name.as_ref() != request.service_name.as_str() {
        return Err(SoracloudError::conflict(format!(
            "decryption request `{decryption_request_id}` service `{}` does not match private execution service `{}`",
            record.service_name, request.service_name
        )));
    }
    if record.request.request_id.as_str() != decryption_request_id {
        return Err(SoracloudError::conflict(format!(
            "decryption request record id `{}` does not match lookup id `{decryption_request_id}`",
            record.request.request_id
        )));
    }
    if record.request.policy_name.as_ref() != request.policy_id.as_str() {
        return Err(SoracloudError::conflict(format!(
            "decryption request `{decryption_request_id}` policy `{}` does not match private execution policy `{}`",
            record.request.policy_name, request.policy_id
        )));
    }
    if record.request.ciphertext_commitment != request.input_artifact.artifact_hash {
        return Err(SoracloudError::conflict(format!(
            "decryption request `{decryption_request_id}` ciphertext commitment does not match private input artifact hash"
        )));
    }
    if record.sequence > request.emitted_sequence {
        return Err(SoracloudError::conflict(format!(
            "decryption request `{decryption_request_id}` sequence {} is newer than private execution sequence {}",
            record.sequence, request.emitted_sequence
        )));
    }
    Ok(())
}

fn authoritative_private_uploaded_model_execute_response(
    app: &SharedAppState,
    request: PrivateUploadedModelExecuteRequest,
) -> Result<PrivateUploadedModelExecuteResponse, SoracloudError> {
    let status_query = UploadedModelStatusQuery {
        service_name: request.service_name.clone(),
        weight_version: request.weight_version.clone(),
        model_id: request.model_id.clone(),
        model_name: request.model_name.clone(),
        bundle_root: request.bundle_root,
    };
    let status = authoritative_uploaded_model_status_from_query(app, &status_query)?;
    if status.bundle.runtime_format != SoraUploadedModelRuntimeFormatV1::DeterministicQuantizedCpuV1
    {
        return Err(SoracloudError::conflict(format!(
            "uploaded model `{}` version `{}` is not admitted for deterministic quantized CPU execution",
            status.bundle.model_id, status.bundle.weight_version
        )));
    }
    require_active_sorafs_uploaded_model_pin(app, &status.bundle)?;
    require_active_private_model_artifact_pin(app, &request.input_artifact)?;
    require_active_private_model_artifact_pin(app, &request.output_artifact)?;
    require_private_uploaded_model_release_policy(app, &status.bundle, &request)?;
    let model = private_quantized_model_from_dto(request.model)?;
    let execution = execute_private_uploaded_model_quantized_cpu_v1(
        &model,
        SoracloudPrivateUploadedModelExecutionRequestV1 {
            bundle: status.bundle.clone(),
            policy_id: request.policy_id,
            plaintext_input_i32: request.plaintext_input_i32,
            input_artifact: request.input_artifact,
            output_artifact: request.output_artifact,
            emitted_sequence: request.emitted_sequence,
        },
    )
    .map_err(map_private_runtime_error)?;
    let receipt = execution.receipt;
    let receipt_instruction = InstructionBox::from(
        isi::soracloud::RecordSoracloudPrivateUploadedModelExecutionReceipt {
            receipt: receipt.clone(),
        },
    );
    Ok(PrivateUploadedModelExecuteResponse {
        schema_version: 1,
        status,
        receipt,
        tx_instructions: vec![soracloud_tx_instr_from_box(receipt_instruction)],
    })
}

fn authoritative_private_uploaded_model_receipts_response(
    app: &SharedAppState,
    query: PrivateUploadedModelReceiptQuery,
) -> Result<PrivateUploadedModelReceiptListResponse, SoracloudError> {
    let count_mode = private_uploaded_model_receipt_count_mode(query.count_mode.as_deref());
    let service_name = query
        .service_name
        .map(|literal| {
            literal
                .parse::<Name>()
                .map(|name| name.to_string())
                .map_err(|err| SoracloudError::bad_request(format!("invalid service_name: {err}")))
        })
        .transpose()?;
    let limit = query.limit.unwrap_or(50).clamp(1, 500) as usize;
    let state_view = app.state.view();
    let world = state_view.world();
    let mut receipts = world
        .soracloud_private_uploaded_model_execution_receipts()
        .iter()
        .filter_map(|(receipt_id, receipt)| {
            if query.receipt_id.is_some_and(|filter| filter != *receipt_id) {
                return None;
            }
            if service_name
                .as_deref()
                .is_some_and(|filter| filter != receipt.service_name.as_ref())
            {
                return None;
            }
            if query
                .model_id
                .as_deref()
                .is_some_and(|filter| filter != receipt.model_id)
            {
                return None;
            }
            if query
                .weight_version
                .as_deref()
                .is_some_and(|filter| filter != receipt.weight_version)
            {
                return None;
            }
            Some(receipt.clone())
        })
        .collect::<Vec<_>>();
    receipts.sort_by(|left, right| {
        left.emitted_sequence
            .cmp(&right.emitted_sequence)
            .then_with(|| left.receipt_id.cmp(&right.receipt_id))
    });
    let total = receipts.len();
    let has_more = total > limit;
    receipts.truncate(limit);
    let returned_items = u32::try_from(receipts.len()).unwrap_or(u32::MAX);
    let remaining_items = u32::try_from(total.saturating_sub(receipts.len())).unwrap_or(u32::MAX);
    Ok(PrivateUploadedModelReceiptListResponse {
        schema_version: 1,
        receipts,
        total: (count_mode == PrivateUploadedModelReceiptCountMode::Exact)
            .then(|| u32::try_from(total).unwrap_or(u32::MAX)),
        returned_items,
        remaining_items,
        has_more,
        count_mode: count_mode.label().to_string(),
        continue_cursor: None,
    })
}

fn authoritative_uploaded_model_status_from_query(
    app: &SharedAppState,
    query: &UploadedModelStatusQuery,
) -> Result<UploadedModelStatusResponse, SoracloudError> {
    let service_name: Name = query
        .service_name
        .parse()
        .map_err(|err| SoracloudError::bad_request(format!("invalid service_name: {err}")))?;
    let service_name = service_name.to_string();
    let weight_version = parse_model_weight_version(&query.weight_version)?;
    if query.model_id.is_some() && query.model_name.is_some() {
        return Err(SoracloudError::bad_request(
            "exactly one of model_id or model_name must be provided for uploaded model status",
        ));
    }
    let state_view = app.state.view();
    let world = state_view.world();

    let model_id = if let Some(model_id) = query.model_id.as_deref() {
        let model_id = parse_training_job_id(model_id)?;
        let bundle = world
            .soracloud_uploaded_model_bundles()
            .get(&(service_name.clone(), model_id.clone(), weight_version.clone()))
            .cloned()
            .ok_or_else(|| {
                SoracloudError::not_found(format!(
                    "uploaded model `{model_id}` version `{weight_version}` not found for service `{service_name}`"
                ))
            })?;
        if let Some(bundle_root) = query.bundle_root
            && bundle.bundle_root != bundle_root
        {
            return Err(SoracloudError::conflict(format!(
                "uploaded model `{model_id}` version `{weight_version}` bundle_root does not match query"
            )));
        }
        model_id
    } else {
        let model_name = query.model_name.as_deref().ok_or_else(|| {
            SoracloudError::bad_request(
                "model_id or model_name must be provided for uploaded model status".to_string(),
            )
        })?;
        let model_name = parse_training_model_name(model_name)?;
        world
            .soracloud_model_artifacts()
            .iter()
            .find_map(|((stored_service, _artifact_id), record)| {
                (stored_service == &service_name
                    && record.model_name == model_name
                    && record.weight_version.as_deref() == Some(weight_version.as_str())
                    && record
                        .source_provenance
                        .as_ref()
                        .is_some_and(|provenance| provenance.kind == SoraModelProvenanceKindV1::UserUpload)
                    && query.bundle_root.is_none_or(|bundle_root| {
                        record
                            .source_provenance
                            .as_ref()
                            .and_then(|provenance| {
                                world
                                    .soracloud_uploaded_model_bundles()
                                    .get(&(
                                        service_name.clone(),
                                        provenance.id.clone(),
                                        weight_version.clone(),
                                    ))
                            })
                            .is_some_and(|bundle| bundle.bundle_root == bundle_root)
                    }))
                .then(|| record.source_provenance.as_ref().map(|provenance| provenance.id.clone()))
                .flatten()
            })
            .ok_or_else(|| {
                SoracloudError::not_found(format!(
                    "uploaded model status not found for service `{service_name}`, model `{model_name}`, version `{weight_version}`"
                ))
            })?
    };

    authoritative_uploaded_model_status_response(app, &service_name, &model_id, &weight_version)
}

fn authoritative_hf_shared_lease_status_response(
    app: &SharedAppState,
    repo_id: &str,
    resolved_revision: &str,
    storage_class: StorageClass,
    lease_term_ms: u64,
    account_id: Option<&AccountId>,
) -> Result<HfSharedLeaseStatusResponse, SoracloudError> {
    if lease_term_ms == 0 {
        return Err(SoracloudError::bad_request(
            "lease_term_ms must be greater than zero",
        ));
    }

    let source_id = hf_source_id(repo_id, resolved_revision)?;
    let pool_id = hf_shared_lease_pool_id(source_id, storage_class, lease_term_ms)?;
    let member_key = account_id.map(|account_id| (pool_id.to_string(), account_id.to_string()));

    let state_view = app.state.view();
    let world = state_view.world();
    let source = world
        .soracloud_hf_sources()
        .get(&source_id)
        .cloned()
        .ok_or_else(|| {
            SoracloudError::not_found(format!(
                "hf source `{repo_id}@{resolved_revision}` not found in authoritative Soracloud state"
            ))
        })?;
    let pool = world
        .soracloud_hf_shared_lease_pools()
        .get(&pool_id)
        .cloned();
    let member = member_key.as_ref().and_then(|member_key| {
        world
            .soracloud_hf_shared_lease_members()
            .get(member_key)
            .cloned()
    });
    let placement = world.soracloud_hf_placements().get(&pool_id).cloned();
    let latest_audit_event = world
        .soracloud_hf_shared_lease_audit_events()
        .iter()
        .filter(|(_sequence, event)| {
            event.pool_id == pool_id
                && account_id.is_none_or(|account_id| event.account_id == *account_id)
        })
        .map(|(_sequence, event)| event.clone())
        .max_by_key(|event| event.sequence);
    let runtime_projection = authoritative_hf_runtime_projection(app, &source_id);
    let storage_base_fee = pool
        .as_ref()
        .map_or_else(Quantity::zero, |pool| pool.base_fee.clone());
    let compute_reservation_fee = placement.as_ref().map_or_else(Quantity::zero, |placement| {
        placement.total_reservation_fee.clone()
    });
    let eligible_host_count = placement
        .as_ref()
        .map_or(0, |placement| placement.eligible_validator_count);
    let warm_host_count = placement
        .as_ref()
        .map_or(0, |placement| placement.warm_host_count());

    Ok(HfSharedLeaseStatusResponse {
        schema_version: HF_SHARED_LEASE_STATUS_SCHEMA_VERSION_V1,
        source: source.clone(),
        runtime_projection: runtime_projection.clone(),
        pool,
        member,
        placement: placement.clone(),
        latest_audit_event,
        audit_event_count: authoritative_hf_shared_lease_event_count(world, &pool_id),
        storage_base_fee,
        compute_reservation_fee,
        eligible_host_count,
        warm_host_count,
        importer_pending: hf_importer_pending(&source, runtime_projection.as_ref()),
    })
}

fn authoritative_model_host_status_response(
    app: &SharedAppState,
    validator_account_id: Option<&AccountId>,
) -> ModelHostStatusResponse {
    let state_view = app.state.view();
    let world = state_view.world();
    let mut hosts = world
        .soracloud_model_host_capabilities()
        .iter()
        .filter_map(|(account_id, capability)| {
            validator_account_id
                .is_none_or(|validator_account_id| account_id == validator_account_id)
                .then(|| capability.clone())
        })
        .collect::<Vec<_>>();
    hosts.sort_by(|left, right| left.validator_account_id.cmp(&right.validator_account_id));
    ModelHostStatusResponse {
        schema_version: CONTROL_PLANE_SCHEMA_VERSION,
        validator_account_id: validator_account_id.cloned(),
        active_host_count: u32::try_from(hosts.len()).unwrap_or(u32::MAX),
        hosts,
    }
}

fn authoritative_hf_shared_lease_event_count(world: &impl WorldReadOnly, pool_id: &Hash) -> u32 {
    u32::try_from(
        world
            .soracloud_hf_shared_lease_audit_events()
            .iter()
            .filter(|(_sequence, event)| event.pool_id == *pool_id)
            .count(),
    )
    .unwrap_or(u32::MAX)
}

fn authoritative_hf_runtime_projection(
    app: &SharedAppState,
    source_id: &Hash,
) -> Option<SoracloudRuntimeHfSourcePlan> {
    app.soracloud_runtime
        .as_ref()?
        .snapshot()
        .hf_sources
        .get(&source_id.to_string())
        .cloned()
}

fn hf_importer_pending(
    source: &SoraHfSourceRecordV1,
    runtime_projection: Option<&SoracloudRuntimeHfSourcePlan>,
) -> bool {
    runtime_projection.map_or(
        matches!(source.status, SoraHfSourceStatusV1::PendingImport),
        |projection| {
            matches!(
                projection.runtime_status,
                SoracloudRuntimeHfSourceStatus::PendingImport
                    | SoracloudRuntimeHfSourceStatus::PendingDeployment
                    | SoracloudRuntimeHfSourceStatus::Hydrating
            )
        },
    )
}

fn authoritative_agent_action(action: SoraAgentApartmentActionV1) -> AgentApartmentAction {
    match action {
        SoraAgentApartmentActionV1::Deploy => AgentApartmentAction::Deploy,
        SoraAgentApartmentActionV1::LeaseRenew => AgentApartmentAction::LeaseRenew,
        SoraAgentApartmentActionV1::Restart => AgentApartmentAction::Restart,
        SoraAgentApartmentActionV1::WalletSpendRequested => {
            AgentApartmentAction::WalletSpendRequested
        }
        SoraAgentApartmentActionV1::WalletSpendApproved => {
            AgentApartmentAction::WalletSpendApproved
        }
        SoraAgentApartmentActionV1::PolicyRevoked => AgentApartmentAction::PolicyRevoked,
        SoraAgentApartmentActionV1::MessageEnqueued => AgentApartmentAction::MessageEnqueued,
        SoraAgentApartmentActionV1::MessageAcknowledged => {
            AgentApartmentAction::MessageAcknowledged
        }
        SoraAgentApartmentActionV1::ArtifactAllowed => AgentApartmentAction::ArtifactAllowed,
        SoraAgentApartmentActionV1::AutonomyRunApproved => {
            AgentApartmentAction::AutonomyRunApproved
        }
        SoraAgentApartmentActionV1::AutonomyRunExecuted => {
            AgentApartmentAction::AutonomyRunExecuted
        }
    }
}

fn authoritative_service_deployment_bundle(
    world: &impl WorldReadOnly,
    service_name: &str,
) -> Result<(SoraServiceDeploymentStateV1, SoraDeploymentBundleV1), SoracloudError> {
    let service_id: Name = service_name
        .parse()
        .map_err(|err| SoracloudError::bad_request(format!("invalid service_name: {err}")))?;
    let deployment = world
        .soracloud_service_deployments()
        .get(&service_id)
        .cloned()
        .ok_or_else(|| {
            SoracloudError::not_found(format!(
                "service `{service_name}` not found in authoritative Soracloud state"
            ))
        })?;
    let bundle = world
        .soracloud_service_revisions()
        .get(&(
            deployment.service_name.to_string(),
            deployment.current_service_version.clone(),
        ))
        .cloned()
        .ok_or_else(|| {
            SoracloudError::conflict(format!(
                "service `{service_name}` active revision `{}` is missing from authoritative state",
                deployment.current_service_version
            ))
        })?;
    Ok((deployment, bundle))
}

fn decode_public_service_discovery_registry(
    entry: &SoraServiceConfigEntryV1,
) -> Result<SoracloudPublicServiceDiscoveryRegistryV1, SoracloudError> {
    let value_json = entry
        .value_json
        .clone()
        .try_into_any_norito::<norito::json::Value>()
        .map_err(|err| {
            SoracloudError::internal(format!(
                "failed to decode authoritative public discovery config json: {err}"
            ))
        })?;
    let registry: SoracloudPublicServiceDiscoveryRegistryV1 = norito::json::from_value(value_json)
        .map_err(|err| {
            SoracloudError::internal(format!(
                "failed to parse authoritative public discovery registry: {err}"
            ))
        })?;
    Ok(registry)
}

fn authoritative_public_service_discovery_registry(
    deployment: &SoraServiceDeploymentStateV1,
) -> Result<Option<SoracloudPublicServiceDiscoveryRegistryV1>, SoracloudError> {
    deployment
        .service_configs
        .get(PUBLIC_SERVICE_DISCOVERY_CONFIG_NAME)
        .map(decode_public_service_discovery_registry)
        .transpose()
}

fn authoritative_public_service_discovery_for_version(
    deployment: &SoraServiceDeploymentStateV1,
    service_version: &str,
) -> Result<Option<SoracloudPublicServiceDiscoveryV1>, SoracloudError> {
    let Some(registry) = authoritative_public_service_discovery_registry(deployment)? else {
        return Ok(None);
    };
    Ok(registry.revisions.get(service_version).cloned())
}

fn bundle_base_url(bundle: &SoraDeploymentBundleV1) -> Option<String> {
    let route = bundle.service.route.as_ref()?;
    let scheme = match route.tls_mode {
        SoraTlsModeV1::Disabled => "http",
        SoraTlsModeV1::Optional | SoraTlsModeV1::Required => "https",
    };
    let mut base_url = reqwest::Url::parse(&format!("{scheme}://{}", route.host)).ok()?;
    let route_root = if route.path_prefix.trim().is_empty() {
        "/".to_owned()
    } else if route.path_prefix.ends_with('/') {
        route.path_prefix.clone()
    } else {
        format!("{}/", route.path_prefix)
    };
    base_url.set_path(&route_root);
    base_url.set_query(None);
    base_url.set_fragment(None);
    Some(base_url.to_string())
}

fn bundle_healthcheck_url(bundle: &SoraDeploymentBundleV1) -> Option<String> {
    let route = bundle.service.route.as_ref()?;
    let healthcheck_path = bundle.container.lifecycle.healthcheck_path.as_ref()?;
    let scheme = match route.tls_mode {
        SoraTlsModeV1::Disabled => "http",
        SoraTlsModeV1::Optional | SoraTlsModeV1::Required => "https",
    };
    let mut url = reqwest::Url::parse(&format!("{scheme}://{}", route.host)).ok()?;
    url.set_path(&join_public_route_paths(
        route.path_prefix.as_str(),
        healthcheck_path,
    ));
    url.set_query(None);
    url.set_fragment(None);
    Some(url.to_string())
}

fn authoritative_agent_current_sequence(app: &SharedAppState) -> u64 {
    authoritative_soracloud_sequence(app)
}

fn authoritative_agent_autonomy_mutation_response(
    app: &SharedAppState,
    record: &SoraAgentApartmentRecordV1,
    event: &SoraAgentApartmentAuditEventV1,
) -> Result<AgentAutonomyMutationResponse, SoracloudError> {
    let current_sequence = authoritative_agent_current_sequence(app);
    let state_view = app.state.view();
    let world = state_view.world();
    let artifact_hash = event.artifact_hash.clone().ok_or_else(|| {
        SoracloudError::conflict(format!(
            "agent autonomy audit event for apartment `{}` is missing artifact hash",
            record.manifest.apartment_name
        ))
    })?;
    let approved_run = event.run_id.as_ref().and_then(|run_id| {
        record
            .autonomy_run_history
            .iter()
            .find(|run| &run.run_id == run_id)
    });
    let workflow_input_json = approved_run.and_then(|run| run.workflow_input_json.clone());
    let authoritative_runtime_receipt =
        approved_run.and_then(|run| authoritative_agent_runtime_receipt_for_run(world, run));
    let authoritative_execution_audit = approved_run.and_then(|run| {
        authoritative_agent_execution_audit_for_run(
            world,
            record.manifest.apartment_name.as_ref(),
            run,
        )
    });
    Ok(AgentAutonomyMutationResponse {
        action: authoritative_agent_action(event.action),
        apartment_name: record.manifest.apartment_name.to_string(),
        sequence: event.sequence,
        status: authoritative_agent_runtime_status_for_sequence(record, current_sequence),
        lease_expires_sequence: record.lease_expires_sequence,
        lease_remaining_ticks: record
            .lease_expires_sequence
            .saturating_sub(current_sequence),
        manifest_hash: record.manifest_hash,
        artifact_hash,
        provenance_hash: event.provenance_hash.clone(),
        run_id: event.run_id.clone(),
        run_label: event.run_label.clone(),
        workflow_input_json,
        budget_units: event.budget_units,
        budget_remaining_units: record.autonomy_budget_remaining_units,
        allowlist_count: u32::try_from(record.artifact_allowlist.len()).unwrap_or(u32::MAX),
        run_count: u32::try_from(record.autonomy_run_history.len()).unwrap_or(u32::MAX),
        process_generation: record.process_generation,
        process_started_sequence: record.process_started_sequence,
        last_active_sequence: record.last_active_sequence,
        last_checkpoint_sequence: record.last_checkpoint_sequence,
        checkpoint_count: record.checkpoint_count,
        persistent_state_total_bytes: record.persistent_state.total_bytes,
        persistent_state_key_count: u32::try_from(record.persistent_state.key_sizes.len())
            .unwrap_or(u32::MAX),
        audit_event_count: 0,
        signed_by: event.signer.to_string(),
        runtime_execution: None,
        runtime_execution_error: None,
        authoritative_runtime_receipt,
        authoritative_runtime_receipt_error: None,
        authoritative_execution_audit,
        authoritative_execution_audit_error: None,
    })
}

fn service_secret_status_entry(entry: &SoraServiceSecretEntryV1) -> ServiceSecretStatusEntry {
    ServiceSecretStatusEntry {
        secret_name: entry.secret_name.clone(),
        encryption: entry.envelope.encryption,
        key_id: entry.envelope.key_id.clone(),
        key_version: entry.envelope.key_version.get(),
        commitment: entry.envelope.commitment,
        ciphertext_bytes: u64::try_from(entry.envelope.ciphertext.len()).unwrap_or(u64::MAX),
        last_update_sequence: entry.last_update_sequence,
    }
}

fn authoritative_service_config_status_response(
    app: &SharedAppState,
    service_name: &str,
    config_name: Option<&str>,
) -> Result<ServiceConfigStatusResponse, SoracloudError> {
    let state_view = app.state.view();
    let world = state_view.world();
    let (deployment, _bundle) = authoritative_service_deployment_bundle(world, service_name)?;
    let configs = deployment
        .service_configs
        .values()
        .filter(|entry| config_name.is_none_or(|filter| filter == entry.config_name.as_str()))
        .map(|entry| {
            let value_json = entry
                .value_json
                .try_into_any_norito::<norito::json::Value>()
                .map_err(|err| {
                    SoracloudError::internal(format!(
                        "failed to decode authoritative service config json: {err}"
                    ))
                })?;
            Ok(ServiceConfigStatusEntry {
                config_name: entry.config_name.clone(),
                value_hash: entry.value_hash,
                value_json,
                last_update_sequence: entry.last_update_sequence,
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    if config_name.is_some() && configs.is_empty() {
        return Err(SoracloudError::not_found(format!(
            "service config `{}` not found for service `{service_name}`",
            config_name.unwrap_or_default()
        )));
    }
    Ok(ServiceConfigStatusResponse {
        schema_version: CONTROL_PLANE_SCHEMA_VERSION,
        service_name: deployment.service_name.to_string(),
        current_version: deployment.current_service_version,
        config_generation: deployment.config_generation,
        config_entry_count: u32::try_from(configs.len()).unwrap_or(u32::MAX),
        configs,
    })
}

fn authoritative_service_secret_status_response(
    app: &SharedAppState,
    service_name: &str,
    secret_name: Option<&str>,
) -> Result<ServiceSecretStatusResponse, SoracloudError> {
    let state_view = app.state.view();
    let world = state_view.world();
    let (deployment, _bundle) = authoritative_service_deployment_bundle(world, service_name)?;
    let secrets = deployment
        .service_secrets
        .values()
        .filter(|entry| secret_name.is_none_or(|filter| filter == entry.secret_name.as_str()))
        .map(service_secret_status_entry)
        .collect::<Vec<_>>();
    if secret_name.is_some() && secrets.is_empty() {
        return Err(SoracloudError::not_found(format!(
            "service secret `{}` not found for service `{service_name}`",
            secret_name.unwrap_or_default()
        )));
    }
    Ok(ServiceSecretStatusResponse {
        schema_version: CONTROL_PLANE_SCHEMA_VERSION,
        service_name: deployment.service_name.to_string(),
        current_version: deployment.current_service_version,
        secret_generation: deployment.secret_generation,
        secret_entry_count: u32::try_from(secrets.len()).unwrap_or(u32::MAX),
        secrets,
    })
}

fn authoritative_service_public_discovery_response(
    app: &SharedAppState,
    service_name: &str,
    requested_version: Option<&str>,
) -> Result<ServicePublicDiscoveryResponse, SoracloudError> {
    let state_view = app.state.view();
    let world = state_view.world();
    let (deployment, _bundle) = authoritative_service_deployment_bundle(world, service_name)?;
    let registry =
        authoritative_public_service_discovery_registry(&deployment)?.ok_or_else(|| {
            SoracloudError::not_found(format!(
                "service `{service_name}` has no authoritative public discovery record"
            ))
        })?;
    let current_version = deployment.current_service_version.clone();
    let requested_version = requested_version
        .unwrap_or(current_version.as_str())
        .to_owned();
    let discovery = registry
        .revisions
        .get(requested_version.as_str())
        .cloned()
        .ok_or_else(|| {
            SoracloudError::not_found(format!(
                "service `{service_name}` has no public discovery record for revision `{requested_version}`"
            ))
        })?;
    Ok(ServicePublicDiscoveryResponse {
        schema_version: PUBLIC_SERVICE_DISCOVERY_SCHEMA_VERSION_V1,
        service_name: deployment.service_name.to_string(),
        current_version,
        requested_version,
        discovery,
    })
}

fn authoritative_hf_shared_lease_mutation_response(
    app: &SharedAppState,
    baseline: &SoracloudAuditBaseline,
    repo_id: &str,
    resolved_revision: &str,
    storage_class: StorageClass,
    lease_term_ms: u64,
    account_id: &AccountId,
    service_name: Option<&str>,
    apartment_name: Option<&str>,
) -> Result<HfSharedLeaseMutationResponse, SoracloudError> {
    if lease_term_ms == 0 {
        return Err(SoracloudError::bad_request(
            "lease_term_ms must be greater than zero",
        ));
    }

    let source_id = hf_source_id(repo_id, resolved_revision)?;
    let pool_id = hf_shared_lease_pool_id(source_id, storage_class, lease_term_ms)?;
    let member_key = (pool_id.to_string(), account_id.to_string());

    let state_view = app.state.view();
    let world = state_view.world();
    let source = world
        .soracloud_hf_sources()
        .get(&source_id)
        .cloned()
        .ok_or_else(|| {
            SoracloudError::not_found(format!(
                "hf source `{repo_id}@{resolved_revision}` not found in authoritative Soracloud state"
            ))
        })?;
    let pool = world
        .soracloud_hf_shared_lease_pools()
        .get(&pool_id)
        .cloned()
        .ok_or_else(|| {
            SoracloudError::conflict(format!(
                "hf shared lease pool for `{repo_id}@{resolved_revision}` is missing from authoritative Soracloud state"
            ))
        })?;
    let member = world
        .soracloud_hf_shared_lease_members()
        .get(&member_key)
        .cloned()
        .ok_or_else(|| {
            SoracloudError::conflict(format!(
                "hf shared lease membership for account `{account_id}` in pool `{pool_id}` is missing from authoritative state"
            ))
        })?;
    let event = latest_hf_shared_lease_audit_event_after(world, baseline.hf_shared_lease_max, |event| {
        event.pool_id == pool_id
            && event.account_id == *account_id
            && service_name.is_none_or(|service_name| event.service_name.as_deref() == Some(service_name))
            && apartment_name.is_none_or(|apartment_name| {
                event.apartment_name.as_deref() == Some(apartment_name)
            })
    })
    .cloned()
    .ok_or_else(|| {
        SoracloudError::conflict(format!(
            "authoritative hf shared-lease mutation for `{repo_id}@{resolved_revision}` account `{account_id}` was not observed after mutation"
        ))
    })?;
    let runtime_projection = authoritative_hf_runtime_projection(app, &source_id);
    let active_placement = world.soracloud_hf_placements().get(&pool_id).cloned();
    let placement = if event.action == SoraHfSharedLeaseActionV1::Renew {
        pool.queued_next_window
            .as_ref()
            .filter(|next_window| {
                next_window.sponsor_account_id == *account_id
                    && event.lease_expires_at_ms == next_window.window_expires_at_ms
            })
            .map(|next_window| next_window.planned_placement.clone())
            .or(active_placement.clone())
    } else {
        active_placement.clone()
    };

    let storage_base_fee = if event.action == SoraHfSharedLeaseActionV1::Renew {
        pool.queued_next_window
            .as_ref()
            .filter(|next_window| {
                next_window.sponsor_account_id == *account_id
                    && event.lease_expires_at_ms == next_window.window_expires_at_ms
            })
            .map_or_else(
                || pool.base_fee.clone(),
                |next_window| next_window.base_fee.clone(),
            )
    } else {
        pool.base_fee.clone()
    };

    Ok(HfSharedLeaseMutationResponse {
        schema_version: HF_SHARED_LEASE_STATUS_SCHEMA_VERSION_V1,
        action: event.action,
        source: source.clone(),
        runtime_projection: runtime_projection.clone(),
        pool: pool.clone(),
        member,
        placement: placement.clone(),
        latest_audit_event: Some(event),
        storage_base_fee,
        compute_reservation_fee: placement.as_ref().map_or_else(Quantity::zero, |placement| {
            placement.total_reservation_fee.clone()
        }),
        eligible_host_count: placement
            .as_ref()
            .map_or(0, |placement| placement.eligible_validator_count),
        warm_host_count: placement
            .as_ref()
            .map_or(0, |placement| placement.warm_host_count()),
        importer_pending: hf_importer_pending(&source, runtime_projection.as_ref()),
    })
}

pub(crate) fn authoritative_soracloud_sequence(app: &SharedAppState) -> u64 {
    let state_view = app.state.view();
    let world = state_view.world();
    [
        world
            .soracloud_service_audit_events()
            .iter()
            .map(|(sequence, _event)| *sequence)
            .max()
            .unwrap_or(0),
        world
            .soracloud_training_job_audit_events()
            .iter()
            .map(|(sequence, _event)| *sequence)
            .max()
            .unwrap_or(0),
        world
            .soracloud_model_weight_audit_events()
            .iter()
            .map(|(sequence, _event)| *sequence)
            .max()
            .unwrap_or(0),
        world
            .soracloud_model_artifact_audit_events()
            .iter()
            .map(|(sequence, _event)| *sequence)
            .max()
            .unwrap_or(0),
        world
            .soracloud_hf_shared_lease_audit_events()
            .iter()
            .map(|(sequence, _event)| *sequence)
            .max()
            .unwrap_or(0),
        world
            .soracloud_agent_apartment_audit_events()
            .iter()
            .map(|(sequence, _event)| *sequence)
            .max()
            .unwrap_or(0),
    ]
    .into_iter()
    .max()
    .unwrap_or(0)
    .saturating_add(1)
}

fn authoritative_agent_runtime_status(status: SoraAgentRuntimeStatusV1) -> AgentRuntimeStatus {
    match status {
        SoraAgentRuntimeStatusV1::Running => AgentRuntimeStatus::Running,
        SoraAgentRuntimeStatusV1::LeaseExpired => AgentRuntimeStatus::LeaseExpired,
    }
}

fn authoritative_agent_runtime_status_for_sequence(
    record: &SoraAgentApartmentRecordV1,
    sequence: u64,
) -> AgentRuntimeStatus {
    authoritative_agent_runtime_status(if sequence >= record.lease_expires_sequence {
        SoraAgentRuntimeStatusV1::LeaseExpired
    } else {
        record.status
    })
}

fn authoritative_agent_mailbox_message_entry(
    message: &SoraAgentMailboxMessageV1,
) -> AgentMailboxMessageEntry {
    AgentMailboxMessageEntry {
        message_id: message.message_id.clone(),
        from_apartment: message.from_apartment.clone(),
        channel: message.channel.clone(),
        payload: message.payload.clone(),
        payload_hash: message.payload_hash,
        enqueued_sequence: message.enqueued_sequence,
    }
}

fn authoritative_agent_allowlist_entry(
    rule: &SoraAgentArtifactAllowRuleV1,
) -> AgentAutonomyAllowlistEntry {
    AgentAutonomyAllowlistEntry {
        artifact_hash: rule.artifact_hash.clone(),
        provenance_hash: rule.provenance_hash.clone(),
        added_sequence: rule.added_sequence,
    }
}

fn authoritative_agent_runtime_receipt_record(
    receipt: &SoraRuntimeReceiptV1,
) -> AgentRuntimeReceiptRecord {
    AgentRuntimeReceiptRecord {
        receipt_id: receipt.receipt_id,
        service_name: receipt.service_name.to_string(),
        service_version: receipt.service_version.clone(),
        handler_name: receipt.handler_name.to_string(),
        handler_class: receipt.handler_class,
        request_commitment: receipt.request_commitment,
        result_commitment: receipt.result_commitment,
        certified_by: receipt.certified_by,
        emitted_sequence: receipt.emitted_sequence,
        placement_id: receipt.placement_id,
        selected_validator_account_id: receipt.selected_validator_account_id.clone(),
        selected_peer_id: receipt.selected_peer_id.clone(),
        journal_artifact_hash: receipt.journal_artifact_hash,
        checkpoint_artifact_hash: receipt.checkpoint_artifact_hash,
    }
}

fn authoritative_agent_execution_audit_record(
    event: &SoraAgentApartmentAuditEventV1,
) -> AgentAutonomyExecutionAuditRecord {
    AgentAutonomyExecutionAuditRecord {
        sequence: event.sequence,
        succeeded: event.succeeded.unwrap_or(false),
        result_commitment: event
            .result_commitment
            .expect("execution audit records must carry result commitments"),
        service_name: event.service_name.clone(),
        service_version: event.service_version.clone(),
        handler_name: event.handler_name.clone(),
        runtime_receipt_id: event.runtime_receipt_id,
        journal_artifact_hash: event.journal_artifact_hash,
        checkpoint_artifact_hash: event.checkpoint_artifact_hash,
        reason: event.reason.clone(),
    }
}

fn authoritative_uploaded_model_encryption_recipient(
    recipient: SoracloudUploadedModelEncryptionRecipient,
) -> SoraUploadedModelEncryptionRecipientV1 {
    SoraUploadedModelEncryptionRecipientV1 {
        schema_version: recipient.schema_version,
        key_id: recipient.key_id,
        key_version: recipient.key_version,
        kem: recipient.kem,
        aead: recipient.aead,
        public_key_bytes: recipient.public_key_bytes,
        public_key_fingerprint: recipient.public_key_fingerprint,
    }
}

fn authoritative_agent_runtime_receipt_for_run(
    world: &impl WorldReadOnly,
    run: &SoraAgentAutonomyRunRecordV1,
) -> Option<AgentRuntimeReceiptRecord> {
    world
        .soracloud_runtime_receipts()
        .iter()
        .filter_map(|(_receipt_id, receipt)| {
            (receipt.request_commitment == run.request_commitment).then_some(receipt)
        })
        .max_by(|left, right| {
            left.emitted_sequence
                .cmp(&right.emitted_sequence)
                .then_with(|| left.receipt_id.cmp(&right.receipt_id))
        })
        .map(authoritative_agent_runtime_receipt_record)
}

fn authoritative_agent_execution_audit_for_run(
    world: &impl WorldReadOnly,
    apartment_name: &str,
    run: &SoraAgentAutonomyRunRecordV1,
) -> Option<AgentAutonomyExecutionAuditRecord> {
    world
        .soracloud_agent_apartment_audit_events()
        .iter()
        .filter_map(|(_sequence, event)| {
            (event.action == SoraAgentApartmentActionV1::AutonomyRunExecuted
                && event.apartment_name.as_ref() == apartment_name
                && event.run_id.as_deref() == Some(run.run_id.as_str()))
            .then_some(event)
        })
        .max_by_key(|event| event.sequence)
        .map(authoritative_agent_execution_audit_record)
}

fn authoritative_agent_run_record(
    world: &impl WorldReadOnly,
    apartment_name: &str,
    record: &SoraAgentAutonomyRunRecordV1,
) -> AgentAutonomyRunRecord {
    AgentAutonomyRunRecord {
        run_id: record.run_id.clone(),
        artifact_hash: record.artifact_hash.clone(),
        provenance_hash: record.provenance_hash.clone(),
        budget_units: record.budget_units,
        run_label: record.run_label.clone(),
        workflow_input_json: record.workflow_input_json.clone(),
        approved_sequence: record.approved_sequence,
        authoritative_runtime_receipt: authoritative_agent_runtime_receipt_for_run(world, record),
        authoritative_execution_audit: authoritative_agent_execution_audit_for_run(
            world,
            apartment_name,
            record,
        ),
    }
}

fn authoritative_agent_runtime_recent_runs(
    app: &SharedAppState,
    apartment_name: &str,
) -> Vec<AgentRuntimeExecutionSummary> {
    let Some(runtime) = app.soracloud_runtime.as_ref() else {
        return Vec::new();
    };
    let state_view = app.state.view();
    let Some(record) = state_view
        .world()
        .soracloud_agent_apartments()
        .get(apartment_name)
        .cloned()
    else {
        return Vec::new();
    };
    record
        .autonomy_run_history
        .iter()
        .rev()
        .take(AGENT_AUTONOMY_RECENT_RUN_LIMIT)
        .filter_map(|run| {
            read_agent_runtime_execution_summary(
                runtime.state_dir().as_path(),
                apartment_name,
                &run.run_id,
            )
            .ok()
            .flatten()
        })
        .collect()
}

fn read_agent_runtime_execution_summary(
    state_dir: &std::path::Path,
    apartment_name: &str,
    run_id: &str,
) -> Result<Option<AgentRuntimeExecutionSummary>, SoracloudError> {
    let summary_path = state_dir
        .join("apartments")
        .join(sanitize_runtime_path_component(apartment_name))
        .join("runs")
        .join(sanitize_runtime_path_component(run_id))
        .join("execution_summary.json");
    let summary_bytes = match fs::read(&summary_path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(SoracloudError::internal(format!(
                "failed to read runtime execution summary {}: {error}",
                summary_path.display()
            )));
        }
    };
    let summary =
        norito::json::from_slice::<SoracloudApartmentAutonomyExecutionSummaryV1>(&summary_bytes)
            .map_err(|error| {
                SoracloudError::internal(format!(
                    "failed to decode runtime execution summary {}: {error}",
                    summary_path.display()
                ))
            })?;
    Ok(Some(AgentRuntimeExecutionSummary {
        apartment_name: summary.apartment_name,
        run_id: summary.run_id,
        service_name: summary.service_name,
        service_version: summary.service_version,
        handler_name: summary.handler_name,
        succeeded: summary.succeeded,
        result_commitment: summary.result_commitment,
        journal_artifact_hash: Hash::new(&summary_bytes),
        checkpoint_artifact_hash: summary.checkpoint_artifact_hash,
        runtime_receipt: summary
            .runtime_receipt
            .as_ref()
            .map(authoritative_agent_runtime_receipt_record),
        workflow_steps: summary
            .workflow_steps
            .iter()
            .map(|step| AgentRuntimeWorkflowStepSummary {
                step_index: step.step_index,
                step_id: step.step_id.clone(),
                request_commitment: step.request_commitment,
                result_commitment: step.result_commitment,
                runtime_receipt: step
                    .runtime_receipt
                    .as_ref()
                    .map(authoritative_agent_runtime_receipt_record),
                content_type: step.content_type.clone(),
                response_json: step.response_json.clone(),
                response_text: step.response_text.clone(),
            })
            .collect(),
        content_type: summary.content_type,
        response_json: summary.response_json,
        response_text: summary.response_text,
        error: summary.error,
    }))
}

fn sanitize_runtime_path_component(raw: &str) -> String {
    raw.chars()
        .map(|ch| match ch {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '-' | '_' | '.' => ch,
            _ => '_',
        })
        .collect()
}

fn authoritative_agent_status_entry(
    apartment_name: &str,
    record: &SoraAgentApartmentRecordV1,
    sequence: u64,
) -> AgentApartmentStatusEntry {
    AgentApartmentStatusEntry {
        apartment_name: apartment_name.to_owned(),
        manifest_hash: record.manifest_hash,
        status: authoritative_agent_runtime_status_for_sequence(record, sequence),
        lease_started_sequence: record.lease_started_sequence,
        lease_expires_sequence: record.lease_expires_sequence,
        lease_remaining_ticks: record.lease_expires_sequence.saturating_sub(sequence),
        restart_count: record.restart_count,
        state_quota_bytes: record.manifest.state_quota_bytes.get(),
        tool_capability_count: u32::try_from(record.manifest.tool_capabilities.len())
            .unwrap_or(u32::MAX),
        policy_capability_count: u32::try_from(record.manifest.policy_capabilities.len())
            .unwrap_or(u32::MAX),
        revoked_policy_capability_count: u32::try_from(record.revoked_policy_capabilities.len())
            .unwrap_or(u32::MAX),
        pending_wallet_request_count: u32::try_from(record.pending_wallet_requests.len())
            .unwrap_or(u32::MAX),
        pending_mailbox_message_count: u32::try_from(record.mailbox_queue.len())
            .unwrap_or(u32::MAX),
        autonomy_budget_ceiling_units: record.autonomy_budget_ceiling_units,
        autonomy_budget_remaining_units: record.autonomy_budget_remaining_units,
        artifact_allowlist_count: u32::try_from(record.artifact_allowlist.len())
            .unwrap_or(u32::MAX),
        autonomy_run_count: u32::try_from(record.autonomy_run_history.len()).unwrap_or(u32::MAX),
        process_generation: record.process_generation,
        process_started_sequence: record.process_started_sequence,
        last_active_sequence: record.last_active_sequence,
        last_checkpoint_sequence: record.last_checkpoint_sequence,
        checkpoint_count: record.checkpoint_count,
        persistent_state_total_bytes: record.persistent_state.total_bytes,
        persistent_state_key_count: u32::try_from(record.persistent_state.key_sizes.len())
            .unwrap_or(u32::MAX),
        spend_limit_count: u32::try_from(record.manifest.spend_limits.len()).unwrap_or(u32::MAX),
        upgrade_policy: record.manifest.upgrade_policy.clone(),
        last_restart_sequence: record.last_restart_sequence,
        last_restart_reason: record.last_restart_reason.clone(),
    }
}

fn authoritative_agent_status_response(
    app: &SharedAppState,
    apartment_name: Option<&str>,
) -> Result<AgentStatusResponse, SoracloudError> {
    let apartment_filter = apartment_name.map(parse_agent_apartment_name).transpose()?;
    let sequence = authoritative_soracloud_sequence(app);
    let state_view = app.state.view();
    let world = state_view.world();

    let mut apartments = world
        .soracloud_agent_apartments()
        .iter()
        .filter(|(apartment_name, _record)| {
            apartment_filter
                .as_ref()
                .is_none_or(|filter| filter.as_str() == apartment_name.as_str())
        })
        .map(|(apartment_name, record)| {
            authoritative_agent_status_entry(apartment_name, record, sequence)
        })
        .collect::<Vec<_>>();
    apartments.sort_by(|left, right| left.apartment_name.cmp(&right.apartment_name));

    Ok(AgentStatusResponse {
        schema_version: CONTROL_PLANE_SCHEMA_VERSION,
        apartment_count: u32::try_from(apartments.len()).unwrap_or(u32::MAX),
        event_count: u32::try_from(
            world
                .soracloud_agent_apartment_audit_events()
                .iter()
                .count(),
        )
        .unwrap_or(u32::MAX),
        apartments,
    })
}

fn authoritative_agent_mailbox_status_response(
    app: &SharedAppState,
    apartment_name: &str,
) -> Result<AgentMailboxStatusResponse, SoracloudError> {
    let apartment_name = parse_agent_apartment_name(apartment_name)?;
    let sequence = authoritative_soracloud_sequence(app);
    let state_view = app.state.view();
    let world = state_view.world();
    let record = world
        .soracloud_agent_apartments()
        .get(&apartment_name)
        .cloned()
        .ok_or_else(|| {
            SoracloudError::not_found(format!(
                "apartment `{apartment_name}` not found in authoritative Soracloud state"
            ))
        })?;
    let messages = record
        .mailbox_queue
        .iter()
        .map(authoritative_agent_mailbox_message_entry)
        .collect::<Vec<_>>();

    Ok(AgentMailboxStatusResponse {
        schema_version: CONTROL_PLANE_SCHEMA_VERSION,
        apartment_name,
        status: authoritative_agent_runtime_status_for_sequence(&record, sequence),
        pending_message_count: u32::try_from(messages.len()).unwrap_or(u32::MAX),
        event_count: u32::try_from(
            world
                .soracloud_agent_apartment_audit_events()
                .iter()
                .count(),
        )
        .unwrap_or(u32::MAX),
        messages,
    })
}

fn authoritative_agent_autonomy_status_response(
    app: &SharedAppState,
    apartment_name: &str,
) -> Result<AgentAutonomyStatusResponse, SoracloudError> {
    let apartment_name = parse_agent_apartment_name(apartment_name)?;
    let apartment_name_for_runs = apartment_name.clone();
    let sequence = authoritative_soracloud_sequence(app);
    let state_view = app.state.view();
    let world = state_view.world();
    let record = world
        .soracloud_agent_apartments()
        .get(&apartment_name)
        .cloned()
        .ok_or_else(|| {
            SoracloudError::not_found(format!(
                "apartment `{apartment_name}` not found in authoritative Soracloud state"
            ))
        })?;
    let runtime_recent_runs = authoritative_agent_runtime_recent_runs(app, apartment_name.as_ref());

    Ok(AgentAutonomyStatusResponse {
        apartment_name,
        sequence,
        status: authoritative_agent_runtime_status_for_sequence(&record, sequence),
        lease_expires_sequence: record.lease_expires_sequence,
        lease_remaining_ticks: record.lease_expires_sequence.saturating_sub(sequence),
        manifest_hash: record.manifest_hash,
        revoked_policy_capability_count: u32::try_from(record.revoked_policy_capabilities.len())
            .unwrap_or(u32::MAX),
        budget_ceiling_units: record.autonomy_budget_ceiling_units,
        budget_remaining_units: record.autonomy_budget_remaining_units,
        allowlist_count: u32::try_from(record.artifact_allowlist.len()).unwrap_or(u32::MAX),
        run_count: u32::try_from(record.autonomy_run_history.len()).unwrap_or(u32::MAX),
        process_generation: record.process_generation,
        process_started_sequence: record.process_started_sequence,
        last_active_sequence: record.last_active_sequence,
        last_checkpoint_sequence: record.last_checkpoint_sequence,
        checkpoint_count: record.checkpoint_count,
        persistent_state_total_bytes: record.persistent_state.total_bytes,
        persistent_state_key_count: u32::try_from(record.persistent_state.key_sizes.len())
            .unwrap_or(u32::MAX),
        allowlist: record
            .artifact_allowlist
            .values()
            .map(authoritative_agent_allowlist_entry)
            .collect(),
        recent_runs: record
            .autonomy_run_history
            .iter()
            .rev()
            .take(AGENT_AUTONOMY_RECENT_RUN_LIMIT)
            .map(|run| authoritative_agent_run_record(world, apartment_name_for_runs.as_ref(), run))
            .collect(),
        runtime_recent_runs,
    })
}

fn authoritative_ciphertext_query_response(
    app: &SharedAppState,
    request: SignedCiphertextQueryRequest,
) -> Result<CiphertextQueryResponse, SoracloudError> {
    verify_ciphertext_query_signature(&request)?;
    request.query.validate().map_err(|err| {
        SoracloudError::bad_request(format!("ciphertext query failed validation: {err}"))
    })?;

    let state_view = app.state.view();
    let world = state_view.world();
    let service_name = request.query.service_name.clone();
    let binding_name = request.query.binding_name.clone();
    let signer = request.provenance.signer.to_string();
    let query_hash = Hash::new(Encode::encode(&request.query));
    let limit = usize::from(request.query.max_results.get());

    let deployment = world
        .soracloud_service_deployments()
        .get(&service_name)
        .cloned()
        .ok_or_else(|| {
            SoracloudError::not_found(format!(
                "service `{service_name}` not found in authoritative Soracloud state"
            ))
        })?;
    let bundle = world
        .soracloud_service_revisions()
        .get(&(
            service_name.as_ref().to_owned(),
            deployment.current_service_version.clone(),
        ))
        .cloned()
        .ok_or_else(|| {
            SoracloudError::conflict(format!(
                "service `{service_name}` active revision `{}` is missing from authoritative state",
                deployment.current_service_version
            ))
        })?;
    let binding = bundle
        .service
        .state_bindings
        .iter()
        .find(|binding| binding.binding_name == binding_name)
        .ok_or_else(|| {
            SoracloudError::not_found(format!(
                "binding `{binding_name}` is not declared for service `{service_name}`"
            ))
        })?;
    if binding.encryption == SoraStateEncryptionV1::Plaintext {
        return Err(SoracloudError::conflict(format!(
            "binding `{binding_name}` is plaintext; ciphertext query interface is not applicable"
        )));
    }
    if !request
        .query
        .state_key_prefix
        .starts_with(&binding.key_prefix)
    {
        return Err(SoracloudError::conflict(format!(
            "query prefix `{}` is outside binding prefix `{}`",
            request.query.state_key_prefix, binding.key_prefix
        )));
    }

    let audit_log = authoritative_audit_log(app);
    let served_sequence = audit_log
        .iter()
        .map(|event| event.sequence)
        .max()
        .unwrap_or(0);
    let anchor_hash = audit_anchor_hash(&audit_log, served_sequence);
    let mut rows = Vec::new();
    let mut truncated = false;

    for ((stored_service, stored_binding, state_key), entry) in
        world.soracloud_service_state_entries().iter()
    {
        if stored_service != service_name.as_ref() || stored_binding != binding_name.as_ref() {
            continue;
        }
        if entry.encryption == SoraStateEncryptionV1::Plaintext {
            continue;
        }
        if !state_key.starts_with(&request.query.state_key_prefix) {
            continue;
        }
        if rows.len() >= limit {
            truncated = true;
            break;
        }

        let runtime_record = CiphertextRuntimeRecord {
            encryption: entry.encryption,
            payload_bytes: entry.payload_bytes.get(),
            commitment: entry.payload_commitment,
            last_update_sequence: entry.last_update_sequence,
            governance_tx_hash: entry.governance_tx_hash,
            source_action: audit_action_to_control_plane_action(entry.source_action),
        };
        let proof = if request.query.include_proof {
            Some(build_ciphertext_inclusion_proof(
                &audit_log,
                service_name.as_ref(),
                binding_name.as_ref(),
                state_key,
                &runtime_record,
                served_sequence,
                anchor_hash,
            ))
        } else {
            None
        };
        rows.push(CiphertextQueryResultItemV1 {
            binding_name: binding_name.clone(),
            state_key: match request.query.metadata_level {
                CiphertextQueryMetadataLevelV1::Minimal => None,
                CiphertextQueryMetadataLevelV1::Standard => Some(state_key.clone()),
            },
            state_key_digest: derive_state_key_digest(
                service_name.as_ref(),
                binding_name.as_ref(),
                state_key,
            ),
            payload_bytes: entry.payload_bytes,
            ciphertext_commitment: entry.payload_commitment,
            encryption: entry.encryption,
            last_update_sequence: entry.last_update_sequence,
            governance_tx_hash: entry.governance_tx_hash,
            proof,
        });
    }

    let response = CiphertextQueryResponseV1 {
        schema_version: CIPHERTEXT_QUERY_RESPONSE_VERSION_V1,
        query_hash,
        service_name,
        binding_name,
        metadata_level: request.query.metadata_level,
        served_sequence,
        result_count: u16::try_from(rows.len()).unwrap_or(u16::MAX),
        truncated,
        results: rows,
    };
    response.validate().map_err(|err| {
        SoracloudError::internal(format!(
            "ciphertext query response validation failed unexpectedly: {err}"
        ))
    })?;

    Ok(CiphertextQueryResponse {
        action: SoracloudAction::CiphertextQuery,
        response,
        signed_by: signer,
    })
}

fn authoritative_health_compliance_report(
    app: &SharedAppState,
    service_name: Option<&str>,
    jurisdiction_tag: Option<&str>,
    limit: usize,
) -> Result<HealthComplianceReportResponse, SoracloudError> {
    let service_name = service_name
        .map(|literal| {
            literal
                .parse::<Name>()
                .map(|name| name.to_string())
                .map_err(|err| SoracloudError::bad_request(format!("invalid service_name: {err}")))
        })
        .transpose()?;
    let limit = limit.max(1).min(MAX_HEALTH_COMPLIANCE_LIMIT);
    let audit_log = authoritative_audit_log(app);
    let generated_at_sequence = audit_log
        .iter()
        .map(|event| event.sequence)
        .max()
        .unwrap_or(0);

    let access_events = audit_log
        .iter()
        .filter(|event| event.action == SoracloudAction::DecryptionRequest)
        .filter(|event| {
            service_name
                .as_deref()
                .is_none_or(|filter| filter == event.service_name.as_str())
        })
        .filter(|event| {
            jurisdiction_tag.is_none_or(|filter| event.jurisdiction_tag.as_deref() == Some(filter))
        })
        .collect::<Vec<_>>();

    let total_access_events = u32::try_from(access_events.len()).unwrap_or(u32::MAX);
    let break_glass_events = u32::try_from(
        access_events
            .iter()
            .filter(|event| event.break_glass.unwrap_or(false))
            .count(),
    )
    .unwrap_or(u32::MAX);
    let non_break_glass_events = total_access_events.saturating_sub(break_glass_events);
    let consent_evidence_present_events = u32::try_from(
        access_events
            .iter()
            .filter(|event| event.consent_evidence_hash.is_some())
            .count(),
    )
    .unwrap_or(u32::MAX);
    let consent_evidence_coverage_bps = if total_access_events == 0 {
        0
    } else {
        let numerator = u128::from(consent_evidence_present_events).saturating_mul(10_000);
        let denominator = u128::from(total_access_events);
        u16::try_from(numerator / denominator).unwrap_or(u16::MAX)
    };

    let recent_access_events = access_events
        .iter()
        .rev()
        .take(limit)
        .map(|event| HealthAccessAuditEntry {
            sequence: event.sequence,
            service_name: event.service_name.clone(),
            binding_name: event.binding_name.clone().unwrap_or_default(),
            state_key: event.state_key.clone().unwrap_or_default(),
            policy_name: event.policy_name.clone().unwrap_or_default(),
            jurisdiction_tag: event.jurisdiction_tag.clone().unwrap_or_default(),
            consent_evidence_hash: event.consent_evidence_hash,
            break_glass: event.break_glass.unwrap_or(false),
            break_glass_reason: event.break_glass_reason.clone(),
            governance_tx_hash: event.governance_tx_hash.unwrap_or_else(|| {
                Hash::new(Encode::encode(&(
                    "soracloud.health_compliance.synthetic_governance_hash.v1",
                    event.sequence,
                    event.service_name.as_str(),
                )))
            }),
            signed_by: event.signed_by.clone(),
        })
        .collect::<Vec<_>>();

    let mut jurisdiction_stats_acc: BTreeMap<String, (u32, u32)> = BTreeMap::new();
    for event in &access_events {
        let tag = event.jurisdiction_tag.clone().unwrap_or_default();
        let entry = jurisdiction_stats_acc.entry(tag).or_insert((0, 0));
        entry.0 = entry.0.saturating_add(1);
        if event.break_glass.unwrap_or(false) {
            entry.1 = entry.1.saturating_add(1);
        }
    }
    let jurisdiction_stats = jurisdiction_stats_acc
        .into_iter()
        .map(
            |(jurisdiction_tag, (access_event_count, break_glass_event_count))| {
                HealthJurisdictionStat {
                    jurisdiction_tag,
                    access_event_count,
                    break_glass_event_count,
                }
            },
        )
        .collect::<Vec<_>>();

    let mut policy_history_acc: BTreeMap<(String, String, String), HealthPolicyDiffEntry> =
        BTreeMap::new();
    for event in &access_events {
        let Some(policy_name) = event.policy_name.clone() else {
            continue;
        };
        let Some(policy_snapshot_hash) = event.policy_snapshot_hash else {
            continue;
        };
        let jurisdiction = event.jurisdiction_tag.clone().unwrap_or_default();
        let key = (
            policy_name.clone(),
            jurisdiction.clone(),
            policy_snapshot_hash.to_string(),
        );
        let entry = policy_history_acc
            .entry(key)
            .or_insert(HealthPolicyDiffEntry {
                policy_name,
                jurisdiction_tag: jurisdiction,
                policy_snapshot_hash,
                first_seen_sequence: event.sequence,
                last_seen_sequence: event.sequence,
                event_count: 0,
            });
        entry.first_seen_sequence = entry.first_seen_sequence.min(event.sequence);
        entry.last_seen_sequence = entry.last_seen_sequence.max(event.sequence);
        entry.event_count = entry.event_count.saturating_add(1);
    }
    let mut policy_diff_history = policy_history_acc.into_values().collect::<Vec<_>>();
    policy_diff_history.sort_by(|left, right| {
        right
            .last_seen_sequence
            .cmp(&left.last_seen_sequence)
            .then_with(|| left.policy_name.cmp(&right.policy_name))
            .then_with(|| left.jurisdiction_tag.cmp(&right.jurisdiction_tag))
    });
    if policy_diff_history.len() > limit {
        policy_diff_history.truncate(limit);
    }

    let state_view = app.state.view();
    let world = state_view.world();
    let mut data_flow_services = BTreeSet::new();
    if let Some(service_name) = service_name.clone() {
        data_flow_services.insert(service_name);
    } else {
        for event in &access_events {
            data_flow_services.insert(event.service_name.clone());
        }
    }
    let mut data_flow_attestations = Vec::new();
    for service_name in data_flow_services {
        let Ok(service_id) = service_name.parse::<Name>() else {
            continue;
        };
        let Some(deployment) = world.soracloud_service_deployments().get(&service_id) else {
            continue;
        };
        let Some(bundle) = world.soracloud_service_revisions().get(&(
            service_name.clone(),
            deployment.current_service_version.clone(),
        )) else {
            continue;
        };
        for binding in &bundle.service.state_bindings {
            if binding.encryption == SoraStateEncryptionV1::Plaintext {
                continue;
            }
            data_flow_attestations.push(HealthDataFlowAttestation {
                service_name: service_name.clone(),
                current_version: deployment.current_service_version.clone(),
                binding_name: binding.binding_name.to_string(),
                key_prefix: binding.key_prefix.clone(),
                encryption: binding.encryption,
                mutability: binding.mutability,
            });
        }
    }

    Ok(HealthComplianceReportResponse {
        schema_version: HEALTH_COMPLIANCE_REPORT_VERSION_V1,
        service_name,
        jurisdiction_tag: jurisdiction_tag.map(ToOwned::to_owned),
        generated_at_sequence,
        total_access_events,
        break_glass_events,
        non_break_glass_events,
        consent_evidence_present_events,
        consent_evidence_coverage_bps,
        recent_access_events,
        jurisdiction_stats,
        data_flow_attestations,
        policy_diff_history,
    })
}

fn deployment_bundle_to_control_plane_revision(
    deployment: &SoraServiceDeploymentStateV1,
    bundle: &SoraDeploymentBundleV1,
    latest_audit: Option<&SoraServiceAuditEventV1>,
    public_discovery: Option<&SoracloudPublicServiceDiscoveryV1>,
) -> ControlPlaneServiceRevision {
    let host_admission = admit_scr_host_bundle(bundle).ok();
    let route = bundle.service.route.as_ref();
    let network = host_admission
        .as_ref()
        .map(|admission| admission.network.clone())
        .unwrap_or_else(|| bundle.container.capabilities.network.clone());
    let sandbox_profile_hash = host_admission
        .as_ref()
        .map(|admission| admission.sandbox_profile_hash)
        .unwrap_or_else(|| bundle.container_manifest_hash());

    ControlPlaneServiceRevision {
        sequence: latest_audit.map_or(deployment.process_started_sequence, |event| event.sequence),
        action: latest_audit
            .map(|event| audit_action_to_control_plane_action(event.action))
            .unwrap_or(SoracloudAction::Deploy),
        service_version: bundle.service.service_version.clone(),
        service_manifest_hash: bundle.service_manifest_hash(),
        container_manifest_hash: bundle.container_manifest_hash(),
        replicas: bundle.service.replicas.get(),
        execution_plane: bundle.service.execution_plane,
        route_host: route.map(|route| route.host.clone()),
        route_path_prefix: route.map(|route| route.path_prefix.clone()),
        base_url: bundle_base_url(bundle),
        healthcheck_url: bundle_healthcheck_url(bundle),
        public_discovery_content_cid: public_discovery.map(|entry| entry.content_cid.clone()),
        public_discovery_url: public_discovery.map(|entry| entry.public_discovery_url.clone()),
        public_discovery_cid_host_url: public_discovery
            .map(|entry| entry.public_discovery_cid_host_url.clone()),
        state_binding_count: u32::try_from(bundle.service.state_bindings.len()).unwrap_or(u32::MAX),
        state_bindings: bundle.service.state_bindings.clone(),
        lease_volumes: bundle.service.lease_volumes.clone(),
        allow_model_inference: bundle.container.capabilities.allow_model_inference,
        allow_model_training: bundle.container.capabilities.allow_model_training,
        runtime: bundle.container.runtime,
        allow_wallet_signing: bundle.container.capabilities.allow_wallet_signing,
        allow_state_writes: bundle.container.capabilities.allow_state_writes,
        network,
        cpu_millis: bundle.container.resources.cpu_millis.get(),
        memory_bytes: bundle.container.resources.memory_bytes.get(),
        ephemeral_storage_bytes: bundle.container.resources.ephemeral_storage_bytes.get(),
        max_open_files: bundle.container.resources.max_open_files.get(),
        max_tasks: bundle.container.resources.max_tasks.get(),
        start_grace_secs: bundle.container.lifecycle.start_grace_secs.get(),
        stop_grace_secs: bundle.container.lifecycle.stop_grace_secs.get(),
        healthcheck_path: bundle.container.lifecycle.healthcheck_path.clone(),
        required_config_names: bundle.container.required_config_names.clone(),
        required_secret_names: bundle.container.required_secret_names.clone(),
        config_exports: bundle.container.config_exports.clone(),
        sandbox_profile_hash,
        process_generation: deployment.process_generation,
        process_started_sequence: deployment.process_started_sequence,
        signed_by: latest_audit
            .map(|event| event.signer.to_string())
            .unwrap_or_else(|| "<unknown>".to_string()),
    }
}

pub(crate) fn resolve_public_local_read_route(
    app: &SharedAppState,
    host: &str,
    request_path: &str,
) -> Option<LocalReadRouteMatch> {
    let normalized_host = normalize_public_route_host(host);
    if normalized_host.is_empty() {
        return None;
    }
    let normalized_path = normalize_public_route_path(request_path);
    let state_view = app.state.view();
    let world = state_view.world();
    let mut best_match: Option<(usize, LocalReadRouteMatch)> = None;

    for (service_id, deployment) in world.soracloud_service_deployments().iter() {
        let service_name = service_id.to_string();
        let Some(bundle) = world.soracloud_service_revisions().get(&(
            service_name.clone(),
            deployment.current_service_version.clone(),
        )) else {
            continue;
        };
        if bundle.service.execution_plane != SoraServiceExecutionPlaneV1::DeterministicService
            || !bundle.container.runtime.is_deterministic()
        {
            continue;
        }
        let Some(route) = bundle.service.route.as_ref() else {
            continue;
        };
        if route.visibility != iroha_data_model::soracloud::SoraRouteVisibilityV1::Public {
            continue;
        }
        if !route.host.eq_ignore_ascii_case(normalized_host) {
            continue;
        }

        for handler in &bundle.service.handlers {
            let handler_class = match handler.class {
                iroha_data_model::soracloud::SoraServiceHandlerClassV1::Asset => {
                    SoracloudLocalReadKind::Asset
                }
                iroha_data_model::soracloud::SoraServiceHandlerClassV1::Query => {
                    SoracloudLocalReadKind::Query
                }
                iroha_data_model::soracloud::SoraServiceHandlerClassV1::Update
                | iroha_data_model::soracloud::SoraServiceHandlerClassV1::PrivateUpdate => {
                    continue;
                }
            };
            let full_route = join_public_route_paths(
                route.path_prefix.as_str(),
                handler.route_path.as_deref().unwrap_or("/"),
            );
            let Some(handler_path) = split_public_handler_path(normalized_path, &full_route) else {
                continue;
            };
            let route_len = full_route.len();
            let route_match = LocalReadRouteMatch {
                service_name: service_name.clone(),
                service_version: deployment.current_service_version.clone(),
                handler_name: handler.handler_name.to_string(),
                handler_class,
                handler_path,
            };
            let replace = best_match.as_ref().is_none_or(|(best_len, best)| {
                route_len > *best_len
                    || (route_len == *best_len
                        && (
                            route_match.service_name.as_str(),
                            route_match.service_version.as_str(),
                            route_match.handler_name.as_str(),
                        ) < (
                            best.service_name.as_str(),
                            best.service_version.as_str(),
                            best.handler_name.as_str(),
                        ))
            });
            if replace {
                best_match = Some((route_len, route_match));
            }
        }
    }

    best_match.map(|(_route_len, route_match)| route_match)
}

fn public_method_supports_handler(
    request_method: &str,
    handler_class: iroha_data_model::soracloud::SoraServiceHandlerClassV1,
) -> bool {
    if request_method.eq_ignore_ascii_case("GET") || request_method.eq_ignore_ascii_case("HEAD") {
        matches!(
            handler_class,
            iroha_data_model::soracloud::SoraServiceHandlerClassV1::Asset
                | iroha_data_model::soracloud::SoraServiceHandlerClassV1::Query
        )
    } else {
        matches!(
            handler_class,
            iroha_data_model::soracloud::SoraServiceHandlerClassV1::Update
                | iroha_data_model::soracloud::SoraServiceHandlerClassV1::PrivateUpdate
        )
    }
}

pub(crate) fn resolve_public_route(
    app: &SharedAppState,
    host: &str,
    request_method: &str,
    request_path: &str,
) -> Option<PublicRouteMatch> {
    let normalized_host = normalize_public_route_host(host);
    if normalized_host.is_empty() {
        return None;
    }
    let normalized_path = normalize_public_route_path(request_path);
    let state_view = app.state.view();
    let world = state_view.world();
    let current_sequence = current_soracloud_service_sequence(world);
    let mut best_match: Option<(usize, PublicRouteMatch, (String, String, String))> = None;

    for (service_id, deployment) in world.soracloud_service_deployments().iter() {
        let service_name = service_id.to_string();
        let Some(bundle) = world.soracloud_service_revisions().get(&(
            service_name.clone(),
            deployment.current_service_version.clone(),
        )) else {
            continue;
        };
        let Some(route) = bundle.service.route.as_ref() else {
            continue;
        };
        if route.visibility != iroha_data_model::soracloud::SoraRouteVisibilityV1::Public {
            continue;
        }
        if !route.host.eq_ignore_ascii_case(normalized_host) {
            continue;
        }

        if bundle.service.execution_plane == SoraServiceExecutionPlaneV1::HttpService {
            if !deployment
                .hosted_service_lease_active_at(current_sequence)
                .unwrap_or(false)
                || deployment
                    .lease_volume_states
                    .iter()
                    .any(|volume| !volume.is_active_at(current_sequence))
            {
                continue;
            }
            if bundle.container.runtime
                != iroha_data_model::soracloud::SoraContainerRuntimeV1::Inrou
            {
                continue;
            }
            let Some(request_path) =
                split_public_handler_path(normalized_path, route.path_prefix.as_str())
            else {
                continue;
            };
            let route_len = route.path_prefix.len();
            let route_match = PublicRouteMatch::HostedHttp(HostedHttpRouteMatch {
                service_name: service_name.clone(),
                service_version: deployment.current_service_version.clone(),
                request_path,
            });
            let sort_key = (
                service_name.clone(),
                deployment.current_service_version.clone(),
                String::new(),
            );
            let replace = best_match
                .as_ref()
                .is_none_or(|(best_len, _, best_sort_key)| {
                    route_len > *best_len || (route_len == *best_len && sort_key < *best_sort_key)
                });
            if replace {
                best_match = Some((route_len, route_match, sort_key));
            }
            continue;
        }

        if !bundle.container.runtime.is_deterministic() {
            continue;
        }

        for handler in &bundle.service.handlers {
            if !public_method_supports_handler(request_method, handler.class) {
                continue;
            }
            let local_read_kind = match handler.class {
                iroha_data_model::soracloud::SoraServiceHandlerClassV1::Asset => {
                    Some(SoracloudLocalReadKind::Asset)
                }
                iroha_data_model::soracloud::SoraServiceHandlerClassV1::Query => {
                    Some(SoracloudLocalReadKind::Query)
                }
                iroha_data_model::soracloud::SoraServiceHandlerClassV1::Update
                | iroha_data_model::soracloud::SoraServiceHandlerClassV1::PrivateUpdate => None,
            };
            let full_route = join_public_route_paths(
                route.path_prefix.as_str(),
                handler.route_path.as_deref().unwrap_or("/"),
            );
            let Some(handler_path) = split_public_handler_path(normalized_path, &full_route) else {
                continue;
            };
            let route_len = full_route.len();
            let route_match = match local_read_kind {
                Some(handler_class) => PublicRouteMatch::LocalRead(LocalReadRouteMatch {
                    service_name: service_name.clone(),
                    service_version: deployment.current_service_version.clone(),
                    handler_name: handler.handler_name.to_string(),
                    handler_class,
                    handler_path,
                }),
                None => PublicRouteMatch::OrderedMailbox(OrderedMailboxRouteMatch {
                    service_name: service_name.clone(),
                    service_version: deployment.current_service_version.clone(),
                    handler_name: handler.handler_name.to_string(),
                    handler_class: handler.class,
                    handler_path,
                    deployment: deployment.clone(),
                    bundle: bundle.clone(),
                    handler: handler.clone(),
                }),
            };
            let sort_key = (
                service_name.clone(),
                deployment.current_service_version.clone(),
                handler.handler_name.to_string(),
            );
            let replace = best_match
                .as_ref()
                .is_none_or(|(best_len, _, best_sort_key)| {
                    route_len > *best_len || (route_len == *best_len && sort_key < *best_sort_key)
                });
            if replace {
                best_match = Some((route_len, route_match, sort_key));
            }
        }
    }

    best_match.map(|(_route_len, route_match, _)| route_match)
}

fn normalize_public_route_host(host: &str) -> &str {
    host.trim()
        .trim_end_matches('.')
        .split(':')
        .next()
        .unwrap_or_default()
        .trim()
}

fn normalize_public_route_path(path: &str) -> &str {
    if path.is_empty() { "/" } else { path }
}

fn join_public_route_paths(prefix: &str, handler_path: &str) -> String {
    let prefix = normalize_public_route_path(prefix).trim_end_matches('/');
    let handler_path = normalize_public_route_path(handler_path).trim_start_matches('/');
    match (prefix.is_empty(), handler_path.is_empty()) {
        (true, true) => "/".to_owned(),
        (true, false) => format!("/{handler_path}"),
        (false, true) => prefix.to_owned(),
        (false, false) => format!("{prefix}/{handler_path}"),
    }
}

fn split_public_handler_path(request_path: &str, full_route: &str) -> Option<String> {
    if full_route == "/" {
        return Some(request_path.to_owned());
    }
    if request_path == full_route {
        return Some("/".to_owned());
    }
    if request_path.starts_with(full_route)
        && request_path
            .as_bytes()
            .get(full_route.len())
            .is_some_and(|separator| *separator == b'/')
    {
        return Some(request_path[full_route.len()..].to_owned());
    }
    None
}

fn current_soracloud_service_sequence(world: &impl WorldReadOnly) -> u64 {
    world
        .soracloud_service_audit_events()
        .iter()
        .map(|(sequence, _event)| *sequence)
        .max()
        .unwrap_or(0)
}

pub(crate) fn control_plane_snapshot(
    app: &SharedAppState,
    service_name: Option<&str>,
    audit_limit: usize,
) -> Result<ControlPlaneSnapshot, NumericOperationError> {
    let state_view = app.state.view();
    let world = state_view.world();
    let current_sequence = current_soracloud_service_sequence(world);
    let mut services = Vec::new();

    for (service_id, deployment) in world.soracloud_service_deployments().iter() {
        let service_label = service_id.to_string();
        if service_name.is_some_and(|filter| filter != service_label) {
            continue;
        }

        let revision_key = (
            service_label.clone(),
            deployment.current_service_version.clone(),
        );
        let current_bundle = world
            .soracloud_service_revisions()
            .get(&revision_key)
            .cloned();
        let current_public_discovery = authoritative_public_service_discovery_for_version(
            deployment,
            deployment.current_service_version.as_str(),
        )
        .ok()
        .flatten();
        let latest_audit = world
            .soracloud_service_audit_events()
            .iter()
            .filter(|(_sequence, event)| {
                &event.service_name == service_id
                    && matches!(
                        event.action,
                        SoraServiceLifecycleActionV1::Deploy
                            | SoraServiceLifecycleActionV1::Upgrade
                            | SoraServiceLifecycleActionV1::Rollout
                            | SoraServiceLifecycleActionV1::Rollback
                    )
            })
            .map(|(_sequence, event)| event)
            .max_by_key(|event| event.sequence);

        let service_lease_status = deployment.hosted_service_lease_status_at(current_sequence)?;
        let remaining_runtime_balance =
            deployment.hosted_service_remaining_balance(current_sequence)?;
        services.push(ControlPlaneServiceSnapshot {
            service_name: service_label,
            current_version: deployment.current_service_version.clone(),
            revision_count: deployment.revision_count,
            config_generation: deployment.config_generation,
            secret_generation: deployment.secret_generation,
            config_entry_count: u32::try_from(deployment.service_configs.len()).unwrap_or(u32::MAX),
            secret_entry_count: u32::try_from(deployment.service_secrets.len()).unwrap_or(u32::MAX),
            quota_class: deployment
                .service_lease
                .as_ref()
                .map(|lease| lease.quota_class.clone()),
            service_lease_status,
            lease_expires_sequence: deployment
                .service_lease
                .as_ref()
                .map(|lease| lease.lease_expires_sequence),
            prepaid_runtime_balance: deployment
                .service_lease
                .as_ref()
                .map(|lease| lease.prepaid_runtime_balance.clone()),
            remaining_runtime_balance,
            public_discovery_content_cid: current_public_discovery
                .as_ref()
                .map(|entry| entry.content_cid.clone()),
            public_discovery_url: current_public_discovery
                .as_ref()
                .map(|entry| entry.public_discovery_url.clone()),
            public_discovery_cid_host_url: current_public_discovery
                .as_ref()
                .map(|entry| entry.public_discovery_cid_host_url.clone()),
            latest_revision: current_bundle.as_ref().map(|bundle| {
                deployment_bundle_to_control_plane_revision(
                    deployment,
                    bundle,
                    latest_audit,
                    current_public_discovery.as_ref(),
                )
            }),
            active_rollout: deployment
                .active_rollout
                .as_ref()
                .map(rollout_state_to_runtime_state),
            last_rollout: deployment
                .last_rollout
                .as_ref()
                .map(rollout_state_to_runtime_state),
        });
    }

    let limit = audit_limit.max(1).min(MAX_AUDIT_LIMIT);
    let mut recent_audit_events = world
        .soracloud_service_audit_events()
        .iter()
        .filter(|(_sequence, event)| {
            service_name.is_none_or(|filter| filter == event.service_name.as_ref())
        })
        .map(|(_sequence, event)| audit_event_to_control_plane_audit_event(event))
        .collect::<Vec<_>>();
    recent_audit_events.sort_by_key(|event| std::cmp::Reverse(event.sequence));
    recent_audit_events.truncate(limit);

    Ok(ControlPlaneSnapshot {
        schema_version: CONTROL_PLANE_SCHEMA_VERSION,
        service_count: u32::try_from(services.len()).unwrap_or(u32::MAX),
        audit_event_count: u32::try_from(world.soracloud_service_audit_events().iter().count())
            .unwrap_or(u32::MAX),
        services,
        recent_audit_events,
    })
}

fn authoritative_app_infra_status_response(
    app: &SharedAppState,
    app_name: Option<&str>,
    audit_limit: usize,
) -> Result<AppInfraStatusResponse, SoracloudError> {
    let app_filter = app_name
        .map(str::parse::<Name>)
        .transpose()
        .map_err(|err| SoracloudError::bad_request(format!("invalid app_name: {err}")))?;
    let state_view = app.state.view();
    let world = state_view.world();
    let mut apps = world
        .soracloud_app_infra_states()
        .iter()
        .filter(|(_name, state)| {
            app_filter
                .as_ref()
                .is_none_or(|filter| filter == &state.app_name)
        })
        .map(|(_name, state)| state.clone())
        .collect::<Vec<_>>();
    apps.sort_by(|left, right| left.app_name.as_ref().cmp(right.app_name.as_ref()));
    if app_filter.is_some() && apps.is_empty() {
        return Err(SoracloudError::not_found(format!(
            "app `{}` not found in authoritative Soracloud app infra state",
            app_name.unwrap_or_default()
        )));
    }

    let limit = audit_limit.max(1).min(MAX_AUDIT_LIMIT);
    let mut recent_audit_events = world
        .soracloud_app_infra_audit_events()
        .iter()
        .filter(|(_sequence, event)| {
            app_filter
                .as_ref()
                .is_none_or(|filter| filter == &event.app_name)
        })
        .map(|(_sequence, event)| event.clone())
        .collect::<Vec<_>>();
    recent_audit_events.sort_by_key(|event| std::cmp::Reverse(event.sequence));
    recent_audit_events.truncate(limit);

    Ok(AppInfraStatusResponse {
        schema_version: CONTROL_PLANE_SCHEMA_VERSION,
        app_count: u32::try_from(apps.len()).unwrap_or(u32::MAX),
        audit_event_count: u32::try_from(world.soracloud_app_infra_audit_events().iter().count())
            .unwrap_or(u32::MAX),
        apps,
        recent_audit_events,
    })
}

enum Mutation {
    Rollback(SignedRollbackRequest),
    Rollout(SignedRolloutAdvanceRequest),
    State(SignedStateMutationRequest),
    ConfigSet(SignedServiceConfigSetRequest),
    ConfigDelete(SignedServiceConfigDeleteRequest),
    SecretSet(SignedServiceSecretSetRequest),
    SecretDelete(SignedServiceSecretDeleteRequest),
    FheJob(Box<SignedFheJobRunRequest>),
    Decryption(SignedDecryptionRequest),
    HealthAccess(SignedDecryptionRequest),
    TrainingStart(SignedTrainingJobStartRequest),
    TrainingCheckpoint(SignedTrainingJobCheckpointRequest),
    TrainingRetry(SignedTrainingJobRetryRequest),
    WeightRegister(SignedModelWeightRegisterRequest),
    WeightPromote(SignedModelWeightPromoteRequest),
    WeightRollback(SignedModelWeightRollbackRequest),
    ArtifactRegister(SignedModelArtifactRegisterRequest),
    HostAdvertise(SignedModelHostAdvertiseRequest),
    HostHeartbeat(SignedModelHostHeartbeatRequest),
    HostWithdraw(SignedModelHostWithdrawRequest),
    HfLeaseLeave(SignedHfLeaseLeaveRequest),
    AgentDeploy(SignedAgentDeployRequest),
    AgentLeaseRenew(SignedAgentLeaseRenewRequest),
    AgentRestart(SignedAgentRestartRequest),
    AgentWalletSpend(SignedAgentWalletSpendRequest),
    AgentWalletApprove(SignedAgentWalletApproveRequest),
    AgentPolicyRevoke(SignedAgentPolicyRevokeRequest),
    AgentMessageSend(SignedAgentMessageSendRequest),
    AgentMessageAck(SignedAgentMessageAckRequest),
    AgentArtifactAllow(SignedAgentArtifactAllowRequest),
    AgentAutonomyRun(SignedAgentAutonomyRunRequest),
}

impl Mutation {
    fn endpoint(&self) -> &'static str {
        match self {
            Self::Rollback(_) => "v1/soracloud/rollback",
            Self::Rollout(_) => "v1/soracloud/rollout",
            Self::State(_) => "v1/soracloud/state/mutate",
            Self::ConfigSet(_) => "v1/soracloud/service/config/set",
            Self::ConfigDelete(_) => "v1/soracloud/service/config/delete",
            Self::SecretSet(_) => "v1/soracloud/service/secret/set",
            Self::SecretDelete(_) => "v1/soracloud/service/secret/delete",
            Self::FheJob(_) => "v1/soracloud/fhe/job/run",
            Self::Decryption(_) => "v1/soracloud/decrypt/request",
            Self::HealthAccess(_) => "v1/soracloud/health/access/request",
            Self::TrainingStart(_) => "v1/soracloud/training/job/start",
            Self::TrainingCheckpoint(_) => "v1/soracloud/training/job/checkpoint",
            Self::TrainingRetry(_) => "v1/soracloud/training/job/retry",
            Self::WeightRegister(_) => "v1/soracloud/model/weight/register",
            Self::WeightPromote(_) => "v1/soracloud/model/weight/promote",
            Self::WeightRollback(_) => "v1/soracloud/model/weight/rollback",
            Self::ArtifactRegister(_) => "v1/soracloud/model/artifact/register",
            Self::HostAdvertise(_) => "v1/soracloud/model-host/advertise",
            Self::HostHeartbeat(_) => "v1/soracloud/model-host/heartbeat",
            Self::HostWithdraw(_) => "v1/soracloud/model-host/withdraw",
            Self::HfLeaseLeave(_) => "v1/soracloud/hf/lease/leave",
            Self::AgentDeploy(_) => "v1/soracloud/agent/deploy",
            Self::AgentLeaseRenew(_) => "v1/soracloud/agent/lease/renew",
            Self::AgentRestart(_) => "v1/soracloud/agent/restart",
            Self::AgentWalletSpend(_) => "v1/soracloud/agent/wallet/spend",
            Self::AgentWalletApprove(_) => "v1/soracloud/agent/wallet/approve",
            Self::AgentPolicyRevoke(_) => "v1/soracloud/agent/policy/revoke",
            Self::AgentMessageSend(_) => "v1/soracloud/agent/message/send",
            Self::AgentMessageAck(_) => "v1/soracloud/agent/message/ack",
            Self::AgentArtifactAllow(_) => "v1/soracloud/agent/autonomy/allow",
            Self::AgentAutonomyRun(_) => "v1/soracloud/agent/autonomy/run",
        }
    }

    fn verified_signer(
        &self,
        headers: &HeaderMap,
    ) -> Result<SoracloudMutationSigner, SoracloudError> {
        let (provenance, payload, error) = match self {
            Self::Rollback(request) => (
                &request.provenance,
                encode_rollback_signature_payload(&request.payload),
                "rollback provenance signature verification failed",
            ),
            Self::Rollout(request) => (
                &request.provenance,
                encode_rollout_signature_payload(&request.payload),
                "rollout provenance signature verification failed",
            ),
            Self::State(request) => (
                &request.provenance,
                encode_state_mutation_signature_payload(&request.payload),
                "state mutation provenance signature verification failed",
            ),
            Self::ConfigSet(request) => (
                &request.provenance,
                encode_service_config_set_signature_payload(&request.payload),
                "service config provenance signature verification failed",
            ),
            Self::ConfigDelete(request) => (
                &request.provenance,
                encode_service_config_delete_signature_payload(&request.payload),
                "service config delete provenance signature verification failed",
            ),
            Self::SecretSet(request) => (
                &request.provenance,
                encode_service_secret_set_signature_payload(&request.payload),
                "service secret provenance signature verification failed",
            ),
            Self::SecretDelete(request) => (
                &request.provenance,
                encode_service_secret_delete_signature_payload(&request.payload),
                "service secret delete provenance signature verification failed",
            ),
            Self::FheJob(request) => (
                &request.provenance,
                encode_fhe_job_run_signature_payload(&request.payload),
                "fhe job run provenance signature verification failed",
            ),
            Self::Decryption(request) | Self::HealthAccess(request) => (
                &request.provenance,
                encode_decryption_request_signature_payload(&request.payload),
                "decryption request provenance signature verification failed",
            ),
            Self::TrainingStart(request) => (
                &request.provenance,
                encode_training_job_start_signature_payload(&request.payload),
                "training job start provenance signature verification failed",
            ),
            Self::TrainingCheckpoint(request) => (
                &request.provenance,
                encode_training_job_checkpoint_signature_payload(&request.payload),
                "training checkpoint provenance signature verification failed",
            ),
            Self::TrainingRetry(request) => (
                &request.provenance,
                encode_training_job_retry_signature_payload(&request.payload),
                "training retry provenance signature verification failed",
            ),
            Self::WeightRegister(request) => (
                &request.provenance,
                encode_model_weight_register_signature_payload(&request.payload),
                "model weight register provenance signature verification failed",
            ),
            Self::WeightPromote(request) => (
                &request.provenance,
                encode_model_weight_promote_signature_payload(&request.payload),
                "model weight promote provenance signature verification failed",
            ),
            Self::WeightRollback(request) => (
                &request.provenance,
                encode_model_weight_rollback_signature_payload(&request.payload),
                "model weight rollback provenance signature verification failed",
            ),
            Self::ArtifactRegister(request) => (
                &request.provenance,
                encode_model_artifact_register_signature_payload(&request.payload),
                "model artifact register provenance signature verification failed",
            ),
            Self::HostAdvertise(request) => (
                &request.provenance,
                encode_model_host_advertise_signature_payload(&request.payload),
                "model host advertise provenance signature verification failed",
            ),
            Self::HostHeartbeat(request) => (
                &request.provenance,
                encode_model_host_heartbeat_signature_payload(&request.payload),
                "model host heartbeat provenance signature verification failed",
            ),
            Self::HostWithdraw(request) => (
                &request.provenance,
                encode_model_host_withdraw_signature_payload(&request.payload),
                "model host withdraw provenance signature verification failed",
            ),
            Self::HfLeaseLeave(request) => (
                &request.provenance,
                encode_hf_lease_leave_signature_payload(&request.payload),
                "hf shared-lease leave provenance signature verification failed",
            ),
            Self::AgentDeploy(request) => (
                &request.provenance,
                encode_agent_deploy_signature_payload(&request.payload),
                "agent deploy provenance signature verification failed",
            ),
            Self::AgentLeaseRenew(request) => (
                &request.provenance,
                encode_agent_lease_renew_signature_payload(&request.payload),
                "agent lease renew provenance signature verification failed",
            ),
            Self::AgentRestart(request) => (
                &request.provenance,
                encode_agent_restart_signature_payload(&request.payload),
                "agent restart provenance signature verification failed",
            ),
            Self::AgentWalletSpend(request) => (
                &request.provenance,
                encode_agent_wallet_spend_signature_payload(&request.payload),
                "agent wallet spend provenance signature verification failed",
            ),
            Self::AgentWalletApprove(request) => (
                &request.provenance,
                encode_agent_wallet_approve_signature_payload(&request.payload),
                "agent wallet approve provenance signature verification failed",
            ),
            Self::AgentPolicyRevoke(request) => (
                &request.provenance,
                encode_agent_policy_revoke_signature_payload(&request.payload),
                "agent policy revoke provenance signature verification failed",
            ),
            Self::AgentMessageSend(request) => (
                &request.provenance,
                encode_agent_message_send_signature_payload(&request.payload),
                "agent message send provenance signature verification failed",
            ),
            Self::AgentMessageAck(request) => (
                &request.provenance,
                encode_agent_message_ack_signature_payload(&request.payload),
                "agent message ack provenance signature verification failed",
            ),
            Self::AgentArtifactAllow(request) => (
                &request.provenance,
                encode_agent_artifact_allow_signature_payload(&request.payload),
                "agent artifact allow provenance signature verification failed",
            ),
            Self::AgentAutonomyRun(request) => (
                &request.provenance,
                encode_agent_autonomy_run_signature_payload(&request.payload),
                "agent autonomy run provenance signature verification failed",
            ),
        };
        verify_provenance_signature(provenance, payload, error)?;
        if let Self::FheJob(request) = self {
            validate_fhe_job_run_proof_attachments(&request.payload)?;
        }
        require_soracloud_mutation_signer(headers, provenance)
    }

    fn into_instruction(self) -> Result<InstructionBox, SoracloudError> {
        Ok(match self {
            Self::Rollback(request) => {
                InstructionBox::from(isi::soracloud::RollbackSoracloudService {
                    service_name: parse_name(&request.payload.service_name, "service_name")?,
                    target_version: request.payload.target_version,
                    provenance: request.provenance,
                })
            }
            Self::Rollout(request) => {
                InstructionBox::from(isi::soracloud::AdvanceSoracloudRollout {
                    service_name: parse_name(&request.payload.service_name, "service_name")?,
                    rollout_handle: request.payload.rollout_handle,
                    healthy: request.payload.healthy,
                    promote_to_percent: request.payload.promote_to_percent,
                    governance_tx_hash: request.payload.governance_tx_hash,
                    provenance: request.provenance,
                })
            }
            Self::State(request) => {
                let service_name = parse_name(&request.payload.service_name, "service_name")?;
                let binding_name = parse_name(&request.payload.binding_name, "binding_name")?;
                let value_payload = decode_state_mutation_payload(&request.payload)?;
                let value_size_bytes = value_payload.as_ref().map(|payload| {
                    u64::try_from(payload.len()).expect("payload length already validated for u64")
                });
                InstructionBox::from(isi::soracloud::MutateSoracloudState {
                    service_name,
                    binding_name,
                    state_key: request.payload.key,
                    operation: state_mutation_operation_to_model(request.payload.operation),
                    value_size_bytes,
                    value_payload,
                    encryption: request.payload.encryption,
                    governance_tx_hash: request.payload.governance_tx_hash,
                    fhe_input_admission_proof: request.payload.fhe_input_admission_proof,
                    provenance: request.provenance,
                })
            }
            Self::ConfigSet(request) => {
                InstructionBox::from(isi::soracloud::SetSoracloudServiceConfig {
                    service_name: parse_service_name(&request.payload.service_name)?,
                    config_name: request.payload.config_name,
                    value_json: request.payload.value_json,
                    provenance: request.provenance,
                })
            }
            Self::ConfigDelete(request) => {
                InstructionBox::from(isi::soracloud::DeleteSoracloudServiceConfig {
                    service_name: parse_service_name(&request.payload.service_name)?,
                    config_name: request.payload.config_name,
                    provenance: request.provenance,
                })
            }
            Self::SecretSet(request) => {
                InstructionBox::from(isi::soracloud::SetSoracloudServiceSecret {
                    service_name: parse_service_name(&request.payload.service_name)?,
                    secret_name: request.payload.secret_name,
                    secret: request.payload.secret,
                    provenance: request.provenance,
                })
            }
            Self::SecretDelete(request) => {
                InstructionBox::from(isi::soracloud::DeleteSoracloudServiceSecret {
                    service_name: parse_service_name(&request.payload.service_name)?,
                    secret_name: request.payload.secret_name,
                    provenance: request.provenance,
                })
            }
            Self::FheJob(request) => InstructionBox::from(isi::soracloud::RunSoracloudFheJob {
                service_name: parse_name(&request.payload.service_name, "service_name")?,
                binding_name: parse_name(&request.payload.binding_name, "binding_name")?,
                job: request.payload.job,
                policy: request.payload.policy,
                param_set: request.payload.param_set,
                evaluation_keys: request.payload.evaluation_keys,
                evaluation_key_refresh_transcript: request
                    .payload
                    .evaluation_key_refresh_transcript,
                public_key_proof: request.payload.public_key_proof,
                bootstrap_key_zero_refresh_proof: request.payload.bootstrap_key_zero_refresh_proof,
                full_bootstrap_material_proof: request.payload.full_bootstrap_material_proof,
                full_bootstrap_circuit_artifacts: request.payload.full_bootstrap_circuit_artifacts,
                full_bootstrap_execution_proofs: request.payload.full_bootstrap_execution_proofs,
                governance_tx_hash: request.payload.governance_tx_hash,
                provenance: request.provenance,
            }),
            Self::Decryption(request) | Self::HealthAccess(request) => {
                InstructionBox::from(isi::soracloud::RecordSoracloudDecryptionRequest {
                    service_name: parse_name(&request.payload.service_name, "service_name")?,
                    policy: request.payload.policy,
                    request: request.payload.request,
                    provenance: request.provenance,
                })
            }
            Self::TrainingStart(request) => {
                InstructionBox::from(isi::soracloud::StartSoracloudTrainingJob {
                    service_name: parse_name(&request.payload.service_name, "service_name")?,
                    model_name: request.payload.model_name,
                    job_id: request.payload.job_id,
                    worker_group_size: request.payload.worker_group_size,
                    target_steps: request.payload.target_steps,
                    checkpoint_interval_steps: request.payload.checkpoint_interval_steps,
                    max_retries: request.payload.max_retries,
                    step_compute_units: request.payload.step_compute_units,
                    compute_budget_units: request.payload.compute_budget_units,
                    storage_budget_bytes: request.payload.storage_budget_bytes,
                    provenance: request.provenance,
                })
            }
            Self::TrainingCheckpoint(request) => {
                InstructionBox::from(isi::soracloud::CheckpointSoracloudTrainingJob {
                    service_name: parse_name(&request.payload.service_name, "service_name")?,
                    job_id: request.payload.job_id,
                    completed_step: request.payload.completed_step,
                    checkpoint_size_bytes: request.payload.checkpoint_size_bytes,
                    metrics_hash: request.payload.metrics_hash,
                    provenance: request.provenance,
                })
            }
            Self::TrainingRetry(request) => {
                InstructionBox::from(isi::soracloud::RetrySoracloudTrainingJob {
                    service_name: parse_name(&request.payload.service_name, "service_name")?,
                    job_id: request.payload.job_id,
                    reason: request.payload.reason,
                    provenance: request.provenance,
                })
            }
            Self::WeightRegister(request) => {
                InstructionBox::from(isi::soracloud::RegisterSoracloudModelWeight {
                    service_name: parse_name(&request.payload.service_name, "service_name")?,
                    model_name: request.payload.model_name,
                    weight_version: request.payload.weight_version,
                    training_job_id: request.payload.training_job_id,
                    parent_version: request.payload.parent_version,
                    weight_artifact_hash: request.payload.weight_artifact_hash,
                    dataset_ref: request.payload.dataset_ref,
                    training_config_hash: request.payload.training_config_hash,
                    reproducibility_hash: request.payload.reproducibility_hash,
                    provenance_attestation_hash: request.payload.provenance_attestation_hash,
                    provenance: request.provenance,
                })
            }
            Self::WeightPromote(request) => {
                InstructionBox::from(isi::soracloud::PromoteSoracloudModelWeight {
                    service_name: parse_name(&request.payload.service_name, "service_name")?,
                    model_name: request.payload.model_name,
                    weight_version: request.payload.weight_version,
                    gate_approved: request.payload.gate_approved,
                    gate_report_hash: request.payload.gate_report_hash,
                    provenance: request.provenance,
                })
            }
            Self::WeightRollback(request) => {
                InstructionBox::from(isi::soracloud::RollbackSoracloudModelWeight {
                    service_name: parse_name(&request.payload.service_name, "service_name")?,
                    model_name: request.payload.model_name,
                    target_version: request.payload.target_version,
                    reason: request.payload.reason,
                    provenance: request.provenance,
                })
            }
            Self::ArtifactRegister(request) => {
                InstructionBox::from(isi::soracloud::RegisterSoracloudModelArtifact {
                    service_name: parse_name(&request.payload.service_name, "service_name")?,
                    model_name: request.payload.model_name,
                    training_job_id: request.payload.training_job_id,
                    weight_artifact_hash: request.payload.weight_artifact_hash,
                    dataset_ref: request.payload.dataset_ref,
                    training_config_hash: request.payload.training_config_hash,
                    reproducibility_hash: request.payload.reproducibility_hash,
                    provenance_attestation_hash: request.payload.provenance_attestation_hash,
                    provenance: request.provenance,
                })
            }
            Self::HostAdvertise(request) => {
                InstructionBox::from(isi::soracloud::AdvertiseSoracloudModelHost {
                    capability: request.payload.capability,
                    provenance: request.provenance,
                })
            }
            Self::HostHeartbeat(request) => {
                InstructionBox::from(isi::soracloud::HeartbeatSoracloudModelHost {
                    validator_account_id: request.payload.validator_account_id,
                    heartbeat_expires_at_ms: request.payload.heartbeat_expires_at_ms,
                    provenance: request.provenance,
                })
            }
            Self::HostWithdraw(request) => {
                InstructionBox::from(isi::soracloud::WithdrawSoracloudModelHost {
                    validator_account_id: request.payload.validator_account_id,
                    provenance: request.provenance,
                })
            }
            Self::HfLeaseLeave(request) => {
                let repo_id = parse_hf_repo_id(&request.payload.repo_id)?;
                let resolved_revision =
                    parse_hf_resolved_revision(request.payload.revision.as_deref())?;
                let service_name =
                    parse_optional_service_name(request.payload.service_name.as_deref())?;
                let apartment_name = request
                    .payload
                    .apartment_name
                    .as_deref()
                    .map(|value| value.trim().parse::<Name>())
                    .transpose()
                    .map_err(|err| {
                        SoracloudError::bad_request(format!("invalid apartment_name: {err}"))
                    })?;
                InstructionBox::from(isi::soracloud::LeaveSoracloudHfSharedLease {
                    repo_id,
                    resolved_revision,
                    storage_class: request.payload.storage_class,
                    lease_term_ms: request.payload.lease_term_ms,
                    service_name,
                    apartment_name,
                    provenance: request.provenance,
                })
            }
            Self::AgentDeploy(request) => {
                InstructionBox::from(isi::soracloud::DeploySoracloudAgentApartment {
                    manifest: request.payload.manifest,
                    lease_ticks: request.payload.lease_ticks,
                    autonomy_budget_units: request
                        .payload
                        .autonomy_budget_units
                        .unwrap_or(AGENT_AUTONOMY_DEFAULT_BUDGET_UNITS),
                    provenance: request.provenance,
                })
            }
            Self::AgentLeaseRenew(request) => {
                InstructionBox::from(isi::soracloud::RenewSoracloudAgentLease {
                    apartment_name: parse_name(&request.payload.apartment_name, "apartment_name")?,
                    lease_ticks: request.payload.lease_ticks,
                    provenance: request.provenance,
                })
            }
            Self::AgentRestart(request) => {
                InstructionBox::from(isi::soracloud::RestartSoracloudAgentApartment {
                    apartment_name: parse_name(&request.payload.apartment_name, "apartment_name")?,
                    reason: request.payload.reason,
                    provenance: request.provenance,
                })
            }
            Self::AgentWalletSpend(request) => {
                let apartment_name = parse_name(&request.payload.apartment_name, "apartment_name")?;
                if request.payload.amount.is_zero() {
                    return Err(SoracloudError::bad_request(
                        "amount must be greater than zero",
                    ));
                }
                InstructionBox::from(isi::soracloud::RequestSoracloudAgentWalletSpend {
                    apartment_name,
                    asset_definition: request.payload.asset_definition,
                    amount: request.payload.amount,
                    provenance: request.provenance,
                })
            }
            Self::AgentWalletApprove(request) => {
                InstructionBox::from(isi::soracloud::ApproveSoracloudAgentWalletSpend {
                    apartment_name: parse_name(&request.payload.apartment_name, "apartment_name")?,
                    request_id: request.payload.request_id,
                    provenance: request.provenance,
                })
            }
            Self::AgentPolicyRevoke(request) => {
                InstructionBox::from(isi::soracloud::RevokeSoracloudAgentPolicy {
                    apartment_name: parse_name(&request.payload.apartment_name, "apartment_name")?,
                    capability: request.payload.capability,
                    reason: request.payload.reason,
                    provenance: request.provenance,
                })
            }
            Self::AgentMessageSend(request) => {
                let from_apartment = parse_name(&request.payload.from_apartment, "from_apartment")?;
                let to_apartment = parse_name(&request.payload.to_apartment, "to_apartment")?;
                InstructionBox::from(isi::soracloud::EnqueueSoracloudAgentMessage {
                    from_apartment,
                    to_apartment,
                    channel: request.payload.channel,
                    payload: request.payload.payload,
                    provenance: request.provenance,
                })
            }
            Self::AgentMessageAck(request) => {
                InstructionBox::from(isi::soracloud::AcknowledgeSoracloudAgentMessage {
                    apartment_name: parse_name(&request.payload.apartment_name, "apartment_name")?,
                    message_id: request.payload.message_id,
                    provenance: request.provenance,
                })
            }
            Self::AgentArtifactAllow(request) => {
                InstructionBox::from(isi::soracloud::AllowSoracloudAgentAutonomyArtifact {
                    apartment_name: parse_name(&request.payload.apartment_name, "apartment_name")?,
                    artifact_hash: request.payload.artifact_hash,
                    provenance_hash: request.payload.provenance_hash,
                    provenance: request.provenance,
                })
            }
            Self::AgentAutonomyRun(request) => {
                InstructionBox::from(isi::soracloud::RunSoracloudAgentAutonomy {
                    apartment_name: parse_name(&request.payload.apartment_name, "apartment_name")?,
                    artifact_hash: request.payload.artifact_hash,
                    provenance_hash: request.payload.provenance_hash,
                    budget_units: request.payload.budget_units,
                    run_label: request.payload.run_label,
                    workflow_input_json: request.payload.workflow_input_json,
                    provenance: request.provenance,
                })
            }
        })
    }

    fn into_draft(self, headers: &HeaderMap) -> Result<Response, SoracloudError> {
        let signer = self.verified_signer(headers)?;
        Ok(soracloud_instruction_draft_response(
            &signer,
            self.into_instruction()?,
        ))
    }
}

async fn mutate(
    request: Mutation,
    app: SharedAppState,
    headers: HeaderMap,
    remote: std::net::SocketAddr,
) -> Response {
    if let Some(response) =
        soracloud_access_error(&app, &headers, remote.ip(), request.endpoint()).await
    {
        return response;
    }
    request
        .into_draft(&headers)
        .unwrap_or_else(IntoResponse::into_response)
}

async fn handle_bundle_mutation(
    app: SharedAppState,
    headers: HeaderMap,
    remote: std::net::SocketAddr,
    request: SignedBundleRequest,
    mode: MutationMode,
) -> Response {
    let endpoint = match mode {
        MutationMode::Deploy => "v1/soracloud/deploy",
        MutationMode::Upgrade => "v1/soracloud/upgrade",
    };
    if let Some(response) = soracloud_access_error(&app, &headers, remote.ip(), endpoint).await {
        return response;
    }
    if let Err(err) = verify_bundle_signature(&request) {
        return err.into_response();
    }
    if let Err(err) = admit_scr_host_bundle(&request.bundle) {
        return err.into_response();
    }
    let signer = match require_soracloud_mutation_signer(&headers, &request.provenance) {
        Ok(signer) => signer,
        Err(err) => return err.into_response(),
    };
    let SignedBundleRequest {
        bundle,
        initial_service_configs,
        initial_service_secrets,
        provenance,
    } = request;
    let instruction = match mode {
        MutationMode::Deploy => InstructionBox::from(isi::soracloud::DeploySoracloudService {
            bundle,
            initial_service_configs,
            initial_service_secrets,
            provenance,
        }),
        MutationMode::Upgrade => InstructionBox::from(isi::soracloud::UpgradeSoracloudService {
            bundle,
            initial_service_configs,
            initial_service_secrets,
            provenance,
        }),
    };
    soracloud_instruction_draft_response(&signer, instruction)
}

pub(crate) async fn handle_deploy(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoJson(request): NoritoJson<SignedBundleRequest>,
) -> Response {
    handle_bundle_mutation(app, headers, remote, request, MutationMode::Deploy).await
}

pub(crate) async fn handle_upgrade(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoJson(request): NoritoJson<SignedBundleRequest>,
) -> Response {
    handle_bundle_mutation(app, headers, remote, request, MutationMode::Upgrade).await
}

async fn handle_app_mutation(
    app: SharedAppState,
    headers: HeaderMap,
    remote: std::net::SocketAddr,
    request: SignedAppInfraRequest,
    mode: MutationMode,
) -> Response {
    let endpoint = match mode {
        MutationMode::Deploy => "v1/soracloud/apps/deploy",
        MutationMode::Upgrade => "v1/soracloud/apps/upgrade",
    };
    if let Some(response) = soracloud_access_error(&app, &headers, remote.ip(), endpoint).await {
        return response;
    }
    if let Err(err) = verify_app_infra_signature(&request) {
        return err.into_response();
    }
    let SignedAppInfraRequest {
        deploy_services,
        upgrade_services,
        manifest,
        provenance,
    } = request;
    let signer = match require_soracloud_mutation_signer(&headers, &provenance) {
        Ok(signer) => signer,
        Err(err) => return err.into_response(),
    };
    let app_signer = provenance.signer.clone();
    let mut instructions = Vec::new();
    for (service_requests, service_mode) in [
        (deploy_services, MutationMode::Deploy),
        (upgrade_services, MutationMode::Upgrade),
    ] {
        for service_request in service_requests {
            match app_service_bundle_instruction(service_request, service_mode, &app_signer) {
                Ok(instruction) => instructions.push(instruction),
                Err(err) => return err.into_response(),
            }
        }
    }
    instructions.push(match mode {
        MutationMode::Deploy => InstructionBox::from(isi::soracloud::DeploySoracloudAppInfra {
            manifest,
            provenance,
        }),
        MutationMode::Upgrade => InstructionBox::from(isi::soracloud::UpgradeSoracloudAppInfra {
            manifest,
            provenance,
        }),
    });
    soracloud_draft_response(&signer, instructions)
}

pub(crate) async fn handle_app_deploy(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoJson(request): NoritoJson<SignedAppInfraRequest>,
) -> Response {
    handle_app_mutation(app, headers, remote, request, MutationMode::Deploy).await
}

pub(crate) async fn handle_app_upgrade(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoJson(request): NoritoJson<SignedAppInfraRequest>,
) -> Response {
    handle_app_mutation(app, headers, remote, request, MutationMode::Upgrade).await
}

pub(crate) async fn handle_app_status(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoQuery(query): NoritoQuery<AppInfraStatusQuery>,
) -> Response {
    if let Some(response) =
        soracloud_access_error(&app, &headers, remote.ip(), "v1/soracloud/apps/status").await
    {
        return response;
    }

    authoritative_app_infra_status_response(
        &app,
        query.app_name.as_deref(),
        query.audit_limit.unwrap_or(DEFAULT_AUDIT_LIMIT),
    )
    .map(JsonBody)
    .into_response()
}

pub(crate) async fn handle_named_app_status(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    Path(app_name): Path<String>,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoQuery(query): NoritoQuery<AppInfraStatusQuery>,
) -> Response {
    if let Some(response) = soracloud_access_error(
        &app,
        &headers,
        remote.ip(),
        "v1/soracloud/apps/{app_name}/status",
    )
    .await
    {
        return response;
    }

    authoritative_app_infra_status_response(
        &app,
        Some(&app_name),
        query.audit_limit.unwrap_or(DEFAULT_AUDIT_LIMIT),
    )
    .map(JsonBody)
    .into_response()
}

pub(crate) async fn handle_rollback(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoJson(request): NoritoJson<SignedRollbackRequest>,
) -> Response {
    mutate(Mutation::Rollback(request), app, headers, remote).await
}

pub(crate) async fn handle_rollout(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoJson(request): NoritoJson<SignedRolloutAdvanceRequest>,
) -> Response {
    mutate(Mutation::Rollout(request), app, headers, remote).await
}

pub(crate) async fn handle_state_mutation(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoJson(request): NoritoJson<SignedStateMutationRequest>,
) -> Response {
    mutate(Mutation::State(request), app, headers, remote).await
}

pub(crate) async fn handle_service_config_set(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoJson(request): NoritoJson<SignedServiceConfigSetRequest>,
) -> Response {
    mutate(Mutation::ConfigSet(request), app, headers, remote).await
}

pub(crate) async fn handle_service_config_delete(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoJson(request): NoritoJson<SignedServiceConfigDeleteRequest>,
) -> Response {
    mutate(Mutation::ConfigDelete(request), app, headers, remote).await
}

pub(crate) async fn handle_service_config_status(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoQuery(query): NoritoQuery<ServiceConfigStatusQuery>,
) -> Response {
    if let Some(response) = soracloud_access_error(
        &app,
        &headers,
        remote.ip(),
        "v1/soracloud/service/config/status",
    )
    .await
    {
        return response;
    }

    let service_name = match parse_service_name(&query.service_name) {
        Ok(service_name) => service_name,
        Err(err) => return err.into_response(),
    };
    authoritative_service_config_status_response(
        &app,
        service_name.as_ref(),
        query.config_name.as_deref(),
    )
    .map(JsonBody)
    .into_response()
}

pub(crate) async fn handle_service_public_discovery(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    Path(service_name): Path<String>,
) -> Response {
    if let Some(response) = soracloud_access_error(
        &app,
        &headers,
        remote.ip(),
        "v1/soracloud/services/{service_name}/public-discovery",
    )
    .await
    {
        return response;
    }

    let service_name = match parse_service_name(&service_name) {
        Ok(service_name) => service_name,
        Err(err) => return err.into_response(),
    };
    authoritative_service_public_discovery_response(&app, service_name.as_ref(), None)
        .map(JsonBody)
        .into_response()
}

pub(crate) async fn handle_service_revision_public_discovery(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    Path((service_name, service_version)): Path<(String, String)>,
) -> Response {
    if let Some(response) = soracloud_access_error(
        &app,
        &headers,
        remote.ip(),
        "v1/soracloud/services/{service_name}/revisions/{service_version}/public-discovery",
    )
    .await
    {
        return response;
    }

    let service_name = match parse_service_name(&service_name) {
        Ok(service_name) => service_name,
        Err(err) => return err.into_response(),
    };
    let service_version = service_version.trim();
    if service_version.is_empty() {
        return SoracloudError::bad_request("service_version must not be empty").into_response();
    }
    authoritative_service_public_discovery_response(
        &app,
        service_name.as_ref(),
        Some(service_version),
    )
    .map(JsonBody)
    .into_response()
}

pub(crate) async fn handle_service_secret_set(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoJson(request): NoritoJson<SignedServiceSecretSetRequest>,
) -> Response {
    mutate(Mutation::SecretSet(request), app, headers, remote).await
}

pub(crate) async fn handle_service_secret_delete(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoJson(request): NoritoJson<SignedServiceSecretDeleteRequest>,
) -> Response {
    mutate(Mutation::SecretDelete(request), app, headers, remote).await
}

pub(crate) async fn handle_service_secret_status(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoQuery(query): NoritoQuery<ServiceSecretStatusQuery>,
) -> Response {
    if let Some(response) = soracloud_access_error(
        &app,
        &headers,
        remote.ip(),
        "v1/soracloud/service/secret/status",
    )
    .await
    {
        return response;
    }

    let service_name = match parse_service_name(&query.service_name) {
        Ok(service_name) => service_name,
        Err(err) => return err.into_response(),
    };
    authoritative_service_secret_status_response(
        &app,
        service_name.as_ref(),
        query.secret_name.as_deref(),
    )
    .map(JsonBody)
    .into_response()
}

pub(crate) async fn handle_fhe_job_run(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoJson(request): NoritoJson<SignedFheJobRunRequest>,
) -> Response {
    mutate(Mutation::FheJob(Box::new(request)), app, headers, remote).await
}

pub(crate) async fn handle_decryption_request(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoJson(request): NoritoJson<SignedDecryptionRequest>,
) -> Response {
    mutate(Mutation::Decryption(request), app, headers, remote).await
}

pub(crate) async fn handle_health_access_request(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoJson(request): NoritoJson<SignedDecryptionRequest>,
) -> Response {
    mutate(Mutation::HealthAccess(request), app, headers, remote).await
}

pub(crate) async fn handle_ciphertext_query(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoJson(request): NoritoJson<SignedCiphertextQueryRequest>,
) -> Response {
    if let Some(response) =
        soracloud_access_error(&app, &headers, remote.ip(), "v1/soracloud/ciphertext/query").await
    {
        return response;
    }

    authoritative_ciphertext_query_response(&app, request)
        .map(JsonBody)
        .into_response()
}

pub(crate) async fn handle_training_job_start(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoJson(request): NoritoJson<SignedTrainingJobStartRequest>,
) -> Response {
    mutate(Mutation::TrainingStart(request), app, headers, remote).await
}

pub(crate) async fn handle_training_job_checkpoint(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoJson(request): NoritoJson<SignedTrainingJobCheckpointRequest>,
) -> Response {
    mutate(Mutation::TrainingCheckpoint(request), app, headers, remote).await
}

pub(crate) async fn handle_training_job_retry(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoJson(request): NoritoJson<SignedTrainingJobRetryRequest>,
) -> Response {
    mutate(Mutation::TrainingRetry(request), app, headers, remote).await
}

pub(crate) async fn handle_training_job_status(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoQuery(query): NoritoQuery<TrainingJobStatusQuery>,
) -> Response {
    if let Some(response) = soracloud_access_error(
        &app,
        &headers,
        remote.ip(),
        "v1/soracloud/training/job/status",
    )
    .await
    {
        return response;
    }

    authoritative_training_job_status_response(&app, &query.service_name, &query.job_id)
        .map(JsonBody)
        .into_response()
}

pub(crate) async fn handle_model_weight_register(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoJson(request): NoritoJson<SignedModelWeightRegisterRequest>,
) -> Response {
    mutate(Mutation::WeightRegister(request), app, headers, remote).await
}

pub(crate) async fn handle_model_weight_promote(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoJson(request): NoritoJson<SignedModelWeightPromoteRequest>,
) -> Response {
    mutate(Mutation::WeightPromote(request), app, headers, remote).await
}

pub(crate) async fn handle_model_weight_rollback(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoJson(request): NoritoJson<SignedModelWeightRollbackRequest>,
) -> Response {
    mutate(Mutation::WeightRollback(request), app, headers, remote).await
}

pub(crate) async fn handle_model_weight_status(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoQuery(query): NoritoQuery<ModelWeightStatusQuery>,
) -> Response {
    if let Some(response) = soracloud_access_error(
        &app,
        &headers,
        remote.ip(),
        "v1/soracloud/model/weight/status",
    )
    .await
    {
        return response;
    }

    authoritative_model_weight_status_response(&app, &query.service_name, &query.model_name)
        .map(JsonBody)
        .into_response()
}

pub(crate) async fn handle_model_artifact_register(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoJson(request): NoritoJson<SignedModelArtifactRegisterRequest>,
) -> Response {
    mutate(Mutation::ArtifactRegister(request), app, headers, remote).await
}

pub(crate) async fn handle_model_artifact_status(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoQuery(query): NoritoQuery<ModelArtifactStatusQuery>,
) -> Response {
    if let Some(response) = soracloud_access_error(
        &app,
        &headers,
        remote.ip(),
        "v1/soracloud/model/artifact/status",
    )
    .await
    {
        return response;
    }

    authoritative_model_artifact_status_response(
        &app,
        &query.service_name,
        query.model_name.as_deref(),
        query.artifact_id.as_deref(),
        query.training_job_id.as_deref(),
        query.weight_version.as_deref(),
    )
    .map(JsonBody)
    .into_response()
}

pub(crate) async fn handle_uploaded_model_register(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoJson(request): NoritoJson<SignedUploadedModelRegisterRequest>,
) -> Response {
    if let Some(response) = soracloud_access_error(
        &app,
        &headers,
        remote.ip(),
        "v1/soracloud/model/upload/register",
    )
    .await
    {
        return response;
    }

    if let Err(err) = verify_uploaded_model_register_signature(&request) {
        return err.into_response();
    }
    if let Err(err) = require_active_sorafs_uploaded_model_pin(&app, &request.payload.bundle) {
        return err.into_response();
    }
    let signer = match require_soracloud_mutation_signer(&headers, &request.bundle_provenance) {
        Ok(signer) => signer,
        Err(err) => return err.into_response(),
    };

    let service_name = request.payload.bundle.service_name.clone();
    let finalize_payload = request.payload.clone();
    let instructions = vec![
        InstructionBox::from(isi::soracloud::RegisterSoracloudUploadedModelBundle {
            bundle: request.payload.bundle,
            provenance: request.bundle_provenance,
        }),
        InstructionBox::from(isi::soracloud::FinalizeSoracloudUploadedModelBundle {
            service_name,
            model_name: finalize_payload.model_name,
            model_id: finalize_payload.bundle.model_id,
            artifact_id: finalize_payload.artifact_id,
            weight_version: finalize_payload.bundle.weight_version,
            bundle_root: finalize_payload.bundle.bundle_root,
            weight_artifact_hash: finalize_payload.weight_artifact_hash,
            dataset_ref: finalize_payload.dataset_ref,
            training_config_hash: finalize_payload.training_config_hash,
            reproducibility_hash: finalize_payload.reproducibility_hash,
            provenance_attestation_hash: finalize_payload.provenance_attestation_hash,
            provenance: request.finalize_provenance,
        }),
    ];

    soracloud_draft_response(&signer, instructions)
}

pub(crate) async fn handle_uploaded_model_encryption_recipient(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
) -> Response {
    if let Some(response) = soracloud_access_error(
        &app,
        &headers,
        remote.ip(),
        "v1/soracloud/model/upload/encryption-recipient",
    )
    .await
    {
        return response;
    }

    let Some(runtime) = app.soracloud_runtime.as_ref() else {
        return SoracloudError::conflict("Soracloud runtime is not available").into_response();
    };
    let Some(recipient) = runtime.uploaded_model_encryption_recipient() else {
        return SoracloudError::conflict(
            "uploaded model encryption recipient is not available on this Soracloud node",
        )
        .into_response();
    };
    JsonBody(UploadedModelEncryptionRecipientResponse {
        recipient: authoritative_uploaded_model_encryption_recipient(recipient),
    })
    .into_response()
}

pub(crate) async fn handle_uploaded_model_status(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoQuery(query): NoritoQuery<UploadedModelStatusQuery>,
) -> Response {
    if let Some(response) = soracloud_access_error(
        &app,
        &headers,
        remote.ip(),
        "v1/soracloud/model/upload/status",
    )
    .await
    {
        return response;
    }

    authoritative_uploaded_model_status_from_query(&app, &query)
        .map(JsonBody)
        .into_response()
}

pub(crate) async fn handle_uploaded_model_private_execute(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoJson(request): NoritoJson<PrivateUploadedModelExecuteRequest>,
) -> Response {
    if let Some(response) = soracloud_access_error(
        &app,
        &headers,
        remote.ip(),
        "v1/soracloud/model/upload/private/execute",
    )
    .await
    {
        return response;
    }

    authoritative_private_uploaded_model_execute_response(&app, request)
        .map(JsonBody)
        .into_response()
}

pub(crate) async fn handle_uploaded_model_private_receipts(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoQuery(query): NoritoQuery<PrivateUploadedModelReceiptQuery>,
) -> Response {
    if let Some(response) = soracloud_access_error(
        &app,
        &headers,
        remote.ip(),
        "v1/soracloud/model/upload/private/receipts",
    )
    .await
    {
        return response;
    }

    authoritative_private_uploaded_model_receipts_response(&app, query)
        .map(JsonBody)
        .into_response()
}

pub(crate) async fn handle_hf_deploy(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoJson(request): NoritoJson<SignedHfDeployRequest>,
) -> Response {
    if let Some(response) =
        soracloud_access_error(&app, &headers, remote.ip(), "v1/soracloud/hf/deploy").await
    {
        return response;
    }
    hf_deploy_draft(&app, &headers, request)
        .await
        .unwrap_or_else(IntoResponse::into_response)
}

async fn hf_deploy_draft(
    app: &SharedAppState,
    headers: &HeaderMap,
    request: SignedHfDeployRequest,
) -> Result<Response, SoracloudError> {
    verify_hf_deploy_signature(&request)?;
    let signer = require_soracloud_mutation_signer(headers, &request.provenance)?;
    let repo_id = parse_hf_repo_id(&request.payload.repo_id)?;
    let resolved_revision = parse_hf_resolved_revision(request.payload.revision.as_deref())?;
    let model_name = parse_hf_model_name(&request.payload.model_name)?;
    let service_name = parse_service_name(&request.payload.service_name)?;
    let apartment_name = request
        .payload
        .apartment_name
        .as_deref()
        .map(|value| value.trim().parse::<Name>())
        .transpose()
        .map_err(|err| SoracloudError::bad_request(format!("invalid apartment_name: {err}")))?;
    let storage_class = request.payload.storage_class;
    let lease_term_ms = request.payload.lease_term_ms;
    let lease_asset_definition_id = request.payload.lease_asset_definition_id.clone();
    let base_fee = request.payload.base_fee.clone();
    let source_id = hf_source_id(&repo_id, &resolved_revision)?;
    let resource_profile =
        derive_hf_resource_profile(&app.soracloud_hf_config, &repo_id, &resolved_revision).await?;
    let max_compute_reservation_fee = hf_shared_lease_max_compute_reservation_fee_v1(
        &resource_profile,
        lease_term_ms,
    )
    .map_err(|err| {
        SoracloudError::bad_request(format!("failed to quote HF compute reservation cap: {err}"))
    })?;
    let generated_bundle = build_soracloud_hf_generated_service_bundle(
        service_name.clone(),
        &source_id.to_string(),
        &repo_id,
        &resolved_revision,
        &model_name,
    );
    let generated_apartment_manifest = apartment_name
        .clone()
        .map(|name| build_soracloud_hf_generated_agent_manifest(name, &generated_bundle));
    let mut instructions = Vec::new();
    if let Some(instruction) = ensure_hf_generated_service_instruction(
        &app,
        &signer,
        &generated_bundle,
        &source_id,
        &repo_id,
        &resolved_revision,
        &model_name,
        request.generated_service_provenance.as_ref(),
    )? {
        instructions.push(instruction);
    }
    if let Some(manifest) = generated_apartment_manifest.as_ref() {
        if let Some(instruction) = ensure_hf_generated_agent_instruction(
            &app,
            &signer,
            manifest,
            request.generated_apartment_provenance.as_ref(),
        )? {
            instructions.push(instruction);
        }
    }
    instructions.push(InstructionBox::from(
        isi::soracloud::JoinSoracloudHfSharedLease {
            repo_id,
            resolved_revision,
            model_name,
            service_name,
            apartment_name,
            storage_class,
            lease_term_ms,
            lease_asset_definition_id,
            base_fee,
            resource_profile: Some(resource_profile),
            max_compute_reservation_fee,
            provenance: request.provenance,
        },
    ));

    Ok(soracloud_draft_response(&signer, instructions))
}

pub(crate) async fn handle_hf_status(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoQuery(query): NoritoQuery<HfSharedLeaseStatusQuery>,
) -> Response {
    if let Some(response) =
        soracloud_access_error(&app, &headers, remote.ip(), "v1/soracloud/hf/status").await
    {
        return response;
    }

    let repo_id = match parse_hf_repo_id(&query.repo_id) {
        Ok(repo_id) => repo_id,
        Err(err) => return err.into_response(),
    };
    let resolved_revision = match parse_hf_resolved_revision(query.revision.as_deref()) {
        Ok(resolved_revision) => resolved_revision,
        Err(err) => return err.into_response(),
    };
    let storage_class = match parse_storage_class_query(&query.storage_class) {
        Ok(storage_class) => storage_class,
        Err(err) => return err.into_response(),
    };
    let account_id = match parse_optional_account_id(
        app.state.as_ref(),
        &app.telemetry,
        "/v1/soracloud/hf/status#account_id",
        query.account_id.as_deref(),
    ) {
        Ok(account_id) => account_id,
        Err(err) => return err.into_response(),
    };

    authoritative_hf_shared_lease_status_response(
        &app,
        &repo_id,
        &resolved_revision,
        storage_class,
        query.lease_term_ms,
        account_id.as_ref(),
    )
    .map(JsonBody)
    .into_response()
}

pub(crate) async fn handle_hf_lease_leave(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoJson(request): NoritoJson<SignedHfLeaseLeaveRequest>,
) -> Response {
    mutate(Mutation::HfLeaseLeave(request), app, headers, remote).await
}

pub(crate) async fn handle_hf_lease_renew(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoJson(request): NoritoJson<SignedHfLeaseRenewRequest>,
) -> Response {
    if let Some(response) =
        soracloud_access_error(&app, &headers, remote.ip(), "v1/soracloud/hf/lease/renew").await
    {
        return response;
    }
    hf_lease_renew_draft(&app, &headers, request)
        .await
        .unwrap_or_else(IntoResponse::into_response)
}

async fn hf_lease_renew_draft(
    app: &SharedAppState,
    headers: &HeaderMap,
    request: SignedHfLeaseRenewRequest,
) -> Result<Response, SoracloudError> {
    verify_hf_lease_renew_signature(&request)?;
    let signer = require_soracloud_mutation_signer(headers, &request.provenance)?;
    let repo_id = parse_hf_repo_id(&request.payload.repo_id)?;
    let resolved_revision = parse_hf_resolved_revision(request.payload.revision.as_deref())?;
    let model_name = parse_hf_model_name(&request.payload.model_name)?;
    let service_name = parse_service_name(&request.payload.service_name)?;
    let apartment_name = request
        .payload
        .apartment_name
        .as_deref()
        .map(|value| value.trim().parse::<Name>())
        .transpose()
        .map_err(|err| SoracloudError::bad_request(format!("invalid apartment_name: {err}")))?;
    let storage_class = request.payload.storage_class;
    let lease_term_ms = request.payload.lease_term_ms;
    let lease_asset_definition_id = request.payload.lease_asset_definition_id.clone();
    let base_fee = request.payload.base_fee.clone();
    let source_id = hf_source_id(&repo_id, &resolved_revision)?;
    let resource_profile =
        derive_hf_resource_profile(&app.soracloud_hf_config, &repo_id, &resolved_revision).await?;
    let generated_bundle = build_soracloud_hf_generated_service_bundle(
        service_name.clone(),
        &source_id.to_string(),
        &repo_id,
        &resolved_revision,
        &model_name,
    );
    let generated_apartment_manifest = apartment_name
        .clone()
        .map(|name| build_soracloud_hf_generated_agent_manifest(name, &generated_bundle));
    let mut instructions = Vec::new();
    if let Some(instruction) = ensure_hf_generated_service_instruction(
        &app,
        &signer,
        &generated_bundle,
        &source_id,
        &repo_id,
        &resolved_revision,
        &model_name,
        request.generated_service_provenance.as_ref(),
    )? {
        instructions.push(instruction);
    }
    if let Some(manifest) = generated_apartment_manifest.as_ref() {
        if let Some(instruction) = ensure_hf_generated_agent_instruction(
            &app,
            &signer,
            manifest,
            request.generated_apartment_provenance.as_ref(),
        )? {
            instructions.push(instruction);
        }
    }
    instructions.push(InstructionBox::from(
        isi::soracloud::RenewSoracloudHfSharedLease {
            repo_id,
            resolved_revision,
            model_name,
            service_name,
            apartment_name,
            storage_class,
            lease_term_ms,
            lease_asset_definition_id,
            base_fee,
            resource_profile: Some(resource_profile),
            provenance: request.provenance,
        },
    ));

    Ok(soracloud_draft_response(&signer, instructions))
}

pub(crate) async fn handle_model_host_status(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoQuery(query): NoritoQuery<ModelHostStatusQuery>,
) -> Response {
    if let Some(response) = soracloud_access_error(
        &app,
        &headers,
        remote.ip(),
        "v1/soracloud/model-host/status",
    )
    .await
    {
        return response;
    }

    let validator_account_id = match parse_optional_account_id(
        app.state.as_ref(),
        &app.telemetry,
        "/v1/soracloud/model-host/status#account_id",
        query.account_id.as_deref(),
    ) {
        Ok(account_id) => account_id,
        Err(err) => return err.into_response(),
    };
    JsonBody(authoritative_model_host_status_response(
        &app,
        validator_account_id.as_ref(),
    ))
    .into_response()
}

pub(crate) async fn handle_model_host_advertise(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoJson(request): NoritoJson<SignedModelHostAdvertiseRequest>,
) -> Response {
    mutate(Mutation::HostAdvertise(request), app, headers, remote).await
}

pub(crate) async fn handle_model_host_heartbeat(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoJson(request): NoritoJson<SignedModelHostHeartbeatRequest>,
) -> Response {
    mutate(Mutation::HostHeartbeat(request), app, headers, remote).await
}

pub(crate) async fn handle_model_host_withdraw(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoJson(request): NoritoJson<SignedModelHostWithdrawRequest>,
) -> Response {
    mutate(Mutation::HostWithdraw(request), app, headers, remote).await
}

pub(crate) async fn handle_agent_deploy(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoJson(request): NoritoJson<SignedAgentDeployRequest>,
) -> Response {
    mutate(Mutation::AgentDeploy(request), app, headers, remote).await
}

pub(crate) async fn handle_agent_lease_renew(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoJson(request): NoritoJson<SignedAgentLeaseRenewRequest>,
) -> Response {
    mutate(Mutation::AgentLeaseRenew(request), app, headers, remote).await
}

pub(crate) async fn handle_agent_restart(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoJson(request): NoritoJson<SignedAgentRestartRequest>,
) -> Response {
    mutate(Mutation::AgentRestart(request), app, headers, remote).await
}

pub(crate) async fn handle_agent_status(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoQuery(query): NoritoQuery<AgentStatusQuery>,
) -> Response {
    if let Some(response) =
        soracloud_access_error(&app, &headers, remote.ip(), "v1/soracloud/agent/status").await
    {
        return response;
    }

    authoritative_agent_status_response(&app, query.apartment_name.as_deref())
        .map(JsonBody)
        .into_response()
}

pub(crate) async fn handle_agent_wallet_spend(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoJson(request): NoritoJson<SignedAgentWalletSpendRequest>,
) -> Response {
    mutate(Mutation::AgentWalletSpend(request), app, headers, remote).await
}

pub(crate) async fn handle_agent_wallet_approve(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoJson(request): NoritoJson<SignedAgentWalletApproveRequest>,
) -> Response {
    mutate(Mutation::AgentWalletApprove(request), app, headers, remote).await
}

pub(crate) async fn handle_agent_policy_revoke(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoJson(request): NoritoJson<SignedAgentPolicyRevokeRequest>,
) -> Response {
    mutate(Mutation::AgentPolicyRevoke(request), app, headers, remote).await
}

pub(crate) async fn handle_agent_message_send(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoJson(request): NoritoJson<SignedAgentMessageSendRequest>,
) -> Response {
    mutate(Mutation::AgentMessageSend(request), app, headers, remote).await
}

pub(crate) async fn handle_agent_message_ack(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoJson(request): NoritoJson<SignedAgentMessageAckRequest>,
) -> Response {
    mutate(Mutation::AgentMessageAck(request), app, headers, remote).await
}

pub(crate) async fn handle_agent_mailbox_status(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoQuery(query): NoritoQuery<AgentMailboxStatusQuery>,
) -> Response {
    if let Some(response) = soracloud_access_error(
        &app,
        &headers,
        remote.ip(),
        "v1/soracloud/agent/mailbox/status",
    )
    .await
    {
        return response;
    }

    authoritative_agent_mailbox_status_response(&app, &query.apartment_name)
        .map(JsonBody)
        .into_response()
}

pub(crate) async fn handle_agent_autonomy_allow(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoJson(request): NoritoJson<SignedAgentArtifactAllowRequest>,
) -> Response {
    mutate(Mutation::AgentArtifactAllow(request), app, headers, remote).await
}

fn execute_runtime_agent_autonomy_run(
    app: &SharedAppState,
    response: &AgentAutonomyMutationResponse,
) -> Result<Option<AgentRuntimeExecutionSummary>, String> {
    let Some(runtime) = app.soracloud_runtime.as_ref() else {
        return Ok(None);
    };
    let Some(run_id) = response.run_id.as_deref() else {
        return Ok(None);
    };

    let state_view = app.state.view();
    let record = state_view
        .world()
        .soracloud_agent_apartments()
        .get(response.apartment_name.as_str())
        .cloned()
        .ok_or_else(|| {
            format!(
                "apartment `{}` was committed without a readable authoritative record",
                response.apartment_name
            )
        })?;
    if !record
        .manifest
        .tool_capabilities
        .iter()
        .any(|capability| capability.tool == "soracloud.hf.infer")
    {
        return Ok(None);
    }
    let approved_run = record
        .autonomy_run_history
        .iter()
        .find(|run| run.run_id == run_id)
        .ok_or_else(|| {
            format!(
                "apartment `{}` does not contain approved run `{run_id}` after commit",
                response.apartment_name
            )
        })?;
    let observed_height = u64::try_from(state_view.height()).unwrap_or(u64::MAX);
    let observed_block_hash = state_view.latest_block_hash().map(Hash::from);
    drop(state_view);

    let request = SoracloudApartmentExecutionRequest {
        observed_height,
        observed_block_hash,
        apartment_name: response.apartment_name.clone(),
        process_generation: record.process_generation,
        operation: format!("autonomy-run:{run_id}"),
        request_commitment: approved_run.request_commitment,
    };
    runtime.execute_apartment(request).map_err(|error| {
        format!(
            "runtime execution for apartment `{}` run `{run_id}` failed: {}",
            response.apartment_name, error.message
        )
    })?;
    read_agent_runtime_execution_summary(
        runtime.state_dir().as_path(),
        &response.apartment_name,
        run_id,
    )
    .map_err(|error| error.message)
}

fn build_authoritative_agent_runtime_receipt_instruction(
    app: &SharedAppState,
    runtime_execution: &AgentRuntimeExecutionSummary,
) -> Result<Option<InstructionBox>, String> {
    let Some(runtime_receipt) = runtime_execution.runtime_receipt.as_ref() else {
        return Ok(None);
    };
    {
        let state_view = app.state.view();
        if state_view
            .world()
            .soracloud_runtime_receipts()
            .get(&runtime_receipt.receipt_id)
            .is_some()
        {
            return Ok(None);
        }
    }
    Ok(Some(InstructionBox::from(
        isi::soracloud::RecordSoracloudRuntimeReceipt {
            receipt: SoraRuntimeReceiptV1 {
                schema_version: iroha_data_model::soracloud::SORA_RUNTIME_RECEIPT_VERSION_V1,
                receipt_id: runtime_receipt.receipt_id,
                service_name: runtime_receipt
                    .service_name
                    .parse()
                    .map_err(|error| format!("invalid runtime receipt service name: {error}"))?,
                service_version: runtime_receipt.service_version.clone(),
                handler_name: runtime_receipt
                    .handler_name
                    .parse()
                    .map_err(|error| format!("invalid runtime receipt handler name: {error}"))?,
                handler_class: runtime_receipt.handler_class,
                request_commitment: runtime_receipt.request_commitment,
                result_commitment: runtime_receipt.result_commitment,
                certified_by: runtime_receipt.certified_by,
                emitted_sequence: runtime_receipt.emitted_sequence,
                placement_id: runtime_receipt.placement_id,
                selected_validator_account_id: runtime_receipt
                    .selected_validator_account_id
                    .clone(),
                selected_peer_id: runtime_receipt.selected_peer_id.clone(),
                mailbox_message_id: None,
                journal_artifact_hash: runtime_receipt.journal_artifact_hash,
                checkpoint_artifact_hash: runtime_receipt.checkpoint_artifact_hash,
            },
        },
    )))
}

fn build_authoritative_agent_autonomy_execution_audit_instruction(
    app: &SharedAppState,
    apartment_name: &str,
    process_generation: u64,
    runtime_execution: &AgentRuntimeExecutionSummary,
    runtime_receipt_id: Option<Hash>,
) -> Result<Option<InstructionBox>, String> {
    {
        let state_view = app.state.view();
        if state_view
            .world()
            .soracloud_agent_apartment_audit_events()
            .iter()
            .filter_map(|(_sequence, event)| {
                (event.action == SoraAgentApartmentActionV1::AutonomyRunExecuted
                    && event.apartment_name.as_ref() == apartment_name
                    && event.run_id.as_deref() == Some(runtime_execution.run_id.as_str()))
                .then_some(event)
            })
            .max_by_key(|event| event.sequence)
            .filter(|event| event.result_commitment == Some(runtime_execution.result_commitment))
            .is_some()
        {
            return Ok(None);
        }
    }

    Ok(Some(InstructionBox::from(
        isi::soracloud::RecordSoracloudAgentAutonomyExecution {
            apartment_name: apartment_name.parse().map_err(|error| {
                format!("invalid apartment execution audit apartment name: {error}")
            })?,
            run_id: runtime_execution.run_id.clone(),
            process_generation,
            succeeded: runtime_execution.succeeded,
            result_commitment: runtime_execution.result_commitment,
            service_name: runtime_execution
                .service_name
                .as_deref()
                .map(str::parse)
                .transpose()
                .map_err(|error| {
                    format!("invalid apartment execution audit service name: {error}")
                })?,
            service_version: runtime_execution.service_version.clone(),
            handler_name: runtime_execution
                .handler_name
                .as_deref()
                .map(str::parse)
                .transpose()
                .map_err(|error| {
                    format!("invalid apartment execution audit handler name: {error}")
                })?,
            runtime_receipt_id: runtime_receipt_id.or_else(|| {
                runtime_execution
                    .runtime_receipt
                    .as_ref()
                    .map(|receipt| receipt.receipt_id)
            }),
            journal_artifact_hash: Some(runtime_execution.journal_artifact_hash),
            checkpoint_artifact_hash: runtime_execution.checkpoint_artifact_hash,
            error: runtime_execution.error.clone(),
        },
    )))
}

pub(crate) async fn handle_agent_autonomy_run(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoJson(request): NoritoJson<SignedAgentAutonomyRunRequest>,
) -> Response {
    mutate(Mutation::AgentAutonomyRun(request), app, headers, remote).await
}

pub(crate) async fn handle_agent_autonomy_run_finalize(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoJson(request): NoritoJson<AgentAutonomyFinalizeRequest>,
) -> Response {
    if let Some(response) = soracloud_access_error(
        &app,
        &headers,
        remote.ip(),
        "v1/soracloud/agent/autonomy/run",
    )
    .await
    {
        return response;
    }
    let signer = match require_soracloud_request_signer(&headers) {
        Ok(signer) => signer,
        Err(err) => return err.into_response(),
    };
    let apartment_name = match parse_name(&request.apartment_name, "apartment_name") {
        Ok(apartment_name) => apartment_name,
        Err(err) => return err.into_response(),
    };
    let run_id = request.run_id.trim();
    if run_id.is_empty() {
        return SoracloudError::bad_request("run_id must not be empty").into_response();
    }

    let response = {
        let state_view = app.state.view();
        let world = state_view.world();
        let record = match world
            .soracloud_agent_apartments()
            .get(apartment_name.as_ref())
            .cloned()
        {
            Some(record) => record,
            None => {
                return SoracloudError::not_found(format!(
                    "apartment `{apartment_name}` not found in authoritative Soracloud state"
                ))
                .into_response();
            }
        };
        let run = match record
            .autonomy_run_history
            .iter()
            .find(|run| run.run_id == run_id)
            .cloned()
        {
            Some(run) => run,
            None => {
                return SoracloudError::not_found(format!(
                    "approved autonomy run `{run_id}` not found for apartment `{apartment_name}`"
                ))
                .into_response();
            }
        };
        let event = match world
            .soracloud_agent_apartment_audit_events()
            .get(&run.approved_sequence)
            .cloned()
            .filter(|event| {
                event.action == SoraAgentApartmentActionV1::AutonomyRunApproved
                    && event.apartment_name == apartment_name
                    && event.run_id.as_deref() == Some(run_id)
            }) {
            Some(event) => event,
            None => {
                return SoracloudError::conflict(format!(
                    "autonomy approval audit event for apartment `{apartment_name}` run `{run_id}` is missing from authoritative state"
                ))
                .into_response();
            }
        };
        if event.signer != signer.request_signer {
            return SoracloudError::unauthorized(
                "agent autonomy finalize signer must match the original run approval signer",
            )
            .into_response();
        }
        match authoritative_agent_autonomy_mutation_response(&app, &record, &event) {
            Ok(response) => response,
            Err(err) => return err.into_response(),
        }
    };

    let runtime_execution = match execute_runtime_agent_autonomy_run(&app, &response) {
        Ok(runtime_execution) => runtime_execution,
        Err(error) => return SoracloudError::conflict(error).into_response(),
    };
    let Some(runtime_execution) = runtime_execution else {
        return soracloud_draft_response(&signer, Vec::new());
    };
    let runtime_receipt_id = runtime_execution
        .runtime_receipt
        .as_ref()
        .map(|receipt| receipt.receipt_id);
    let mut instructions = Vec::new();
    match build_authoritative_agent_runtime_receipt_instruction(&app, &runtime_execution) {
        Ok(Some(instruction)) => instructions.push(instruction),
        Ok(None) => {}
        Err(error) => return SoracloudError::conflict(error).into_response(),
    }
    match build_authoritative_agent_autonomy_execution_audit_instruction(
        &app,
        response.apartment_name.as_str(),
        response.process_generation,
        &runtime_execution,
        runtime_receipt_id,
    ) {
        Ok(Some(instruction)) => instructions.push(instruction),
        Ok(None) => {}
        Err(error) => return SoracloudError::conflict(error).into_response(),
    }
    soracloud_draft_response(&signer, instructions)
}

pub(crate) async fn handle_agent_autonomy_status(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoQuery(query): NoritoQuery<AgentAutonomyStatusQuery>,
) -> Response {
    if let Some(response) = soracloud_access_error(
        &app,
        &headers,
        remote.ip(),
        "v1/soracloud/agent/autonomy/status",
    )
    .await
    {
        return response;
    }

    authoritative_agent_autonomy_status_response(&app, &query.apartment_name)
        .map(JsonBody)
        .into_response()
}

pub(crate) async fn handle_health_compliance_report(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    NoritoQuery(query): NoritoQuery<HealthComplianceReportQuery>,
) -> Response {
    if let Some(response) = soracloud_access_error(
        &app,
        &headers,
        remote.ip(),
        "v1/soracloud/health/compliance/report",
    )
    .await
    {
        return response;
    }

    let limit = query
        .limit
        .and_then(|value| usize::try_from(value).ok())
        .unwrap_or(DEFAULT_HEALTH_COMPLIANCE_LIMIT)
        .max(1);
    authoritative_health_compliance_report(
        &app,
        query.service_name.as_deref(),
        query.jurisdiction_tag.as_deref(),
        limit,
    )
    .map(JsonBody)
    .into_response()
}

#[cfg(test)]
mod tests;
