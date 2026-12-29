//! Soracloud deployment helpers (`init/deploy/status/upgrade/rollback/rollout`).
//!
//! Offline helpers scaffold manifests, plan workspaces, and produce canonical
//! deployment artifacts. Mutation and status commands validate request inputs
//! locally and then call the authoritative Soracloud control plane through
//! Torii. Model-training, Hugging Face shared-lease, and weight-lifecycle
//! helpers also execute through live Torii endpoints. Outbound mutation DTOs
//! carry signed provenance only; single-signature account headers use canonical
//! lowercase hex while signed bodies and paths retain I105. Protected GETs
//! require the exact NetworkId and local key.

use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Read as _, Seek as _, SeekFrom, Write as _},
    num::{NonZeroU16, NonZeroU32, NonZeroU64},
    path::{Path, PathBuf},
    process::Command as ProcessCommand,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use eyre::{Report, Result, WrapErr, eyre};
use iroha::{
    client::{
        CANONICAL_REQUEST_WITNESS_MAX_DECODED_BYTES_V1, Client, canonical_network_request_hash,
        canonical_network_request_signature_message, canonical_request_account_header_value,
        canonical_request_signature_header_value, canonical_request_timestamp_header_value,
        canonical_request_witness_header_value,
    },
    config::Config as ClientConfig,
    data_model::{
        Encode,
        account::AccountId,
        asset::AssetDefinitionId,
        isi::{InstructionBox, decode_instruction_from_pair},
        metadata::Metadata,
        name::Name,
        smart_contract::manifest::ManifestProvenance,
        soracloud::{
            AgentApartmentManifestV1, CANONICAL_REQUEST_WITNESS_VERSION_V1,
            CanonicalRequestWitnessV1, SORA_APP_INFRA_MANIFEST_VERSION_V1,
            SORA_APP_INFRA_SERVICE_REF_VERSION_V1, SORA_APP_ROUTE_PROJECTION_VERSION_V1,
            SORA_APP_STATIC_SITE_BINDING_VERSION_V1, SORA_DEPLOYMENT_BUNDLE_VERSION_V1,
            SORA_INROU_MANIFEST_VERSION_V1, SORA_MODEL_HOST_CAPABILITY_RECORD_VERSION_V1,
            SORA_STATE_BINDING_VERSION_V1, SecretEnvelopeV1, SoraAppInfraManifestV1,
            SoraAppInfraServiceRefV1, SoraAppRouteProjectionV1, SoraAppStaticSiteBindingV1,
            SoraArtifactDistributionPolicyV1, SoraArtifactKindV1, SoraArtifactRefV1,
            SoraCertifiedResponsePolicyV1, SoraContainerManifestV1, SoraContainerRuntimeV1,
            SoraDeploymentBundleV1, SoraHfBackendFamilyV1, SoraHfModelFormatV1, SoraInrouGuestOsV1,
            SoraInrouManifestV1, SoraLeaseVolumeBindingV1, SoraLeaseVolumeKindV1,
            SoraMailboxContractV1, SoraModelHostCapabilityRecordV1, SoraNetworkAllowlistEntryV1,
            SoraNetworkPolicyV1, SoraPublishedInrouGuestImageArtifactV1, SoraRouteTargetV1,
            SoraRouteVisibilityV1, SoraServiceExecutionPlaneV1, SoraServiceHandlerClassV1,
            SoraServiceHandlerV1, SoraServiceManifestV1, SoraStateBindingV1, SoraStateEncryptionV1,
            SoraStateMutabilityV1, SoraStateScopeV1, SoraTlsModeV1, SoraUploadedModelBundleV1,
            encode_agent_artifact_allow_provenance_payload,
            encode_agent_autonomy_run_provenance_payload, encode_agent_deploy_provenance_payload,
            encode_agent_lease_renew_provenance_payload,
            encode_agent_message_ack_provenance_payload,
            encode_agent_message_send_provenance_payload,
            encode_agent_policy_revoke_provenance_payload, encode_agent_restart_provenance_payload,
            encode_agent_wallet_approve_provenance_payload,
            encode_agent_wallet_spend_provenance_payload, encode_app_infra_provenance_payload,
            encode_bundle_with_materials_provenance_payload,
            encode_delete_service_config_provenance_payload,
            encode_delete_service_secret_provenance_payload,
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
            encode_set_service_secret_provenance_payload,
            encode_training_job_checkpoint_provenance_payload,
            encode_training_job_retry_provenance_payload,
            encode_training_job_start_provenance_payload,
            encode_uploaded_model_bundle_register_provenance_payload,
            encode_uploaded_model_finalize_provenance_payload,
        },
        sorafs::pin_registry::StorageClass,
        transaction::{Executable, FeePaymentIntent},
    },
};
use iroha_core::soracloud_runtime::{
    HF_GENERATED_AGENT_AUTONOMY_BUDGET_UNITS, HF_GENERATED_AGENT_LEASE_TICKS,
    build_soracloud_hf_generated_agent_manifest, build_soracloud_hf_generated_service_bundle,
};
use iroha_crypto::{Hash, KeyPair, Signature};
use iroha_primitives::{json::Json, numeric::Quantity};
use norito::json::{self, JsonDeserialize, JsonSerialize};
use rand::{
    rand_core::{TryCryptoRng, TryRngCore as _},
    rngs::OsRng,
};
use reqwest::{
    blocking::Client as BlockingHttpClient,
    header::{self, HeaderValue},
};
#[cfg(test)]
use sha2::{Digest as _, Sha256};
use sorafs_car::{
    CarBuildPlan, CarChunk, CarWriter,
    bundle_archive::{
        BUNDLE_ARCHIVE_PROTOCOL_MAX_COMPRESSED_BYTES, BundleArchiveFile, write_gzip_ustar,
    },
    compute_por_root,
};
use sorafs_manifest::{
    ChunkingProfileV1, CouncilSignature, DagCodecId, GovernanceProofs, ManifestBuilder, ManifestV1,
    MetadataEntry, PinPolicy, StorageClass as ManifestStorageClass, chunker_registry,
};
use tiny_keccak::{Hasher as _, Sha3};

#[cfg(test)]
use iroha::data_model::{
    nexus::{DataSpaceId, FeeDebitSource},
    soracloud::{
        SORA_UPLOADED_MODEL_BUNDLE_VERSION_V1, SORA_UPLOADED_MODEL_ENCRYPTION_RECIPIENT_VERSION_V1,
        SORA_UPLOADED_MODEL_WRAPPED_KEY_VERSION_V1, SoraUploadedModelEncryptionRecipientV1,
        SoraUploadedModelKeyEncapsulationV1, SoraUploadedModelKeyWrapAeadV1,
        SoraUploadedModelRuntimeFormatV1, SoraUploadedModelWrappedKeyV1,
    },
    transaction::SignedTransaction,
};
#[cfg(test)]
use iroha_torii_shared::{
    FeeQuoteDecision, FeeQuoteObservation, FeeQuoteRequest, FeeQuoteResponse,
};

use crate::{Run, RunContext};

const DEFAULT_CONTAINER_MANIFEST: &str = "fixtures/soracloud/sora_container_manifest_v1.json";
const DEFAULT_SERVICE_MANIFEST: &str = "fixtures/soracloud/sora_service_manifest_v1.json";
const DEFAULT_AGENT_APARTMENT_MANIFEST: &str =
    "fixtures/soracloud/agent_apartment_manifest_v1.json";
const SORACLOUD_APP_MANIFEST_VERSION_V1: u16 = 1;
const AGENT_AUTONOMY_DEFAULT_BUDGET_UNITS: u64 = 10_000;
const AGENT_AUTONOMY_MAX_HASH_BYTES: usize = 256;
const AGENT_AUTONOMY_MAX_REQUEST_BYTES: usize = 16 * 1024;
const HF_DEFAULT_RESOLVED_REVISION: &str = "main";
const HF_REPO_ID_MAX_BYTES: usize = 256;
const HF_REVISION_MAX_BYTES: usize = 160;
const HF_MODEL_NAME_MAX_BYTES: usize = 128;
const APP_STATIC_SITE_CONFIG_NAME: &str = "soracloud/app_static_site";
const PUBLIC_SERVICE_DISCOVERY_CONFIG_NAME: &str = "soracloud/public_service_discovery";
const APP_STATIC_SITE_BINDING_SCHEMA_VERSION_V1: u16 = 1;
const PUBLIC_SERVICE_DISCOVERY_SCHEMA_VERSION_V1: u16 = 1;
const APP_STATIC_SITE_INDEX_DOCUMENT: &str = "index.html";
const PUBLIC_SERVICE_DISCOVERY_INDEX_DOCUMENT: &str = "index.json";
const SORAFS_DEFAULT_PIN_RETENTION_EPOCHS: u64 = 86_400;
const INROU_BUNDLE_PACK_MAX_ARCHIVE_BYTES: u64 = BUNDLE_ARCHIVE_PROTOCOL_MAX_COMPRESSED_BYTES;
const INROU_BUNDLE_PACK_MAX_SOURCE_BYTES: u64 = INROU_BUNDLE_PACK_MAX_ARCHIVE_BYTES - 1024 * 1024;
const INROU_BUNDLE_PACK_TEMP_ATTEMPTS: usize = 16;
const HEADER_IROHA_ACCOUNT: &str = "X-Iroha-Account";
const HEADER_IROHA_TIMESTAMP_MS: &str = "X-Iroha-Timestamp-Ms";
const HEADER_IROHA_NONCE: &str = "X-Iroha-Nonce";
const HEADER_IROHA_SIGNATURE: &str = "X-Iroha-Signature";
const HEADER_IROHA_WITNESS: &str = "X-Iroha-Witness";
const SORACLOUD_HTTP_WITNESS_FILE_MAX_BYTES_V1: u64 =
    (CANONICAL_REQUEST_WITNESS_MAX_DECODED_BYTES_V1 * 2) as u64;

thread_local! {
    static SORACLOUD_SUBMISSION_CONFIG: RefCell<Option<ClientConfig>> = const { RefCell::new(None) };
    static SORACLOUD_FEE_PAYMENT: RefCell<Option<Result<FeePaymentIntent, String>>> = const { RefCell::new(None) };
}

/// Soracloud control-plane commands.
#[derive(clap::Subcommand, Debug)]
pub enum Command {
    /// Scaffold and deploy multi-service Soracloud apps.
    #[command(subcommand)]
    App(AppCommand),
    /// Single-service Soracloud manifest and control-plane helpers.
    #[command(subcommand)]
    Service(ServiceCommand),
    /// Soracloud model-training and model-registry helpers.
    #[command(subcommand)]
    Model(ModelCommand),
    /// Shared Hugging Face lease-pool helpers.
    #[command(subcommand)]
    Hf(HfCommand),
    /// Persistent Soracloud agent/apartment helpers.
    #[command(subcommand)]
    Agent(AgentCommand),
}

impl Command {
    pub(crate) fn allows_fallback_config(&self) -> bool {
        match self {
            Self::App(command) => command.allows_fallback_config(),
            Self::Service(command) => command.allows_fallback_config(),
            Self::Model(command) => command.allows_fallback_config(),
            Self::Hf(command) => command.allows_fallback_config(),
            Self::Agent(command) => command.allows_fallback_config(),
        }
    }
}

#[derive(clap::Subcommand, Debug)]
pub enum ServiceCommand {
    /// Scaffold baseline container/service manifests.
    Init(InitArgs),
    /// Pack one regular file into a deterministic canonical Inrou bundle.
    #[command(name = "bundle-pack")]
    BundlePack(BundlePackArgs),
    /// Validate one service pair locally and print the local runtime/workspace plan.
    #[command(name = "plan")]
    LocalPlan(LocalPlanArgs),
    /// Run the manifest-adjacent local dev entrypoint for a single service workspace.
    #[command(name = "dev")]
    LocalDev(LocalDevArgs),
    /// Run the manifest-adjacent build and sync entrypoint for a single service workspace.
    #[command(name = "build")]
    BuildAndSync(BuildAndSyncArgs),
    /// Run the manifest-adjacent deploy entrypoint for a single service workspace.
    DeployWorkspace(WorkspaceMutationArgs),
    /// Run the manifest-adjacent upgrade entrypoint for a single service workspace.
    UpgradeWorkspace(WorkspaceMutationArgs),
    /// Recompute Soracloud manifest hashes after local edits or bundle rebuilds.
    SyncManifests(SyncManifestsArgs),
    /// Validate manifests and register a new service deployment.
    Deploy(ServiceMutationArgs),
    /// Show authoritative Soracloud service state (all services or one service).
    Status(StatusArgs),
    /// Record or replace an authoritative service config entry.
    ConfigSet(ConfigSetArgs),
    /// Delete an authoritative service config entry.
    ConfigDelete(ConfigDeleteArgs),
    /// Query authoritative service config state.
    ConfigStatus(ConfigStatusArgs),
    /// Record or replace an authoritative service secret entry.
    SecretSet(SecretSetArgs),
    /// Delete an authoritative service secret entry.
    SecretDelete(SecretDeleteArgs),
    /// Query authoritative service secret state.
    SecretStatus(SecretStatusArgs),
    /// Validate manifests and upgrade an existing deployed service.
    Upgrade(ServiceMutationArgs),
    /// Roll back a deployed service to a previous (or specified) version.
    Rollback(RollbackArgs),
    /// Advance or fail a rollout step using health-gated canary controls.
    Rollout(RolloutArgs),
}

#[derive(clap::Subcommand, Debug)]
pub enum AgentCommand {
    /// Register a persistent AI apartment manifest in the live control plane.
    #[command(name = "deploy")]
    Deploy(AgentDeployArgs),
    /// Renew an apartment lease in the live control plane.
    #[command(name = "lease-renew")]
    LeaseRenew(AgentLeaseRenewArgs),
    /// Request deterministic apartment restart in the live control plane.
    #[command(name = "restart")]
    Restart(AgentRestartArgs),
    /// Show authoritative apartment runtime status.
    #[command(name = "status")]
    Status(AgentStatusArgs),
    /// Submit an apartment wallet spend request under policy guardrails.
    #[command(name = "wallet-spend")]
    WalletSpend(AgentWalletSpendArgs),
    /// Approve a pending apartment wallet spend request.
    #[command(name = "wallet-approve")]
    WalletApprove(AgentWalletApproveArgs),
    /// Revoke an apartment policy capability.
    #[command(name = "policy-revoke")]
    PolicyRevoke(AgentPolicyRevokeArgs),
    /// Send a deterministic mailbox message between apartments.
    #[command(name = "message-send")]
    MessageSend(AgentMessageSendArgs),
    /// Acknowledge (consume) a mailbox message from an apartment queue.
    #[command(name = "message-ack")]
    MessageAck(AgentMessageAckArgs),
    /// Inspect mailbox queue state for an apartment.
    #[command(name = "mailbox-status")]
    MailboxStatus(AgentMailboxStatusArgs),
    /// Add an artifact hash (and optional provenance hash) to autonomy allowlist.
    #[command(name = "artifact-allow")]
    ArtifactAllow(AgentArtifactAllowArgs),
    /// Approve an autonomous run under allowlist/provenance/budget guardrails.
    #[command(name = "autonomy-run")]
    AutonomyRun(AgentAutonomyRunArgs),
    /// Show autonomous-run policy state for an apartment.
    #[command(name = "autonomy-status")]
    AutonomyStatus(AgentAutonomyStatusArgs),
}

#[derive(clap::Subcommand, Debug)]
pub enum ModelCommand {
    /// Start a distributed training job in live Torii control-plane mode.
    TrainingJobStart(TrainingJobStartArgs),
    /// Record a training checkpoint in live Torii control-plane mode.
    TrainingJobCheckpoint(TrainingJobCheckpointArgs),
    /// Submit a training retry request in live Torii control-plane mode.
    TrainingJobRetry(TrainingJobRetryArgs),
    /// Query training job status in live Torii control-plane mode.
    TrainingJobStatus(TrainingJobStatusArgs),
    /// Register model-artifact metadata in live Torii control-plane mode.
    #[command(name = "artifact-register")]
    ArtifactRegister(ModelArtifactRegisterArgs),
    /// Query model-artifact status in live Torii control-plane mode.
    #[command(name = "artifact-status")]
    ArtifactStatus(ModelArtifactStatusArgs),
    /// Register a model weight version in live Torii control-plane mode.
    #[command(name = "weight-register")]
    WeightRegister(ModelWeightRegisterArgs),
    /// Promote a model weight version in live Torii control-plane mode.
    #[command(name = "weight-promote")]
    WeightPromote(ModelWeightPromoteArgs),
    /// Roll back a model weight version in live Torii control-plane mode.
    #[command(name = "weight-rollback")]
    WeightRollback(ModelWeightRollbackArgs),
    /// Query model weight status in live Torii control-plane mode.
    #[command(name = "weight-status")]
    WeightStatus(ModelWeightStatusArgs),
    /// Fetch the active uploaded-model encryption recipient from Torii.
    #[command(name = "upload-encryption-recipient")]
    UploadEncryptionRecipient(ModelUploadEncryptionRecipientArgs),
    /// Register a SoraFS-backed uploaded-model bundle into the model registry.
    #[command(name = "upload-register")]
    UploadRegister(ModelUploadRegisterArgs),
    /// Query SoraFS-backed uploaded-model storage and registry status.
    #[command(name = "upload-status")]
    UploadStatus(ModelUploadStatusArgs),
    /// Advertise validator-host capabilities for authoritative HF placement.
    #[command(name = "host-advertise")]
    HostAdvertise(ModelHostAdvertiseArgs),
    /// Refresh the heartbeat TTL for an advertised model host.
    #[command(name = "host-heartbeat")]
    HostHeartbeat(ModelHostHeartbeatArgs),
    /// Withdraw an advertised model host capability.
    #[command(name = "host-withdraw")]
    HostWithdraw(ModelHostWithdrawArgs),
    /// Query authoritative model-host capability adverts.
    #[command(name = "host-status")]
    HostStatus(ModelHostStatusArgs),
}

#[derive(clap::Subcommand, Debug)]
pub enum HfCommand {
    /// Join or create a shared Hugging Face lease pool in live Torii control-plane mode.
    #[command(name = "deploy")]
    Deploy(HfDeployArgs),
    /// Query shared Hugging Face lease pool status in live Torii control-plane mode.
    #[command(name = "status")]
    Status(HfStatusArgs),
    /// Leave a shared Hugging Face lease pool in live Torii control-plane mode.
    #[command(name = "lease-leave")]
    LeaseLeave(HfLeaseLeaveArgs),
    /// Renew an expired or drained shared Hugging Face lease pool window.
    #[command(name = "lease-renew")]
    LeaseRenew(HfLeaseRenewArgs),
}

#[derive(clap::Subcommand, Debug)]
pub enum AppCommand {
    /// Scaffold a buildable single-service or split-plane Soracloud app workspace.
    Init(AppInitArgs),
    /// Validate a mixed app manifest and print the local split-plane route/runtime plan.
    #[command(name = "plan")]
    LocalPlan(AppLocalPlanArgs),
    /// Fail-closed validation for a scaffolded app workspace before release.
    Doctor(AppDoctorArgs),
    /// Run the manifest-adjacent local dev entrypoint for a scaffolded app workspace.
    #[command(name = "dev")]
    LocalDev(AppLocalDevArgs),
    /// Run the manifest-adjacent app build and manifest-sync entrypoint.
    #[command(name = "build")]
    BuildAndSync(AppBuildAndSyncArgs),
    /// Simulate a prod-like release locally without live Torii mutation.
    Simulate(AppSimulateArgs),
    /// Build, sync, and then deploy or upgrade every service referenced by an app manifest.
    Release(AppReleaseArgs),
    /// Deploy every service referenced by an app manifest.
    Deploy(AppDeployArgs),
    /// Upgrade every service referenced by an app manifest.
    Upgrade(AppDeployArgs),
    /// Show app-scoped Soracloud service status from the control plane.
    Status(AppStatusArgs),
}

impl AppCommand {
    fn allows_fallback_config(&self) -> bool {
        matches!(
            self,
            Self::Init(_)
                | Self::LocalPlan(_)
                | Self::Doctor(_)
                | Self::LocalDev(_)
                | Self::BuildAndSync(_)
                | Self::Simulate(_)
                | Self::Status(_)
        )
    }

    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let account = context.config().account.clone();
        let key_pair = context.config().key_pair.clone();
        match self {
            Self::Init(args) => context.print_data(&args.run()?),
            Self::LocalPlan(args) => context.print_data(&args.run()?),
            Self::Doctor(args) => context.print_data(&args.run()?),
            Self::LocalDev(args) => context.print_data(&args.run()?),
            Self::BuildAndSync(args) => context.print_data(&args.run()?),
            Self::Simulate(args) => context.print_data(&args.run(&account, &key_pair)?),
            Self::Release(args) => context.print_data(&args.run(&account, &key_pair)?),
            Self::Deploy(args) => {
                context.print_data(&args.run(MutationMode::Deploy, &account, &key_pair)?)
            }
            Self::Upgrade(args) => {
                context.print_data(&args.run(MutationMode::Upgrade, &account, &key_pair)?)
            }
            Self::Status(args) => context.print_data(&args.run()?),
        }
    }
}

impl Run for Command {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        SORACLOUD_SUBMISSION_CONFIG.with(|slot| {
            *slot.borrow_mut() = Some(context.config().clone());
        });
        SORACLOUD_FEE_PAYMENT.with(|slot| {
            *slot.borrow_mut() = Some(
                context
                    .transaction_fee_payment()
                    .map_err(|error| format!("{error:#}")),
            );
        });
        match self {
            Command::App(command) => command.run(context),
            Command::Service(command) => command.run(context),
            Command::Model(command) => command.run(context),
            Command::Hf(command) => command.run(context),
            Command::Agent(command) => command.run(context),
        }
    }
}

impl ServiceCommand {
    fn allows_fallback_config(&self) -> bool {
        matches!(
            self,
            Self::Init(_)
                | Self::BundlePack(_)
                | Self::LocalPlan(_)
                | Self::LocalDev(_)
                | Self::BuildAndSync(_)
                | Self::DeployWorkspace(_)
                | Self::UpgradeWorkspace(_)
                | Self::SyncManifests(_)
                | Self::Status(_)
                | Self::ConfigStatus(_)
                | Self::SecretStatus(_)
        )
    }

    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let account = context.config().account.clone();
        let key_pair = context.config().key_pair.clone();
        match self {
            Self::Init(args) => context.print_data(&args.run()?),
            Self::BundlePack(args) => context.print_data(&args.run()?),
            Self::LocalPlan(args) => context.print_data(&args.run()?),
            Self::LocalDev(args) => context.print_data(&args.run()?),
            Self::BuildAndSync(args) => context.print_data(&args.run()?),
            Self::DeployWorkspace(args) => context.print_data(&args.run(MutationMode::Deploy)?),
            Self::UpgradeWorkspace(args) => context.print_data(&args.run(MutationMode::Upgrade)?),
            Self::SyncManifests(args) => context.print_data(&args.run()?),
            Self::Deploy(args) => {
                context.print_data(&args.run(MutationMode::Deploy, &account, &key_pair)?)
            }
            Self::Status(args) => context.print_data(&args.run()?),
            Self::ConfigSet(args) => context.print_data(&args.run(&account, &key_pair)?),
            Self::ConfigDelete(args) => context.print_data(&args.run(&account, &key_pair)?),
            Self::ConfigStatus(args) => context.print_data(&args.run()?),
            Self::SecretSet(args) => context.print_data(&args.run(&account, &key_pair)?),
            Self::SecretDelete(args) => context.print_data(&args.run(&account, &key_pair)?),
            Self::SecretStatus(args) => context.print_data(&args.run()?),
            Self::Upgrade(args) => {
                context.print_data(&args.run(MutationMode::Upgrade, &account, &key_pair)?)
            }
            Self::Rollback(args) => context.print_data(&args.run(&account, &key_pair)?),
            Self::Rollout(args) => context.print_data(&args.run(&account, &key_pair)?),
        }
    }
}

impl AgentCommand {
    fn allows_fallback_config(&self) -> bool {
        matches!(
            self,
            Self::Status(_) | Self::MailboxStatus(_) | Self::AutonomyStatus(_)
        )
    }

    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let key_pair = context.config().key_pair.clone();
        match self {
            Self::Deploy(args) => context.print_data(&args.run(&key_pair)?),
            Self::LeaseRenew(args) => context.print_data(&args.run(&key_pair)?),
            Self::Restart(args) => context.print_data(&args.run(&key_pair)?),
            Self::Status(args) => context.print_data(&args.run()?),
            Self::WalletSpend(args) => context.print_data(&args.run(&key_pair)?),
            Self::WalletApprove(args) => context.print_data(&args.run(&key_pair)?),
            Self::PolicyRevoke(args) => context.print_data(&args.run(&key_pair)?),
            Self::MessageSend(args) => context.print_data(&args.run(&key_pair)?),
            Self::MessageAck(args) => context.print_data(&args.run(&key_pair)?),
            Self::MailboxStatus(args) => context.print_data(&args.run()?),
            Self::ArtifactAllow(args) => context.print_data(&args.run(&key_pair)?),
            Self::AutonomyRun(args) => context.print_data(&args.run(&key_pair)?),
            Self::AutonomyStatus(args) => context.print_data(&args.run()?),
        }
    }
}

impl ModelCommand {
    fn allows_fallback_config(&self) -> bool {
        matches!(
            self,
            Self::TrainingJobStatus(_)
                | Self::ArtifactStatus(_)
                | Self::WeightStatus(_)
                | Self::UploadEncryptionRecipient(_)
                | Self::UploadStatus(_)
                | Self::HostStatus(_)
        )
    }

    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let account = context.config().account.clone();
        let key_pair = context.config().key_pair.clone();
        match self {
            Self::TrainingJobStart(args) => context.print_data(&args.run(&account, &key_pair)?),
            Self::TrainingJobCheckpoint(args) => context.print_data(&args.run(&key_pair)?),
            Self::TrainingJobRetry(args) => context.print_data(&args.run(&key_pair)?),
            Self::TrainingJobStatus(args) => context.print_data(&args.run()?),
            Self::ArtifactRegister(args) => context.print_data(&args.run(&key_pair)?),
            Self::ArtifactStatus(args) => context.print_data(&args.run()?),
            Self::WeightRegister(args) => context.print_data(&args.run(&account, &key_pair)?),
            Self::WeightPromote(args) => context.print_data(&args.run(&key_pair)?),
            Self::WeightRollback(args) => context.print_data(&args.run(&key_pair)?),
            Self::WeightStatus(args) => context.print_data(&args.run()?),
            Self::UploadEncryptionRecipient(args) => context.print_data(&args.run()?),
            Self::UploadRegister(args) => context.print_data(&args.run(&account, &key_pair)?),
            Self::UploadStatus(args) => context.print_data(&args.run()?),
            Self::HostAdvertise(args) => context.print_data(&args.run(&account, &key_pair)?),
            Self::HostHeartbeat(args) => context.print_data(&args.run(&account, &key_pair)?),
            Self::HostWithdraw(args) => context.print_data(&args.run(&account, &key_pair)?),
            Self::HostStatus(args) => context.print_data(&args.run()?),
        }
    }
}

impl HfCommand {
    fn allows_fallback_config(&self) -> bool {
        matches!(self, Self::Status(_))
    }

    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let account = context.config().account.clone();
        let key_pair = context.config().key_pair.clone();
        match self {
            Self::Deploy(args) => context.print_data(&args.run(&account, &key_pair)?),
            Self::Status(args) => context.print_data(&args.run()?),
            Self::LeaseLeave(args) => context.print_data(&args.run(&account, &key_pair)?),
            Self::LeaseRenew(args) => context.print_data(&args.run(&account, &key_pair)?),
        }
    }
}

/// Arguments for `iroha soracloud service init`.
#[derive(clap::Args, Debug)]
pub struct InitArgs {
    /// Directory where manifests and template artifacts will be created.
    #[arg(long, value_name = "DIR", default_value = ".soracloud")]
    output_dir: PathBuf,
    /// Logical service name used in the scaffolded service manifest.
    #[arg(long, value_name = "NAME", default_value = "web_portal")]
    service_name: String,
    /// Version string used in the scaffolded service manifest.
    #[arg(long, value_name = "VERSION", default_value = "0.1.0")]
    service_version: String,
    /// Scaffolding template to generate in addition to control-plane manifests.
    #[arg(long, value_enum, default_value_t = InitTemplate::Baseline)]
    template: InitTemplate,
    /// Overwrite existing files in the output directory.
    #[arg(long)]
    overwrite: bool,
}

#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
enum InitTemplate {
    /// Generate only Soracloud control-plane manifests.
    #[default]
    Baseline,
    /// Generate a hosted HTTP Soracloud starter that targets Inrou.
    HttpService,
    /// Generate a Vue3/Vite static SPA starter with SoraFS publish workflow.
    Site,
    /// Generate a Vue3 SPA + API starter with deterministic challenge-signature auth.
    Webapp,
    /// Generate a private PII app starter with consent + retention workflows.
    PiiApp,
    /// Generate a Hayahi app starter with wallet sessions and Soracloud-backed state.
    HayahiApp,
}

impl InitTemplate {
    fn as_str(self) -> &'static str {
        match self {
            Self::Baseline => "baseline",
            Self::HttpService => "http-service",
            Self::Site => "site",
            Self::Webapp => "webapp",
            Self::PiiApp => "pii-app",
            Self::HayahiApp => "hayahi-app",
        }
    }
}

impl InitArgs {
    fn run(self) -> Result<InitOutput> {
        fs::create_dir_all(&self.output_dir).wrap_err_with(|| {
            format!(
                "failed to create output directory {}",
                self.output_dir.display()
            )
        })?;

        let service_name: Name = self
            .service_name
            .parse()
            .wrap_err("invalid --service-name for soracloud scaffold")?;
        ensure_nonempty_arg("--service-version", &self.service_version)?;

        let mut container =
            load_json::<SoraContainerManifestV1>(&workspace_fixture(DEFAULT_CONTAINER_MANIFEST))?;
        let mut service =
            load_json::<SoraServiceManifestV1>(&workspace_fixture(DEFAULT_SERVICE_MANIFEST))?;

        apply_init_template_defaults(self.template, &service_name, &mut service, &mut container)?;

        service.service_name = service_name;
        service.service_version = self.service_version;
        let container_hash = Hash::new(Encode::encode(&container));
        service.container.manifest_hash = container_hash;
        service.container.expected_schema_version = container.schema_version;

        let bundle = SoraDeploymentBundleV1 {
            schema_version: SORA_DEPLOYMENT_BUNDLE_VERSION_V1,
            container: container.clone(),
            service: service.clone(),
        };
        bundle.validate_for_admission()?;

        let container_path = self.output_dir.join("container_manifest.json");
        let service_path = self.output_dir.join("service_manifest.json");
        ensure_can_write(&container_path, self.overwrite)?;
        ensure_can_write(&service_path, self.overwrite)?;

        write_json(&container_path, &container)?;
        write_json(&service_path, &service)?;
        let template_artifacts = scaffold_init_template(
            self.template,
            &self.output_dir,
            service.service_name.as_ref(),
            self.overwrite,
        )?;

        Ok(InitOutput {
            template: self.template.as_str().to_owned(),
            container_manifest_path: container_path.to_string_lossy().into_owned(),
            service_manifest_path: service_path.to_string_lossy().into_owned(),
            container_manifest_hash: bundle.container_manifest_hash(),
            service_manifest_hash: bundle.service_manifest_hash(),
            template_artifacts,
        })
    }
}

/// Arguments for `soracloud service bundle-pack`.
#[derive(clap::Args, Debug)]
pub struct BundlePackArgs {
    /// Regular file, up to 511 MiB, whose bytes become the sole archive member.
    #[arg(long, value_name = "PATH")]
    source: PathBuf,
    /// Canonical relative path assigned to the file inside the bundle.
    #[arg(long, value_name = "ARCHIVE_PATH")]
    archive_path: String,
    /// Destination for the deterministic canonical gzip/USTAR archive (at most 512 MiB).
    #[arg(long, value_name = "PATH")]
    output: PathBuf,
    /// Store the archive member with canonical executable mode 0755.
    #[arg(long, default_value_t = false)]
    executable: bool,
}

impl BundlePackArgs {
    fn run(self) -> Result<BundlePackOutput> {
        let source = read_stable_bundle_pack_source(&self.source)?;
        reject_bundle_pack_source_output_alias(&self.source, &self.output, &source)?;

        let archive_member_mode = if self.executable { 0o755 } else { 0o644 };
        let archive_file = BundleArchiveFile::new(
            self.archive_path.as_str(),
            archive_member_mode,
            &source.payload,
        );
        let mut staged = BundlePackAtomicOutput::create(&self.output)?;
        let written_bytes = {
            let archive_writer = BundlePackArchiveWriter::new(
                staged.file_mut()?,
                INROU_BUNDLE_PACK_MAX_ARCHIVE_BYTES,
            );
            let archive_writer =
                write_gzip_ustar(archive_writer, &[archive_file]).wrap_err_with(|| {
                    format!(
                        "failed to encode canonical Inrou bundle member `{}`",
                        self.archive_path
                    )
                })?;
            archive_writer.written_bytes()
        };
        ensure_bundle_pack_archive_size_within_limit(written_bytes).wrap_err_with(|| {
            format!(
                "canonical Inrou bundle member `{}` exceeded the archive limit",
                self.archive_path,
            )
        })?;
        source.revalidate(&self.source)?;
        let (bundle_hash, bundle_size_bytes) =
            staged.finish_and_install(&self.output, &self.source, &source, written_bytes)?;

        Ok(BundlePackOutput {
            source_file: self.source.to_string_lossy().into_owned(),
            source_size_bytes: source.snapshot.size(),
            archive_member_path: self.archive_path,
            archive_member_mode,
            bundle_file: self.output.to_string_lossy().into_owned(),
            bundle_size_bytes,
            bundle_hash,
        })
    }
}

/// Arguments for `soracloud service sync-manifests`.
#[derive(clap::Args, Debug)]
pub struct SyncManifestsArgs {
    /// Path to a `SoracloudAppManifestV1` JSON document. When set, every
    /// referenced service manifest pair is synchronized.
    #[arg(long, value_name = "PATH")]
    app_manifest: Option<PathBuf>,
    /// Path to a `SoraContainerManifestV1` JSON document.
    #[arg(long, value_name = "PATH", default_value = DEFAULT_CONTAINER_MANIFEST)]
    container: PathBuf,
    /// Path to a `SoraServiceManifestV1` JSON document.
    #[arg(long, value_name = "PATH", default_value = DEFAULT_SERVICE_MANIFEST)]
    service: PathBuf,
    /// Optional compiled IVM/native bundle file used to refresh `container.bundle_hash`.
    #[arg(long, value_name = "PATH")]
    bundle_file: Option<PathBuf>,
}

impl SyncManifestsArgs {
    fn run(self) -> Result<SyncManifestsOutput> {
        if let Some(app_manifest_path) = self.app_manifest.as_ref() {
            let manifest: SoracloudAppManifestV1 = load_json(app_manifest_path)?;
            manifest.validate()?;
            let manifest_dir = app_manifest_path
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .to_path_buf();
            let services =
                sync_app_manifest_service_refs(&manifest, &manifest_dir).wrap_err_with(|| {
                    format!(
                        "failed to synchronize Soracloud app manifest {}",
                        app_manifest_path.display()
                    )
                })?;
            return Ok(SyncManifestsOutput {
                app_manifest_path: Some(app_manifest_path.to_string_lossy().into_owned()),
                container_manifest_path: None,
                service_manifest_path: None,
                container_manifest_hash: None,
                service_manifest_hash: None,
                bundle_file: None,
                bundle_hash: None,
                services,
            });
        }

        let synced = sync_manifest_pair(
            &self.container,
            &self.service,
            self.bundle_file.as_deref(),
            None,
        )?;
        Ok(SyncManifestsOutput {
            app_manifest_path: None,
            container_manifest_path: Some(synced.container_manifest_path.clone()),
            service_manifest_path: Some(synced.service_manifest_path.clone()),
            container_manifest_hash: Some(synced.container_manifest_hash),
            service_manifest_hash: Some(synced.service_manifest_hash),
            bundle_file: synced.bundle_file.clone(),
            bundle_hash: Some(synced.bundle_hash),
            services: Vec::new(),
        })
    }
}

/// Arguments for `soracloud service plan`.
#[derive(clap::Args, Debug)]
pub struct LocalPlanArgs {
    /// Path to a `SoraContainerManifestV1` JSON document.
    #[arg(long, value_name = "PATH", default_value = DEFAULT_CONTAINER_MANIFEST)]
    container: PathBuf,
    /// Path to a `SoraServiceManifestV1` JSON document.
    #[arg(long, value_name = "PATH", default_value = DEFAULT_SERVICE_MANIFEST)]
    service: PathBuf,
}

impl LocalPlanArgs {
    fn run(self) -> Result<ServiceLocalPlanOutput> {
        build_service_local_plan_output(&self.container, &self.service)
    }
}

/// Arguments for `soracloud service dev`.
#[derive(clap::Args, Debug)]
pub struct LocalDevArgs {
    /// Path to a `SoraContainerManifestV1` JSON document.
    #[arg(long, value_name = "PATH", default_value = DEFAULT_CONTAINER_MANIFEST)]
    container: PathBuf,
    /// Path to a `SoraServiceManifestV1` JSON document.
    #[arg(long, value_name = "PATH", default_value = DEFAULT_SERVICE_MANIFEST)]
    service: PathBuf,
    /// Print the resolved dev command plan without executing it.
    #[arg(long, default_value_t = false)]
    dry_run: bool,
}

impl LocalDevArgs {
    fn run(self) -> Result<ServiceWorkspaceScriptOutput> {
        run_service_workspace_script(
            &self.container,
            &self.service,
            "dev.sh",
            "local dev",
            self.dry_run,
            true,
            None,
        )
    }
}

/// Arguments for `soracloud service build`.
#[derive(clap::Args, Debug)]
pub struct BuildAndSyncArgs {
    /// Path to a `SoraContainerManifestV1` JSON document.
    #[arg(long, value_name = "PATH", default_value = DEFAULT_CONTAINER_MANIFEST)]
    container: PathBuf,
    /// Path to a `SoraServiceManifestV1` JSON document.
    #[arg(long, value_name = "PATH", default_value = DEFAULT_SERVICE_MANIFEST)]
    service: PathBuf,
    /// Print the resolved build-and-sync command plan without executing it.
    #[arg(long, default_value_t = false)]
    dry_run: bool,
}

impl BuildAndSyncArgs {
    fn run(self) -> Result<ServiceWorkspaceScriptOutput> {
        run_service_workspace_script(
            &self.container,
            &self.service,
            "build-and-sync.sh",
            "build-and-sync",
            self.dry_run,
            false,
            Some("build-and-sync completed through the manifest-adjacent root script"),
        )
    }
}

struct WorkspaceProcess {
    working_dir: PathBuf,
    mode: &'static str,
    exit_status: Option<i32>,
    notes: Vec<String>,
}

fn run_workspace_process(
    script_path: &Path,
    script_label: &str,
    source_context: &str,
    dry_run: bool,
    interrupted_is_success: bool,
) -> Result<WorkspaceProcess> {
    let working_dir = script_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    if dry_run {
        return Ok(WorkspaceProcess {
            working_dir,
            mode: "dry_run",
            exit_status: None,
            notes: Vec::new(),
        });
    }

    let status = ProcessCommand::new(script_path)
        .current_dir(&working_dir)
        .status()
        .wrap_err_with(|| {
            format!(
                "failed to run {script_label} script `{}` resolved from {source_context}",
                script_path.display()
            )
        })?;
    let exit_status = status.code();
    if interrupted_is_success && exit_status == Some(130) {
        return Ok(WorkspaceProcess {
            working_dir,
            mode: "interrupted",
            exit_status,
            notes: vec![
                "local dev entrypoint exited with status 130; treating the session as an interactive interrupt"
                    .to_owned(),
            ],
        });
    }
    if !status.success() {
        let rendered_status = exit_status
            .map(|code| code.to_string())
            .unwrap_or_else(|| "terminated by signal".to_owned());
        return Err(eyre!(
            "{script_label} script `{}` exited with status {rendered_status}",
            script_path.display()
        ));
    }
    Ok(WorkspaceProcess {
        working_dir,
        mode: "completed",
        exit_status,
        notes: Vec::new(),
    })
}

#[allow(clippy::too_many_arguments)]
fn run_service_workspace_script(
    container: &Path,
    service: &Path,
    script_name: &'static str,
    script_label: &'static str,
    dry_run: bool,
    interrupted_is_success: bool,
    completion_note: Option<&'static str>,
) -> Result<ServiceWorkspaceScriptOutput> {
    let ServiceWorkspacePlan {
        service_name,
        execution_plane,
        runtime,
        route_host,
        route_path_prefix,
        route_visibility,
        replica_count,
        state_binding_count,
        lease_volume_count,
        handler_count,
        routes,
        workspace_dir: _,
        workspace_scripts,
        mut notes,
    } = build_service_workspace_plan(container, service)?;
    let script_path = resolve_service_workspace_script(container, service, script_name)?;
    let command = vec![format!("./{script_name}")];
    let source_context = format!("`{}` and `{}`", container.display(), service.display());
    let WorkspaceProcess {
        working_dir,
        mode,
        exit_status,
        notes: process_notes,
    } = run_workspace_process(
        &script_path,
        script_label,
        &source_context,
        dry_run,
        interrupted_is_success,
    )?;
    notes.extend(process_notes);
    if mode == "completed"
        && let Some(completion_note) = completion_note
    {
        notes.push(completion_note.to_owned());
    }

    Ok(ServiceWorkspaceScriptOutput {
        service_name,
        container_manifest_path: container.to_string_lossy().into_owned(),
        service_manifest_path: service.to_string_lossy().into_owned(),
        working_dir: working_dir.to_string_lossy().into_owned(),
        script_path: script_path.to_string_lossy().into_owned(),
        script_name: script_name.to_owned(),
        mode: mode.to_owned(),
        execution_plane,
        runtime,
        workspace_scripts,
        route_host,
        route_path_prefix,
        route_visibility,
        replica_count,
        state_binding_count,
        lease_volume_count,
        handler_count,
        routes,
        command,
        exit_status,
        notes,
    })
}

/// Arguments for `soracloud service deploy` and `soracloud service upgrade`.
#[derive(clap::Args, Debug)]
pub struct WorkspaceMutationArgs {
    /// Path to a `SoraContainerManifestV1` JSON document.
    #[arg(long, value_name = "PATH", default_value = DEFAULT_CONTAINER_MANIFEST)]
    container: PathBuf,
    /// Path to a `SoraServiceManifestV1` JSON document.
    #[arg(long, value_name = "PATH", default_value = DEFAULT_SERVICE_MANIFEST)]
    service: PathBuf,
    /// Optional JSON file containing a map of inline config values committed atomically with deploy or upgrade.
    #[arg(long, value_name = "PATH")]
    initial_configs: Option<PathBuf>,
    /// Optional JSON file containing a map of inline secret envelopes committed atomically with deploy or upgrade.
    #[arg(long, value_name = "PATH")]
    initial_secrets: Option<PathBuf>,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
    /// Print the resolved deploy or upgrade command plan without executing it.
    #[arg(long, default_value_t = false)]
    dry_run: bool,
}

impl WorkspaceMutationArgs {
    fn run(self, mode: MutationMode) -> Result<ServiceWorkspaceMutationScriptOutput> {
        let plan = build_service_workspace_plan(&self.container, &self.service)?;
        let ServiceWorkspacePlan {
            service_name,
            execution_plane,
            runtime,
            route_host,
            route_path_prefix,
            route_visibility,
            replica_count,
            state_binding_count,
            lease_volume_count,
            handler_count,
            routes,
            workspace_dir: _,
            workspace_scripts,
            notes: plan_notes,
        } = plan;
        let script_name = mode.workspace_script_name();
        let script_path =
            resolve_service_workspace_script(&self.container, &self.service, script_name)?;
        let working_dir = script_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let torii_url = require_torii_url(self.control.torii_url.as_deref())?.to_owned();
        let initial_configs =
            canonicalize_cli_arg_path(self.initial_configs.as_deref(), "--initial-configs")?;
        let initial_secrets =
            canonicalize_cli_arg_path(self.initial_secrets.as_deref(), "--initial-secrets")?;
        let command = build_service_workspace_mutation_command(
            script_name,
            self.control.timeout_secs,
            initial_configs.as_deref(),
            initial_secrets.as_deref(),
        );
        let mut notes = plan_notes;
        notes.push(format!(
            "{} will run through the manifest-adjacent root script after exporting TORII_URL",
            mode.label_lowercase()
        ));
        if self.control.api_token.is_some() {
            notes.push(
                "API token will be forwarded through API_TOKEN instead of the command line"
                    .to_owned(),
            );
        }

        let (process_mode, exit_status) = if self.dry_run {
            ("dry_run", None)
        } else {
            let mut process = ProcessCommand::new(&script_path);
            process
                .current_dir(&working_dir)
                .env("TORII_URL", &torii_url);
            if let Some(api_token) = self.control.api_token.as_deref() {
                process.env("API_TOKEN", api_token);
            }
            if let Some(path) = initial_configs.as_deref() {
                process.arg("--initial-configs").arg(path);
            }
            if let Some(path) = initial_secrets.as_deref() {
                process.arg("--initial-secrets").arg(path);
            }
            process
                .arg("--timeout-secs")
                .arg(self.control.timeout_secs.to_string());
            let status = process.status().wrap_err_with(|| {
                format!(
                    "failed to run {} script `{}` resolved from `{}` and `{}`",
                    mode.label_lowercase(),
                    script_path.display(),
                    self.container.display(),
                    self.service.display()
                )
            })?;
            let exit_status = status.code();
            if !status.success() {
                let rendered_status = exit_status
                    .map(|code| code.to_string())
                    .unwrap_or_else(|| "terminated by signal".to_owned());
                return Err(eyre!(
                    "{} script `{}` exited with status {rendered_status}",
                    mode.label_lowercase(),
                    script_path.display()
                ));
            }
            notes.push(format!(
                "{} completed through the manifest-adjacent root script",
                mode.label_lowercase()
            ));
            ("completed", exit_status)
        };
        Ok(ServiceWorkspaceMutationScriptOutput {
            service_name,
            container_manifest_path: self.container.to_string_lossy().into_owned(),
            service_manifest_path: self.service.to_string_lossy().into_owned(),
            working_dir: working_dir.to_string_lossy().into_owned(),
            script_path: script_path.to_string_lossy().into_owned(),
            script_name: script_name.to_owned(),
            mode: process_mode.to_owned(),
            execution_plane,
            runtime,
            workspace_scripts,
            route_host,
            route_path_prefix,
            route_visibility,
            replica_count,
            state_binding_count,
            lease_volume_count,
            handler_count,
            routes,
            torii_url,
            uses_api_token: self.control.api_token.is_some(),
            command,
            exit_status,
            notes,
        })
    }
}

/// Arguments for `soracloud app init`.
#[derive(clap::Args, Debug)]
pub struct AppInitArgs {
    /// Directory where the app manifest and starter service manifests will be created.
    #[arg(long, value_name = "DIR", default_value = ".soracloud-app")]
    output_dir: PathBuf,
    /// Logical app name used in the scaffolded manifest.
    #[arg(long, value_name = "NAME", default_value = "sora_app")]
    app_name: String,
    /// Version string used in the scaffolded service manifest set.
    #[arg(long, value_name = "VERSION", default_value = "0.1.0")]
    app_version: String,
    /// App template to scaffold.
    #[arg(long, value_enum, default_value_t = AppInitTemplate::SingleApi)]
    template: AppInitTemplate,
    /// Optional public hostname used for the app URL and service routes.
    #[arg(long, value_name = "HOST")]
    public_host: Option<String>,
    /// Optional static frontend dist directory recorded in the app manifest.
    #[arg(long, value_name = "PATH")]
    static_site_dist_dir: Option<String>,
    /// Emit only control-plane manifests plus minimal root scripts for wiring the app into an existing repo.
    #[arg(long)]
    existing_repo: bool,
    /// Overwrite existing files in the output directory.
    #[arg(long)]
    overwrite: bool,
}

#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
enum AppInitTemplate {
    /// Generate a root-bound app with a static frontend and one deterministic API service.
    #[default]
    SingleApi,
    /// Generate a split app with a static frontend, an Inrou live API, and an IVM vault API.
    #[value(alias = "nexus-split-app")]
    SplitApp,
}

impl AppInitTemplate {
    fn as_str(self) -> &'static str {
        match self {
            Self::SingleApi => "single-api",
            Self::SplitApp => "split-app",
        }
    }
}

impl AppInitArgs {
    fn run(self) -> Result<AppInitOutput> {
        if self.existing_repo && self.template != AppInitTemplate::SplitApp {
            return Err(eyre!(
                "--existing-repo is only supported with --template split-app"
            ));
        }
        fs::create_dir_all(&self.output_dir).wrap_err_with(|| {
            format!(
                "failed to create output directory {}",
                self.output_dir.display()
            )
        })?;
        match self.template {
            AppInitTemplate::SingleApi => self.run_single_api(),
            AppInitTemplate::SplitApp => self.run_split_app(),
        }
    }

    fn run_single_api(self) -> Result<AppInitOutput> {
        let app_name = normalized_service_label(&self.app_name);
        let host = self.resolve_public_host(&app_name)?;
        let public_url = format!("https://{host}");
        let static_site_dist_dir = self.resolve_static_site_dist_dir("web/dist")?;
        let manifest_path = self.output_dir.join("app_manifest.json");
        ensure_can_write(&manifest_path, self.overwrite)?;

        let mut container =
            load_json::<SoraContainerManifestV1>(&workspace_fixture(DEFAULT_CONTAINER_MANIFEST))?;
        let mut service =
            load_json::<SoraServiceManifestV1>(&workspace_fixture(DEFAULT_SERVICE_MANIFEST))?;

        let api_service_name: Name = format!("{app_name}_api")
            .parse()
            .wrap_err("invalid derived api service name for soracloud app scaffold")?;
        container.runtime = SoraContainerRuntimeV1::Ivm;
        container.bundle_path = "/bundles/api-service.to".to_owned();
        container.entrypoint = "main".to_owned();
        container.args = vec!["--http".to_owned(), "--port=8787".to_owned()];
        container
            .env
            .insert("SORACLOUD_TEMPLATE".to_owned(), "single-api".to_owned());
        container.capabilities.network =
            SoraNetworkPolicyV1::Allowlist(vec![SoraNetworkAllowlistEntryV1::new(
                "torii.sora.internal",
                [443],
            )]);
        container.capabilities.allow_wallet_signing = false;
        container.capabilities.allow_state_writes = true;
        container.capabilities.allow_model_training = false;
        container.lifecycle.healthcheck_path = Some("/healthz".to_owned());

        service.service_name = api_service_name.clone();
        service.service_version = self.app_version.clone();
        service.route = Some(public_route(host.clone(), "/api", 8787));
        service.replicas = NonZeroU16::new(2).expect("nonzero literal");
        service.state_bindings.clear();
        service.handlers = vec![query_handler("healthz", "serve_healthz", "/healthz")];
        service.artifacts.clear();
        let container_hash = Hash::new(Encode::encode(&container));
        service.container.manifest_hash = container_hash;
        service.container.expected_schema_version = container.schema_version;

        let api_dir = self.output_dir.join("services").join("api");
        let container_path = api_dir.join("container_manifest.json");
        let service_path = api_dir.join("service_manifest.json");
        let bundle_path = api_dir.join("build").join("api-service.to");
        ensure_can_write(&container_path, self.overwrite)?;
        ensure_can_write(&service_path, self.overwrite)?;
        write_json(&container_path, &container)?;
        write_json(&service_path, &service)?;
        let template_artifacts =
            scaffold_single_api_app_template(&self.output_dir, &self.app_name, self.overwrite)?;

        let manifest = SoracloudAppManifestV1 {
            schema_version: SORACLOUD_APP_MANIFEST_VERSION_V1,
            app_name: self.app_name,
            app_version: Some(self.app_version.clone()),
            public_url: public_url.clone(),
            static_site: Some(SoracloudAppStaticSiteV1 {
                dist_dir: static_site_dist_dir,
                mount_path: "/".to_owned(),
                publish_mode: APP_STATIC_SITE_PUBLISH_MODE_ROOT_BINDING.to_owned(),
                api_base_path: Some("/api".to_owned()),
                publish_label: Some(format!("{app_name}-site")),
            }),
            services: vec![SoracloudAppServiceRefV1 {
                service_name: api_service_name.to_string(),
                container_manifest: relative_path_string(&manifest_path, &container_path),
                service_manifest: relative_path_string(&manifest_path, &service_path),
                bundle_file: Some(relative_path_string(&manifest_path, &bundle_path)),
                initial_configs: None,
                initial_secrets: None,
            }],
        };
        manifest.validate()?;
        write_json(&manifest_path, &manifest)?;

        Ok(AppInitOutput {
            template: self.template.as_str().to_owned(),
            manifest_path: manifest_path.to_string_lossy().into_owned(),
            public_url,
            service_manifest_paths: vec![
                container_path.to_string_lossy().into_owned(),
                service_path.to_string_lossy().into_owned(),
            ],
            template_artifacts,
        })
    }

    fn run_split_app(self) -> Result<AppInitOutput> {
        let app_name = normalized_service_label(&self.app_name);
        let host = self.resolve_public_host(&app_name)?;
        let public_url = format!("https://{host}");
        let static_site_dist_dir = self.resolve_static_site_dist_dir("frontend/dist")?;
        let existing_repo = self.existing_repo;
        let manifest_path = self.output_dir.join("app_manifest.json");
        ensure_can_write(&manifest_path, self.overwrite)?;

        let live_bundle = build_split_app_live_service_bundle(&app_name, &host, &self.app_version)?;
        let vault_bundle =
            build_split_app_vault_service_bundle(&app_name, &host, &self.app_version)?;

        let live_dir = self.output_dir.join("services").join("live");
        let vault_dir = self.output_dir.join("services").join("vault");
        let live_container_path = live_dir.join("container_manifest.json");
        let live_service_path = live_dir.join("service_manifest.json");
        let vault_container_path = vault_dir.join("container_manifest.json");
        let vault_service_path = vault_dir.join("service_manifest.json");
        for path in [
            &live_container_path,
            &live_service_path,
            &vault_container_path,
            &vault_service_path,
        ] {
            ensure_can_write(path, self.overwrite)?;
        }
        write_json(&live_container_path, &live_bundle.container)?;
        write_json(&live_service_path, &live_bundle.service)?;
        write_json(&vault_container_path, &vault_bundle.container)?;
        write_json(&vault_service_path, &vault_bundle.service)?;

        let manifest = SoracloudAppManifestV1 {
            schema_version: SORACLOUD_APP_MANIFEST_VERSION_V1,
            app_name: self.app_name.clone(),
            app_version: Some(self.app_version),
            public_url: public_url.clone(),
            static_site: Some(SoracloudAppStaticSiteV1 {
                dist_dir: static_site_dist_dir,
                mount_path: "/".to_owned(),
                publish_mode: APP_STATIC_SITE_PUBLISH_MODE_CID_ONLY.to_owned(),
                api_base_path: Some("/api".to_owned()),
                publish_label: Some(format!("{app_name}-frontend")),
            }),
            services: vec![
                SoracloudAppServiceRefV1 {
                    service_name: live_bundle.service.service_name.to_string(),
                    container_manifest: relative_path_string(&manifest_path, &live_container_path),
                    service_manifest: relative_path_string(&manifest_path, &live_service_path),
                    bundle_file: Some(relative_path_string(
                        &manifest_path,
                        &live_dir.join("build/live-api.tgz"),
                    )),
                    initial_configs: None,
                    initial_secrets: None,
                },
                SoracloudAppServiceRefV1 {
                    service_name: vault_bundle.service.service_name.to_string(),
                    container_manifest: relative_path_string(&manifest_path, &vault_container_path),
                    service_manifest: relative_path_string(&manifest_path, &vault_service_path),
                    bundle_file: Some(relative_path_string(
                        &manifest_path,
                        &vault_dir.join("build/vault-api.to"),
                    )),
                    initial_configs: None,
                    initial_secrets: None,
                },
            ],
        };
        manifest.validate()?;
        write_json(&manifest_path, &manifest)?;
        let template_artifacts = scaffold_split_app_template(
            &self.output_dir,
            &self.app_name,
            self.overwrite,
            existing_repo,
        )?;

        Ok(AppInitOutput {
            template: self.template.as_str().to_owned(),
            manifest_path: manifest_path.to_string_lossy().into_owned(),
            public_url,
            service_manifest_paths: vec![
                live_container_path.to_string_lossy().into_owned(),
                live_service_path.to_string_lossy().into_owned(),
                vault_container_path.to_string_lossy().into_owned(),
                vault_service_path.to_string_lossy().into_owned(),
            ],
            template_artifacts,
        })
    }

    fn resolve_public_host(&self, default_host: &str) -> Result<String> {
        let Some(host) = self.public_host.as_deref() else {
            return Ok(format!("{default_host}.sora"));
        };
        let host = host.trim();
        ensure_nonempty_arg("--public-host", host)?;
        if host.contains("://") || host.contains('/') {
            return Err(eyre!("--public-host must be a hostname only, got `{host}`"));
        }
        Ok(host.to_owned())
    }

    fn resolve_static_site_dist_dir(&self, default_dist_dir: &str) -> Result<String> {
        let Some(dist_dir) = self.static_site_dist_dir.as_deref() else {
            return Ok(default_dist_dir.to_owned());
        };
        let dist_dir = dist_dir.trim();
        ensure_nonempty_arg("--static-site-dist-dir", dist_dir)?;
        Ok(dist_dir.to_owned())
    }
}

/// Arguments for `soracloud app deploy` and `soracloud app upgrade`.
#[derive(clap::Args, Debug)]
pub struct AppDeployArgs {
    /// Path to a `SoracloudAppManifestV1` JSON document.
    #[arg(long, value_name = "PATH", default_value = "app_manifest.json")]
    manifest: PathBuf,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
}

impl AppDeployArgs {
    fn run(
        self,
        mode: MutationMode,
        authority: &AccountId,
        key_pair: &KeyPair,
    ) -> Result<AppMutationOutput> {
        let manifest_path = self.manifest.clone();
        let manifest_dir = manifest_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        let manifest: SoracloudAppManifestV1 = load_json(&manifest_path)?;
        manifest.validate()?;
        let synced_manifests = match sync_app_manifest_service_refs(&manifest, &manifest_dir) {
            Ok(synced) => synced,
            Err(error) if is_app_service_name_mismatch_error(&error) => return Err(error),
            Err(error) => {
                return Err(
                    error.wrap_err("failed to sync app service manifests before deployment")
                );
            }
        };
        let root = build_app_root_projection(&manifest_path, &manifest.public_url)?;
        let frontend = build_app_frontend_projection(
            &manifest.public_url,
            manifest.static_site.as_ref(),
            &manifest_path,
        )?;
        let routes = build_app_local_plan_output(&manifest_path)?.routes;
        let live = self.control.client()?;
        let torii_url = live.torii_url.to_owned();

        let mode_label = match mode {
            MutationMode::Deploy => "deploy",
            MutationMode::Upgrade => "upgrade",
        }
        .to_owned();
        let static_site_publication = manifest
            .static_site
            .as_ref()
            .map(|static_site| {
                publish_app_static_site(
                    &manifest,
                    &manifest_dir,
                    static_site,
                    &torii_url,
                    authority,
                    key_pair,
                    live.timeout_secs,
                )
            })
            .transpose()?;
        let static_site_root_binding = plan_app_static_site_root_binding(
            &manifest.app_name,
            &manifest.public_url,
            manifest.static_site.as_ref(),
            static_site_publication.as_ref(),
        )?;
        let mut static_site_binding_attached = false;
        let mut services = Vec::with_capacity(manifest.services.len());
        let mut signed_service_requests = Vec::with_capacity(manifest.services.len());
        let mut app_infra_bundles = Vec::with_capacity(manifest.services.len());
        let mut hosted_http_service_count = 0_u32;
        let mut deterministic_service_count = 0_u32;
        for service in manifest.services.iter() {
            let container_manifest =
                resolve_manifest_path(&manifest_dir, &service.container_manifest);
            let service_manifest = resolve_manifest_path(&manifest_dir, &service.service_manifest);
            let container: SoraContainerManifestV1 = load_json(&container_manifest)?;
            let service_manifest_payload: SoraServiceManifestV1 = load_json(&service_manifest)?;
            ensure_app_service_ref_matches_manifest_name(
                &service.service_name,
                &service_manifest,
                &service_manifest_payload,
            )?;
            let bundle = SoraDeploymentBundleV1 {
                schema_version: SORA_DEPLOYMENT_BUNDLE_VERSION_V1,
                container,
                service: service_manifest_payload,
            };
            bundle.validate_for_admission()?;
            let projection = project_app_service(
                &container_manifest,
                &service_manifest,
                &manifest_dir,
                &bundle.container,
                &bundle.service,
            );
            let is_hosted_http = projection.is_hosted_http;
            let is_deterministic = projection.is_deterministic;
            if is_hosted_http {
                hosted_http_service_count += 1;
            }
            if is_deterministic {
                deterministic_service_count += 1;
            }
            let mut initial_service_configs = load_initial_service_configs(
                service
                    .initial_configs
                    .as_deref()
                    .map(|path| resolve_manifest_path(&manifest_dir, path))
                    .as_deref(),
            )?;
            static_site_binding_attached |= apply_app_static_site_root_binding(
                &service.service_name,
                &bundle.service,
                &mut initial_service_configs,
                static_site_root_binding.as_ref(),
                static_site_binding_attached,
            )?;
            let mut bundle = bundle;
            let published_bundle = if let Some(bundle_file) = service
                .bundle_file
                .as_deref()
                .map(|path| resolve_manifest_path(&manifest_dir, path))
            {
                let published = publish_sorafs_file_artifact(
                    &bundle_file,
                    &format!("Soracloud service bundle ({})", service.service_name),
                    &torii_url,
                    authority,
                    key_pair,
                    live.timeout_secs,
                )?;
                if published.payload_hash != bundle.container.bundle_hash {
                    return Err(eyre!(
                        "published service bundle `{}` hash {} did not match admitted bundle hash {}",
                        bundle_file.display(),
                        published.payload_hash,
                        bundle.container.bundle_hash
                    ));
                }
                Some(ServiceBundlePublishOutput {
                    service_name: service.service_name.clone(),
                    bundle_file: bundle_file.to_string_lossy().into_owned(),
                    content_cid: published.content_cid,
                    manifest_digest_hex: published.manifest_digest_hex,
                    manifest_id_hex: published.manifest_id_hex,
                    bundle_hash: published.payload_hash.to_string(),
                    note: "service bundle bytes were published to SoraFS for runtime hydration"
                        .to_owned(),
                })
            } else {
                None
            };
            let published_inrou_guest_images = publish_inrou_guest_image_artifacts(
                projection.workspace_path.as_deref(),
                &mut bundle,
                &torii_url,
                authority,
                key_pair,
                live.timeout_secs,
            )?;
            let published_public_discovery = attach_public_service_discovery_config(
                &bundle,
                &mut initial_service_configs,
                &torii_url,
                live.api_token,
                live.timeout_secs,
                authority,
                key_pair,
            )?;
            let initial_service_secrets = load_initial_service_secrets(
                service
                    .initial_secrets
                    .as_deref()
                    .map(|path| resolve_manifest_path(&manifest_dir, path))
                    .as_deref(),
            )?;
            let request = signed_bundle_request(
                bundle,
                initial_service_configs,
                initial_service_secrets,
                Some(authority),
                key_pair,
            )?;
            app_infra_bundles.push(request.bundle.clone());
            signed_service_requests.push(request);
            let mut notes = Vec::new();
            if is_hosted_http {
                notes.push(
                    "app service deploys onto the hosted HttpService + Inrou production plane"
                        .to_owned(),
                );
            }
            if is_deterministic {
                notes.push(
                    "app service deploys onto the deterministic IVM production plane".to_owned(),
                );
            }
            if !published_inrou_guest_images.is_empty() {
                notes.push(
                    "Inrou guest image members were published to SoraFS and will hydrate from immutable refs using the requested distribution policy"
                        .to_owned(),
                );
            }
            services.push(AppServiceMutationOutput {
                service_name: service.service_name.clone(),
                container_manifest: container_manifest.to_string_lossy().into_owned(),
                service_manifest: service_manifest.to_string_lossy().into_owned(),
                workspace_dir: projection.workspace_dir,
                workspace_scripts: projection.workspace_scripts,
                execution_plane: projection.execution_plane,
                runtime: projection.runtime,
                route_host: projection.route_host,
                route_path_prefix: projection.route_path_prefix,
                route_visibility: projection.route_visibility,
                published_public_discovery,
                published_bundle,
                published_inrou_guest_images,
                response: norito::json!({
                    "action": "PendingAppInfraMutation"
                }),
                notes,
            });
        }

        ensure_app_static_site_root_binding_attached(
            static_site_root_binding.as_ref(),
            static_site_binding_attached,
        )?;

        let has_mixed_planes = hosted_http_service_count > 0 && deterministic_service_count > 0;
        let mut notes = Vec::new();
        let app_infra_manifest = build_app_infra_manifest(
            &manifest,
            static_site_publication.as_ref(),
            &app_infra_bundles,
        )?;
        let app_infra_manifest_hash = app_infra_manifest.manifest_hash();
        let app_infra_request = signed_app_infra_request(
            mode,
            app_infra_manifest,
            signed_service_requests.clone(),
            key_pair,
        )?;
        let app_infra_response = match run_app_infra_mutation(
            mode,
            &app_infra_request,
            &torii_url,
            live.api_token,
            live.timeout_secs,
        ) {
            Ok(response) => {
                for service in &mut services {
                    service.response = response.clone();
                }
                notes.push(
                    "app mutation submitted the canonical app-level Soracloud infra request"
                        .to_owned(),
                );
                Some(response)
            }
            Err(error) if should_fallback_app_infra_to_service_level(&error) => {
                notes.push(format!(
                    "app-level Soracloud infra endpoint was unavailable; fell back to service-level {} mutations",
                    mode.label_lowercase()
                ));
                for (service, request) in services.iter_mut().zip(signed_service_requests.iter()) {
                    service.response = run_signed_service_bundle_mutation(
                        mode,
                        request,
                        &torii_url,
                        live.api_token,
                        live.timeout_secs,
                    )?;
                }
                None
            }
            Err(error) => {
                return Err(
                    error.wrap_err("failed to submit canonical app-level Soracloud infra mutation")
                );
            }
        };
        if static_site_publication.is_some() {
            notes.push(
                "app mutation published the configured static site before mutating services"
                    .to_owned(),
            );
        }
        if has_mixed_planes {
            notes.push(
                "app mutation spans both hosted HttpService + Inrou and deterministic IVM services"
                    .to_owned(),
            );
        }

        let report = build_soracloud_app_report(
            manifest.app_name.clone(),
            root.manifest_path.clone(),
            true,
            vec![
                skipped_app_phase("build", "direct app deploy does not execute build scripts"),
                app_phase_report(
                    "sync_manifests",
                    true,
                    false,
                    vec![format!(
                        "synchronized {} service manifest pair(s)",
                        synced_manifests.len()
                    )],
                ),
                skipped_app_phase("doctor", "direct app deploy does not run app doctor"),
                app_phase_report(
                    "publish",
                    true,
                    false,
                    vec![if static_site_publication.is_some() {
                        "published static site and service artifacts required by the app".to_owned()
                    } else {
                        "published service artifacts required by the app".to_owned()
                    }],
                ),
                app_phase_report(
                    "sign",
                    true,
                    false,
                    vec!["constructed signed app-infra request".to_owned()],
                ),
                app_phase_report("submit", true, false, notes.clone()),
                skipped_app_phase("status", "direct app deploy does not fetch status"),
                skipped_app_phase("verify", "run app status or release to verify live health"),
            ],
            Some(app_infra_manifest_hash),
            routes.clone(),
            app_report_services_from_mutation(&services),
            manifest.static_site.clone(),
            Vec::new(),
            format!(
                "Run `iroha soracloud app status --manifest {}` to inspect live app state.",
                root.manifest_path
            ),
        );

        Ok(AppMutationOutput {
            report,
            app_name: manifest.app_name,
            manifest_path: root.manifest_path,
            public_url: root.public_url,
            hostname: root.hostname,
            workspace_dir: root.workspace_dir,
            workspace_scripts: root.workspace_scripts,
            mode: mode_label,
            has_mixed_planes,
            hosted_http_service_count,
            deterministic_service_count,
            static_site: manifest.static_site,
            published_static_site: static_site_publication,
            frontend,
            synced_manifests,
            app_infra_manifest_hash: Some(app_infra_manifest_hash),
            app_infra_response,
            services,
            routes,
            notes,
        })
    }
}

/// Arguments for `soracloud app status`.
#[derive(clap::Args, Debug)]
pub struct AppStatusArgs {
    /// Path to a `SoracloudAppManifestV1` JSON document.
    #[arg(long, value_name = "PATH", default_value = "app_manifest.json")]
    manifest: PathBuf,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
}

impl AppStatusArgs {
    fn run(self) -> Result<AppStatusOutput> {
        let manifest_path = self.manifest.clone();
        let manifest_dir = manifest_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        let manifest: SoracloudAppManifestV1 = load_json(&manifest_path)?;
        manifest.validate()?;
        let root = build_app_root_projection(&manifest_path, &manifest.public_url)?;
        let frontend = build_app_frontend_projection(
            &manifest.public_url,
            manifest.static_site.as_ref(),
            &manifest_path,
        )?;
        let routes = build_app_local_plan_output(&manifest_path)?.routes;
        for service_ref in &manifest.services {
            let service_path = resolve_manifest_path(&manifest_dir, &service_ref.service_manifest);
            let service_manifest: SoraServiceManifestV1 = load_json(&service_path)?;
            ensure_app_service_ref_matches_manifest_name(
                &service_ref.service_name,
                &service_path,
                &service_manifest,
            )?;
        }
        let live = self.control.client()?;
        let app_status_attempt = fetch_torii_soracloud_app_infra_status(
            live.torii_url,
            Some(&manifest.app_name),
            live.api_token,
            live.timeout_secs,
        );
        let (endpoint, app_infra_status, source, payload, service_status_note) =
            match app_status_attempt {
                Ok((endpoint, app_payload)) => {
                    let service_status = fetch_torii_soracloud_status(
                        live.torii_url,
                        None,
                        live.api_token,
                        live.timeout_secs,
                    );
                    match service_status {
                        Ok((_, service_payload)) => (
                            endpoint,
                            Some(app_payload),
                            "torii_app_infra".to_owned(),
                            service_payload,
                            None,
                        ),
                        Err(error) => (
                            endpoint,
                            Some(app_payload),
                            "torii_app_infra".to_owned(),
                            norito::json!({}),
                            Some(format!(
                                "service-level detail status was unavailable after app-level status: {error:#}"
                            )),
                        ),
                    }
                }
                Err(error) if should_fallback_app_infra_to_service_level(&error) => {
                    let (endpoint, service_payload) = fetch_torii_soracloud_status(
                        live.torii_url,
                        None,
                        live.api_token,
                        live.timeout_secs,
                    )?;
                    (
                        endpoint,
                        None,
                        "torii_control_plane".to_owned(),
                        service_payload,
                        Some(
                            "app-level Soracloud infra status endpoint was unavailable; fell back to service-level status"
                                .to_owned(),
                        ),
                    )
                }
                Err(error) => return Err(error),
            };
        let control_plane_services = payload
            .get("control_plane")
            .and_then(norito::json::Value::as_object)
            .and_then(|control_plane| control_plane.get("services"))
            .and_then(norito::json::Value::as_array)
            .map(|services| {
                services
                    .iter()
                    .filter_map(|entry| {
                        entry
                            .get("service_name")
                            .and_then(norito::json::Value::as_str)
                            .map(|name| (name.to_owned(), entry.clone()))
                    })
                    .collect::<BTreeMap<_, _>>()
            })
            .unwrap_or_default();

        let mut services = Vec::with_capacity(manifest.services.len());
        let mut hosted_http_service_count = 0_u32;
        let mut deterministic_service_count = 0_u32;
        for service_ref in &manifest.services {
            let container_path =
                resolve_manifest_path(&manifest_dir, &service_ref.container_manifest);
            let service_path = resolve_manifest_path(&manifest_dir, &service_ref.service_manifest);
            let container: SoraContainerManifestV1 = load_json(&container_path)?;
            let service: SoraServiceManifestV1 = load_json(&service_path)?;
            ensure_app_service_ref_matches_manifest_name(
                &service_ref.service_name,
                &service_path,
                &service,
            )?;
            let projection = project_app_service(
                &container_path,
                &service_path,
                &manifest_dir,
                &container,
                &service,
            );
            if projection.is_hosted_http {
                hosted_http_service_count += 1;
            }
            if projection.is_deterministic {
                deterministic_service_count += 1;
            }

            let mut notes = Vec::new();
            if projection.is_hosted_http {
                notes.push(
                    "app service targets the hosted HttpService + Inrou production plane"
                        .to_owned(),
                );
            }
            if projection.is_deterministic {
                notes.push("app service targets the deterministic IVM production plane".to_owned());
            }
            let live_status = control_plane_services
                .get(projection.service_name.as_str())
                .cloned();
            if live_status.is_none() {
                notes.push(
                    "service is declared in the app manifest but no matching Torii control-plane entry was returned"
                        .to_owned(),
                );
            }
            services.push(AppServiceStatusOutput {
                service_name: projection.service_name,
                container_manifest_path: container_path.to_string_lossy().into_owned(),
                service_manifest_path: service_path.to_string_lossy().into_owned(),
                workspace_dir: projection.workspace_dir,
                workspace_scripts: projection.workspace_scripts,
                execution_plane: projection.execution_plane,
                runtime: projection.runtime,
                route_host: projection.route_host,
                route_path_prefix: projection.route_path_prefix,
                route_visibility: projection.route_visibility,
                present_in_control_plane: live_status.is_some(),
                status: live_status,
                notes,
            });
        }

        let has_mixed_planes = hosted_http_service_count > 0 && deterministic_service_count > 0;
        let mut notes = Vec::new();
        if has_mixed_planes {
            notes.push(
                "app status spans both hosted HttpService + Inrou and deterministic IVM services"
                    .to_owned(),
            );
        }
        if let Some(note) = service_status_note {
            notes.push(note);
        }

        let blockers = services
            .iter()
            .filter(|service| !service.present_in_control_plane)
            .map(|service| {
                format!(
                    "service `{}` is absent from the Torii control-plane status payload",
                    service.service_name
                )
            })
            .collect::<Vec<_>>();
        let ok = blockers.is_empty();
        let report = build_soracloud_app_report(
            manifest.app_name.clone(),
            root.manifest_path.clone(),
            ok,
            vec![
                skipped_app_phase("build", "app status is read-only"),
                skipped_app_phase("sync_manifests", "app status is read-only"),
                skipped_app_phase("doctor", "app status is read-only"),
                skipped_app_phase("publish", "app status is read-only"),
                skipped_app_phase("sign", "app status is read-only"),
                skipped_app_phase("submit", "app status is read-only"),
                app_phase_report("status", true, false, notes.clone()),
                skipped_app_phase("verify", "status reports control-plane presence only"),
            ],
            None,
            routes.clone(),
            app_report_services_from_status(&services),
            manifest.static_site.clone(),
            blockers.clone(),
            if ok {
                "No app status blockers found.".to_owned()
            } else {
                "Resolve app status blockers before promoting this release.".to_owned()
            },
        );

        Ok(AppStatusOutput {
            report,
            app_name: manifest.app_name,
            manifest_path: root.manifest_path,
            public_url: root.public_url,
            hostname: root.hostname,
            workspace_dir: root.workspace_dir,
            workspace_scripts: root.workspace_scripts,
            source,
            torii_endpoint: Some(endpoint),
            static_site: manifest.static_site,
            frontend,
            has_mixed_planes,
            hosted_http_service_count,
            deterministic_service_count,
            app_infra_status,
            services,
            routes,
            notes,
        })
    }
}

/// Arguments for `soracloud app plan`.
#[derive(clap::Args, Debug)]
pub struct AppLocalPlanArgs {
    /// Path to a `SoracloudAppManifestV1` JSON document.
    #[arg(long, value_name = "PATH", default_value = "app_manifest.json")]
    manifest: PathBuf,
}

impl AppLocalPlanArgs {
    fn run(self) -> Result<AppLocalPlanOutput> {
        build_app_local_plan_output(self.manifest.as_path())
    }
}

/// Arguments for `soracloud app doctor`.
#[derive(clap::Args, Debug)]
pub struct AppDoctorArgs {
    /// Path to a `SoracloudAppManifestV1` JSON document.
    #[arg(long, value_name = "PATH", default_value = "app_manifest.json")]
    manifest: PathBuf,
}

impl AppDoctorArgs {
    fn run(self) -> Result<AppDoctorOutput> {
        let manifest_path = self.manifest.clone();
        let manifest_dir = manifest_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        let manifest: SoracloudAppManifestV1 = load_json(&manifest_path)?;
        manifest.validate()?;
        let plan = build_app_local_plan_output(manifest_path.as_path())?;
        let mut checks = Vec::new();
        let mut failing_checks = Vec::new();

        let mut push_check = |name: &str, passed: bool, detail: String| {
            if !passed {
                failing_checks.push(name.to_owned());
            }
            checks.push(AppDoctorCheckOutput {
                name: name.to_owned(),
                status: if passed { "pass" } else { "fail" }.to_owned(),
                detail,
            });
        };

        push_check(
            "root_scripts",
            plan.workspace_scripts.local_dev.is_some()
                && plan.workspace_scripts.build_and_sync.is_some()
                && plan.workspace_scripts.doctor.is_some()
                && plan.workspace_scripts.release.is_some()
                && plan.workspace_scripts.deploy.is_some()
                && plan.workspace_scripts.upgrade.is_some(),
            format!(
                "root scripts local_dev={} build_and_sync={} doctor={} release={} deploy={} upgrade={}",
                plan.workspace_scripts.local_dev.is_some(),
                plan.workspace_scripts.build_and_sync.is_some(),
                plan.workspace_scripts.doctor.is_some(),
                plan.workspace_scripts.release.is_some(),
                plan.workspace_scripts.deploy.is_some(),
                plan.workspace_scripts.upgrade.is_some()
            ),
        );

        let static_site = manifest.static_site.as_ref();
        push_check(
            "frontend_publish_mode",
            static_site.is_some_and(|site| {
                site.publish_mode == APP_STATIC_SITE_PUBLISH_MODE_CID_ONLY
                    && site.mount_path == "/"
                    && site.api_base_path.as_deref() == Some("/api")
            }),
            match static_site {
                Some(site) => format!(
                    "publish_mode={} mount_path={} api_base_path={}",
                    site.publish_mode,
                    site.mount_path,
                    site.api_base_path.as_deref().unwrap_or("<none>")
                ),
                None => "app manifest has no static_site section".to_owned(),
            },
        );

        let hosted_services = plan
            .services
            .iter()
            .filter(|service| {
                service.execution_plane == "HttpService" && service.runtime == "Inrou"
            })
            .collect::<Vec<_>>();
        let deterministic_services = plan
            .services
            .iter()
            .filter(|service| {
                service.execution_plane == "DeterministicService" && service.runtime == "Ivm"
            })
            .collect::<Vec<_>>();
        push_check(
            "split_plane_services",
            !hosted_services.is_empty() && !deterministic_services.is_empty(),
            format!(
                "hosted_http_services={} deterministic_services={}",
                hosted_services.len(),
                deterministic_services.len()
            ),
        );

        let live_prefix_ok = hosted_services
            .iter()
            .all(|service| service.route_path_prefix.as_deref() == Some("/api/v1"));
        push_check(
            "live_route_prefix",
            !hosted_services.is_empty() && live_prefix_ok,
            if hosted_services.is_empty() {
                "no hosted HttpService + Inrou services declared".to_owned()
            } else {
                hosted_services
                    .iter()
                    .map(|service| {
                        format!(
                            "{}:{}",
                            service.service_name,
                            service.route_path_prefix.as_deref().unwrap_or("<none>")
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            },
        );

        let mut service_manifest_summaries = Vec::new();
        for service_ref in &manifest.services {
            let container_path =
                resolve_manifest_path(&manifest_dir, &service_ref.container_manifest);
            let service_path = resolve_manifest_path(&manifest_dir, &service_ref.service_manifest);
            let container: SoraContainerManifestV1 = load_json(&container_path)?;
            let service: SoraServiceManifestV1 = load_json(&service_path)?;
            let bundle_path = service_ref
                .bundle_file
                .as_deref()
                .map(|path| resolve_manifest_path(&manifest_dir, path));
            let bundle_exists = bundle_path.as_ref().is_some_and(|path| path.is_file());
            push_check(
                &format!("bundle_file:{}", service_ref.service_name),
                bundle_exists,
                service_ref
                    .bundle_file
                    .as_deref()
                    .map(|path| {
                        resolve_manifest_path(&manifest_dir, path)
                            .display()
                            .to_string()
                    })
                    .unwrap_or_else(|| "<none>".to_owned()),
            );

            let service_workspace_dir = app_service_workspace_dir(&container_path, &service_path);
            let bundle_is_in_service_workspace = service_workspace_dir
                .as_ref()
                .zip(bundle_path.as_ref())
                .is_some_and(|(workspace_dir, bundle_path)| bundle_path.starts_with(workspace_dir));
            let child_scripts_ok = if container.runtime == SoraContainerRuntimeV1::Inrou {
                let scripts = app_service_workspace_scripts(service_workspace_dir.as_deref());
                (scripts.dev.is_some() && scripts.build.is_some())
                    || (bundle_exists && !bundle_is_in_service_workspace)
            } else {
                let scripts = app_service_workspace_scripts(service_workspace_dir.as_deref());
                scripts.dev.is_some() && scripts.build.is_some() && scripts.verify_build.is_some()
            };
            push_check(
                &format!("workspace_scripts:{}", service_ref.service_name),
                child_scripts_ok,
                format!(
                    "service={} runtime={:?}",
                    service_ref.service_name, container.runtime
                ),
            );

            service_manifest_summaries.push((service_ref.service_name.clone(), container, service));
        }

        let live_storage_ok =
            service_manifest_summaries
                .iter()
                .all(|(_service_name, container, service)| {
                    if service.execution_plane == SoraServiceExecutionPlaneV1::HttpService
                        && container.runtime == SoraContainerRuntimeV1::Inrou
                    {
                        !service.lease_volumes.is_empty() && service.state_bindings.is_empty()
                    } else {
                        true
                    }
                });
        push_check(
            "live_storage_plane",
            live_storage_ok,
            service_manifest_summaries
                .iter()
                .filter(|(_, container, service)| {
                    service.execution_plane == SoraServiceExecutionPlaneV1::HttpService
                        && container.runtime == SoraContainerRuntimeV1::Inrou
                })
                .map(|(service_name, _, service)| {
                    format!(
                        "{}: lease_volumes={} state_bindings={}",
                        service_name,
                        service.lease_volumes.len(),
                        service.state_bindings.len()
                    )
                })
                .collect::<Vec<_>>()
                .join(", "),
        );

        let vault_routes_ok =
            service_manifest_summaries
                .iter()
                .all(|(_service_name, container, service)| {
                    if service.execution_plane == SoraServiceExecutionPlaneV1::DeterministicService
                        && container.runtime == SoraContainerRuntimeV1::Ivm
                    {
                        service.lease_volumes.is_empty()
                            && service.handlers.iter().all(|handler| {
                                handler.route_path.as_deref().is_some_and(|path| {
                                    path.starts_with("/auth/")
                                        || path == "/auth/me"
                                        || path.starts_with("/v1/user/")
                                })
                            })
                            && service.state_bindings.iter().all(|binding| {
                                matches!(
                                    binding.binding_name.as_ref(),
                                    "auth_challenges"
                                        | "auth_sessions"
                                        | "user_preferences"
                                        | "user_saved_searches"
                                )
                            })
                    } else {
                        true
                    }
                });
        push_check(
            "vault_surface",
            vault_routes_ok,
            service_manifest_summaries
                .iter()
                .filter(|(_, container, service)| {
                    service.execution_plane == SoraServiceExecutionPlaneV1::DeterministicService
                        && container.runtime == SoraContainerRuntimeV1::Ivm
                })
                .map(|(service_name, _, service)| {
                    format!(
                        "{}: handlers={} bindings={} lease_volumes={}",
                        service_name,
                        service.handlers.len(),
                        service.state_bindings.len(),
                        service.lease_volumes.len()
                    )
                })
                .collect::<Vec<_>>()
                .join(", "),
        );

        let mut duplicate_routes = BTreeMap::<(String, String), BTreeSet<String>>::new();
        for route in &plan.routes {
            duplicate_routes
                .entry((route.host.clone(), route.path.clone()))
                .or_default()
                .insert(route.service_name.clone());
        }
        let conflicting_routes = duplicate_routes
            .into_iter()
            .filter(|(_, services)| services.len() > 1)
            .collect::<Vec<_>>();
        push_check(
            "route_collisions",
            conflicting_routes.is_empty(),
            if conflicting_routes.is_empty() {
                "no exact host/path collisions across app routes".to_owned()
            } else {
                conflicting_routes
                    .iter()
                    .map(|((host, path), services)| {
                        format!(
                            "{host}{path} => {}",
                            services
                                .iter()
                                .map(String::as_str)
                                .collect::<Vec<_>>()
                                .join(",")
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("; ")
            },
        );

        let app_infra_bundles = service_manifest_summaries
            .iter()
            .map(|(_, container, service)| SoraDeploymentBundleV1 {
                schema_version: SORA_DEPLOYMENT_BUNDLE_VERSION_V1,
                container: container.clone(),
                service: service.clone(),
            })
            .collect::<Vec<_>>();
        let app_infra_check = build_app_infra_manifest(&manifest, None, &app_infra_bundles);
        let app_infra_manifest_hash = app_infra_check
            .as_ref()
            .ok()
            .map(SoraAppInfraManifestV1::manifest_hash);
        push_check(
            "app_infra_manifest",
            app_infra_check.is_ok(),
            app_infra_check
                .as_ref()
                .map(|manifest| {
                    format!(
                        "canonical app infra manifest hash={} services={}",
                        manifest.manifest_hash(),
                        manifest.services.len()
                    )
                })
                .unwrap_or_else(|error| format!("{error:#}")),
        );

        let ok = failing_checks.is_empty();
        let mut notes = plan.notes.clone();
        if ok {
            notes.push(
                "doctor validated the app workspace against the manifest-backed split-plane release contract"
                    .to_owned(),
            );
        } else {
            notes.push(format!(
                "doctor found failing checks: {}",
                failing_checks.join(", ")
            ));
        }

        let blockers = failing_checks
            .iter()
            .map(|check| format!("doctor check `{check}` failed"))
            .collect::<Vec<_>>();
        let report = build_soracloud_app_report(
            plan.app_name.clone(),
            plan.manifest_path.clone(),
            ok,
            vec![
                skipped_app_phase("build", "app doctor validates existing local artifacts"),
                skipped_app_phase("sync_manifests", "app doctor does not mutate manifests"),
                app_phase_report("doctor", ok, false, notes.clone()),
                skipped_app_phase("publish", "app doctor does not publish artifacts"),
                skipped_app_phase("sign", "app doctor does not sign requests"),
                skipped_app_phase("submit", "app doctor does not submit transactions"),
                skipped_app_phase("status", "app doctor does not query live status"),
                skipped_app_phase("verify", "app doctor verifies local release readiness only"),
            ],
            app_infra_manifest_hash,
            plan.routes.clone(),
            app_report_services_from_plan(&plan.services),
            manifest.static_site.clone(),
            blockers,
            if ok {
                "Run `iroha soracloud app release` to publish and submit the app.".to_owned()
            } else {
                "Fix failing doctor checks, then rerun `iroha soracloud app doctor`.".to_owned()
            },
        );

        Ok(AppDoctorOutput {
            report,
            app_name: plan.app_name,
            manifest_path: plan.manifest_path,
            public_url: plan.public_url,
            hostname: plan.hostname,
            workspace_dir: plan.workspace_dir,
            workspace_scripts: plan.workspace_scripts,
            ok,
            has_mixed_planes: plan.has_mixed_planes,
            hosted_http_service_count: plan.hosted_http_service_count,
            deterministic_service_count: plan.deterministic_service_count,
            frontend: plan.frontend,
            services: plan.services,
            routes: plan.routes,
            checks,
            notes,
        })
    }
}

/// Arguments for `soracloud app release`.
#[derive(clap::Args, Debug)]
pub struct AppReleaseArgs {
    /// Path to a `SoracloudAppManifestV1` JSON document.
    #[arg(long, value_name = "PATH", default_value = "app_manifest.json")]
    manifest: PathBuf,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
    /// Skip the manifest-adjacent root build-and-sync step.
    #[arg(long, default_value_t = false)]
    skip_build: bool,
    /// Print the resolved release plan without executing it.
    #[arg(long, default_value_t = false)]
    dry_run: bool,
}

impl AppReleaseArgs {
    fn run(self, authority: &AccountId, key_pair: &KeyPair) -> Result<AppReleaseOutput> {
        let torii_url = require_torii_url(self.control.torii_url.as_deref())?.to_owned();
        let uses_api_token = self.control.api_token.is_some();
        let mut notes = Vec::new();
        notes.push(
            "release composes the manifest-adjacent build-and-sync path with deploy-then-upgrade-on-conflict semantics"
                .to_owned(),
        );
        if uses_api_token {
            notes.push("API token will be forwarded to the Torii control plane".to_owned());
        }

        let build_and_sync = if self.skip_build {
            notes.push("release skipped the root build-and-sync step".to_owned());
            None
        } else {
            Some(
                AppBuildAndSyncArgs {
                    manifest: self.manifest.clone(),
                    dry_run: self.dry_run,
                }
                .run()?,
            )
        };
        if self.skip_build && !self.dry_run {
            let manifest: SoracloudAppManifestV1 = load_json(&self.manifest)?;
            manifest.validate()?;
            let manifest_dir = self
                .manifest
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .to_path_buf();
            let synced = sync_app_manifest_service_refs(&manifest, &manifest_dir)
                .wrap_err("failed to sync app service manifests after --skip-build")?;
            notes.push(format!(
                "release synchronized {} service manifest pair(s) after --skip-build",
                synced.len()
            ));
        }

        let plan = build_app_local_plan_output(self.manifest.as_path())?;
        notes.extend(plan.notes.iter().cloned());

        if self.dry_run {
            let report = build_soracloud_app_report(
                plan.app_name.clone(),
                plan.manifest_path.clone(),
                true,
                vec![
                    app_phase_report(
                        "build",
                        true,
                        self.skip_build,
                        vec![if self.skip_build {
                            "build step would be skipped".to_owned()
                        } else {
                            "build script plan resolved".to_owned()
                        }],
                    ),
                    skipped_app_phase("sync_manifests", "dry-run does not mutate manifests"),
                    skipped_app_phase("doctor", "dry-run does not run app doctor"),
                    skipped_app_phase("publish", "dry-run does not publish artifacts"),
                    skipped_app_phase("sign", "dry-run does not sign requests"),
                    skipped_app_phase("submit", "dry-run does not submit transactions"),
                    skipped_app_phase("status", "dry-run does not query live status"),
                    skipped_app_phase("verify", "dry-run reports the planned release only"),
                ],
                None,
                plan.routes.clone(),
                app_report_services_from_plan(&plan.services),
                None,
                Vec::new(),
                "Run `iroha soracloud app simulate` for a local non-mutating readiness report or `iroha soracloud app release` without --dry-run to deploy.".to_owned(),
            );
            return Ok(AppReleaseOutput {
                report,
                mode: "dry_run".to_owned(),
                release_mode: "deploy_or_upgrade_on_conflict".to_owned(),
                torii_url,
                uses_api_token,
                skip_build: self.skip_build,
                plan,
                build_and_sync,
                release_response: None,
                status_response: None,
                notes,
            });
        }

        let doctor = AppDoctorArgs {
            manifest: self.manifest.clone(),
        }
        .run()?;
        if !doctor.ok {
            return Err(eyre!(
                "app doctor failed before release: {}",
                doctor.report.blockers.join(", ")
            ));
        }

        let deploy_args = AppDeployArgs {
            manifest: self.manifest.clone(),
            control: self.control.clone(),
        };
        let (release_mode, release_response) =
            match deploy_args.run(MutationMode::Deploy, authority, key_pair) {
                Ok(output) => ("Deploy".to_owned(), output),
                Err(error) if should_retry_app_deploy_as_upgrade(&error) => {
                    notes.push(
                        "release detected an already-deployed app and retried with upgrade"
                            .to_owned(),
                    );
                    let output = AppDeployArgs {
                        manifest: self.manifest.clone(),
                        control: self.control.clone(),
                    }
                    .run(MutationMode::Upgrade, authority, key_pair)?;
                    ("Upgrade".to_owned(), output)
                }
                Err(error) => return Err(error),
            };

        notes.extend(release_response.notes.iter().cloned());
        let status_response = AppStatusArgs {
            manifest: self.manifest.clone(),
            control: self.control.clone(),
        }
        .run()?;
        notes.extend(status_response.notes.iter().cloned());
        let app_infra_manifest_hash = release_response.app_infra_manifest_hash;
        let report = build_soracloud_app_report(
            plan.app_name.clone(),
            plan.manifest_path.clone(),
            status_response.report.ok,
            vec![
                app_phase_report(
                    "build",
                    true,
                    self.skip_build,
                    vec![if self.skip_build {
                        "build scripts were skipped by --skip-build".to_owned()
                    } else {
                        "build-and-sync script completed".to_owned()
                    }],
                ),
                app_phase_report(
                    "sync_manifests",
                    true,
                    false,
                    vec!["manifest hashes were synchronized before release submission".to_owned()],
                ),
                app_phase_report("doctor", true, false, doctor.notes.clone()),
                app_phase_report("publish", true, false, release_response.notes.clone()),
                app_phase_report(
                    "sign",
                    true,
                    false,
                    vec!["signed app-infra request".to_owned()],
                ),
                app_phase_report(
                    "submit",
                    true,
                    false,
                    vec![format!("release mode: {release_mode}")],
                ),
                app_phase_report(
                    "status",
                    status_response.report.ok,
                    false,
                    status_response.notes.clone(),
                ),
                skipped_app_phase(
                    "verify",
                    "Hayahi performs live health verification outside the generic app CLI",
                ),
            ],
            app_infra_manifest_hash,
            plan.routes.clone(),
            app_report_services_from_plan(&plan.services),
            None,
            status_response.report.blockers.clone(),
            if status_response.report.ok {
                "Release submitted and status returned without app-level blockers.".to_owned()
            } else {
                "Resolve status blockers before promoting the rollout.".to_owned()
            },
        );
        Ok(AppReleaseOutput {
            report,
            mode: "completed".to_owned(),
            release_mode,
            torii_url,
            uses_api_token,
            skip_build: self.skip_build,
            plan,
            build_and_sync,
            release_response: Some(release_response),
            status_response: Some(status_response),
            notes,
        })
    }
}

/// Arguments for `iroha soracloud app simulate`.
#[derive(clap::Args, Debug)]
pub struct AppSimulateArgs {
    /// Path to a `SoracloudAppManifestV1` JSON document.
    #[arg(long, value_name = "PATH", default_value = "app_manifest.json")]
    manifest: PathBuf,
}

impl AppSimulateArgs {
    fn run(self, _authority: &AccountId, key_pair: &KeyPair) -> Result<AppSimulateOutput> {
        let manifest_path = self.manifest.clone();
        let manifest_dir = manifest_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        let manifest: SoracloudAppManifestV1 = load_json(&manifest_path)?;
        manifest.validate()?;
        let (synced_manifests, app_infra_bundles) =
            project_app_manifest_service_refs(&manifest, &manifest_dir)?;
        let plan = build_app_local_plan_output(&manifest_path)?;
        let planned_static_site = manifest
            .static_site
            .as_ref()
            .map(|static_site| {
                plan_app_static_site_publication(&manifest, &manifest_dir, static_site, key_pair)
            })
            .transpose()?;
        let app_infra_manifest =
            build_app_infra_manifest(&manifest, planned_static_site.as_ref(), &app_infra_bundles)?;
        let app_infra_manifest_hash = app_infra_manifest.manifest_hash();
        let app_infra_request = signed_app_infra_request(
            MutationMode::Deploy,
            app_infra_manifest,
            Vec::new(),
            key_pair,
        )?;
        let app_infra_request_value = json::to_value(&app_infra_request)
            .wrap_err("failed to encode simulated app request")?;
        let notes = vec![
            "simulate completed without live Torii reads or transaction submission".to_owned(),
            format!(
                "would synchronize {} service manifest pair(s)",
                synced_manifests.len()
            ),
            "would publish static site and service artifacts required by the app release"
                .to_owned(),
            "would submit a canonical app-infra deploy request".to_owned(),
        ];
        let report = build_soracloud_app_report(
            plan.app_name.clone(),
            plan.manifest_path.clone(),
            true,
            vec![
                skipped_app_phase("build", "simulate does not run build scripts"),
                app_phase_report(
                    "sync_manifests",
                    true,
                    false,
                    vec![format!(
                        "manifest sync projection covers {} service manifest pair(s)",
                        synced_manifests.len()
                    )],
                ),
                app_phase_report(
                    "doctor",
                    true,
                    false,
                    vec!["local topology projection succeeded".to_owned()],
                ),
                app_phase_report(
                    "publish",
                    true,
                    false,
                    vec!["SoraFS content hashes were computed locally".to_owned()],
                ),
                app_phase_report(
                    "sign",
                    true,
                    false,
                    vec!["app-infra request provenance shape was signed locally".to_owned()],
                ),
                skipped_app_phase("submit", "simulate never submits transactions"),
                skipped_app_phase("status", "simulate never queries live Torii status"),
                skipped_app_phase("verify", "simulate reports release readiness only"),
            ],
            Some(app_infra_manifest_hash),
            plan.routes.clone(),
            app_report_services_from_plan(&plan.services),
            manifest.static_site.clone(),
            Vec::new(),
            "Run `iroha soracloud app release` against a Torii URL to publish and submit."
                .to_owned(),
        );

        Ok(AppSimulateOutput {
            report,
            mode: "simulated".to_owned(),
            plan,
            synced_manifests,
            planned_static_site,
            app_infra_request: Some(app_infra_request_value),
            notes,
        })
    }
}

/// Arguments for `soracloud app dev`.
#[derive(clap::Args, Debug)]
pub struct AppLocalDevArgs {
    /// Path to a `SoracloudAppManifestV1` JSON document.
    #[arg(long, value_name = "PATH", default_value = "app_manifest.json")]
    manifest: PathBuf,
    /// Print the resolved dev command plan without executing it.
    #[arg(long, default_value_t = false)]
    dry_run: bool,
}

impl AppLocalDevArgs {
    fn run(self) -> Result<AppLocalDevOutput> {
        let plan = build_app_local_plan_output(self.manifest.as_path())?;
        let script_path = resolve_app_root_script(self.manifest.as_path(), "dev.sh")?;
        let source_context = format!("`{}`", self.manifest.display());
        let process = run_workspace_process(
            &script_path,
            "local dev",
            &source_context,
            self.dry_run,
            true,
        )?;
        Ok(app_workspace_process_output(
            plan,
            &self.manifest,
            &script_path,
            "",
            process,
            vec!["./dev.sh".to_owned()],
        ))
    }
}

/// Arguments for `soracloud app build`.
#[derive(clap::Args, Debug)]
pub struct AppBuildAndSyncArgs {
    /// Path to a `SoracloudAppManifestV1` JSON document.
    #[arg(long, value_name = "PATH", default_value = "app_manifest.json")]
    manifest: PathBuf,
    /// Print the resolved build-and-sync command plan without executing it.
    #[arg(long, default_value_t = false)]
    dry_run: bool,
}

impl AppBuildAndSyncArgs {
    fn run(self) -> Result<AppBuildAndSyncOutput> {
        let script_path = resolve_app_root_script(self.manifest.as_path(), "build-and-sync.sh")?;
        let source_context = format!("`{}`", self.manifest.display());
        let process = run_workspace_process(
            &script_path,
            "build-and-sync",
            &source_context,
            self.dry_run,
            false,
        )?;
        let mut plan = build_app_local_plan_output(self.manifest.as_path())?;
        if process.mode == "completed" {
            plan.notes.push(
                "build-and-sync completed through the manifest-adjacent root script".to_owned(),
            );
        }
        Ok(app_workspace_process_output(
            plan,
            &self.manifest,
            &script_path,
            "",
            process,
            vec!["./build-and-sync.sh".to_owned()],
        ))
    }
}

/// Arguments for `soracloud app doctor`.
#[cfg(test)]
#[derive(clap::Args, Debug)]
pub struct AppDoctorWorkspaceArgs {
    /// Path to a `SoracloudAppManifestV1` JSON document.
    #[arg(long, value_name = "PATH", default_value = "app_manifest.json")]
    manifest: PathBuf,
    /// Print the resolved doctor command plan without executing it.
    #[arg(long, default_value_t = false)]
    dry_run: bool,
}

#[cfg(test)]
impl AppDoctorWorkspaceArgs {
    fn run(self) -> Result<AppDoctorWorkspaceOutput> {
        let mut plan = build_app_local_plan_output(self.manifest.as_path())?;
        let script_path = resolve_app_root_script(self.manifest.as_path(), "doctor.sh")?;
        let source_context = format!("`{}`", self.manifest.display());
        let process =
            run_workspace_process(&script_path, "doctor", &source_context, self.dry_run, false)?;
        if process.mode == "dry_run" {
            plan.notes
                .push("doctor will run the manifest-adjacent root doctor script".to_owned());
        } else {
            plan.notes
                .push("doctor completed through the manifest-adjacent root script".to_owned());
        }
        Ok(app_workspace_process_output(
            plan,
            &self.manifest,
            &script_path,
            "doctor.sh",
            process,
            vec!["./doctor.sh".to_owned()],
        ))
    }
}

/// Arguments for `soracloud app deploy` and `soracloud app upgrade`.
#[cfg(test)]
#[derive(clap::Args, Debug)]
pub struct AppWorkspaceMutationArgs {
    /// Path to a `SoracloudAppManifestV1` JSON document.
    #[arg(long, value_name = "PATH", default_value = "app_manifest.json")]
    manifest: PathBuf,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
    /// Print the resolved deploy or upgrade command plan without executing it.
    #[arg(long, default_value_t = false)]
    dry_run: bool,
}

#[cfg(test)]
impl AppWorkspaceMutationArgs {
    fn run(self, mode: MutationMode) -> Result<AppWorkspaceMutationScriptOutput> {
        run_app_workspace_mutation_script(
            AppWorkspaceMutationScriptInput {
                manifest: &self.manifest,
                torii_url: self.control.torii_url.as_deref(),
                api_token: self.control.api_token.as_deref(),
                timeout_secs: self.control.timeout_secs,
                dry_run: self.dry_run,
            },
            mode.workspace_script_name(),
            mode.label_lowercase(),
        )
    }
}

/// Arguments for `soracloud app release`.
#[cfg(test)]
#[derive(clap::Args, Debug)]
pub struct AppReleaseWorkspaceArgs {
    /// Path to a `SoracloudAppManifestV1` JSON document.
    #[arg(long, value_name = "PATH", default_value = "app_manifest.json")]
    manifest: PathBuf,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
    /// Print the resolved release command plan without executing it.
    #[arg(long, default_value_t = false)]
    dry_run: bool,
}

#[cfg(test)]
impl AppReleaseWorkspaceArgs {
    fn run(self) -> Result<AppWorkspaceMutationScriptOutput> {
        run_app_workspace_mutation_script(
            AppWorkspaceMutationScriptInput {
                manifest: &self.manifest,
                torii_url: self.control.torii_url.as_deref(),
                api_token: self.control.api_token.as_deref(),
                timeout_secs: self.control.timeout_secs,
                dry_run: self.dry_run,
            },
            "release.sh",
            "release",
        )
    }
}

#[cfg(test)]
struct AppWorkspaceMutationScriptInput<'a> {
    manifest: &'a Path,
    torii_url: Option<&'a str>,
    api_token: Option<&'a str>,
    timeout_secs: u64,
    dry_run: bool,
}

#[cfg(test)]
fn run_app_workspace_mutation_script(
    input: AppWorkspaceMutationScriptInput<'_>,
    script_name: &'static str,
    script_label: &'static str,
) -> Result<AppWorkspaceMutationScriptOutput> {
    let plan = build_app_local_plan_output(input.manifest)?;
    let script_path = resolve_app_root_script(input.manifest, script_name)?;
    let working_dir = script_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let torii_url = require_torii_url(input.torii_url)?.to_owned();
    let command = build_app_workspace_mutation_command(script_name, input.timeout_secs);
    let mut notes = plan.notes;
    notes.push(format!(
        "{script_label} will run through the manifest-adjacent root script after exporting TORII_URL"
    ));
    if input.api_token.is_some() {
        notes.push(
            "API token will be forwarded through API_TOKEN instead of the command line".to_owned(),
        );
    }

    let (mode, exit_status) = if input.dry_run {
        ("dry_run", None)
    } else {
        let mut process = ProcessCommand::new(&script_path);
        process
            .current_dir(&working_dir)
            .env("TORII_URL", &torii_url);
        if let Some(api_token) = input.api_token {
            process.env("API_TOKEN", api_token);
        }
        process
            .arg("--timeout-secs")
            .arg(input.timeout_secs.to_string());
        let status = process.status().wrap_err_with(|| {
            format!(
                "failed to run {script_label} script `{}` resolved from `{}`",
                script_path.display(),
                input.manifest.display()
            )
        })?;
        let exit_status = status.code();
        if !status.success() {
            let rendered_status = exit_status
                .map(|code| code.to_string())
                .unwrap_or_else(|| "terminated by signal".to_owned());
            return Err(eyre!(
                "{script_label} script `{}` exited with status {rendered_status}",
                script_path.display()
            ));
        }
        notes.push(format!(
            "{script_label} completed through the manifest-adjacent root script"
        ));
        ("completed", exit_status)
    };

    Ok(AppWorkspaceMutationScriptOutput {
        app_name: plan.app_name,
        public_url: plan.public_url,
        hostname: plan.hostname.clone(),
        manifest_path: input.manifest.to_string_lossy().into_owned(),
        workspace_dir: plan.workspace_dir.clone(),
        workspace_scripts: plan.workspace_scripts.clone(),
        working_dir: working_dir.to_string_lossy().into_owned(),
        script_path: script_path.to_string_lossy().into_owned(),
        script_name: script_name.to_owned(),
        mode: mode.to_owned(),
        torii_url,
        uses_api_token: input.api_token.is_some(),
        has_mixed_planes: plan.has_mixed_planes,
        hosted_http_service_count: plan.hosted_http_service_count,
        deterministic_service_count: plan.deterministic_service_count,
        frontend: plan.frontend.clone(),
        services: plan.services.clone(),
        routes: plan.routes.clone(),
        command,
        exit_status,
        notes,
    })
}

fn resolve_app_root_script(manifest_path: &Path, script_name: &str) -> Result<PathBuf> {
    let manifest_dir = manifest_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let script_path = manifest_dir.join(script_name);
    if !script_path.is_file() {
        return Err(eyre!(
            "expected app-local script `{}` adjacent to manifest `{}`",
            script_path.display(),
            manifest_path.display()
        ));
    }
    fs::canonicalize(&script_path).wrap_err_with(|| {
        format!(
            "failed to canonicalize app-local script {}",
            script_path.display()
        )
    })
}

fn canonicalize_cli_arg_path(path: Option<&Path>, flag_name: &str) -> Result<Option<PathBuf>> {
    let Some(path) = path else {
        return Ok(None);
    };
    let canonical = fs::canonicalize(path)
        .wrap_err_with(|| format!("failed to resolve {flag_name} path `{}`", path.display()))?;
    Ok(Some(canonical))
}

fn build_service_workspace_mutation_command(
    script_name: &str,
    timeout_secs: u64,
    initial_configs: Option<&Path>,
    initial_secrets: Option<&Path>,
) -> Vec<String> {
    let mut command = vec![format!("./{script_name}")];
    if let Some(path) = initial_configs {
        command.push("--initial-configs".to_owned());
        command.push(path.to_string_lossy().into_owned());
    }
    if let Some(path) = initial_secrets {
        command.push("--initial-secrets".to_owned());
        command.push(path.to_string_lossy().into_owned());
    }
    command.push("--timeout-secs".to_owned());
    command.push(timeout_secs.to_string());
    command
}

#[cfg(test)]
fn build_app_workspace_mutation_command(script_name: &str, timeout_secs: u64) -> Vec<String> {
    vec![
        format!("./{script_name}"),
        "--timeout-secs".to_owned(),
        timeout_secs.to_string(),
    ]
}

fn resolve_optional_workspace_service_name(
    service_name: Option<String>,
    container_manifest: Option<&Path>,
    service_manifest: Option<&Path>,
    command_name: &str,
) -> Result<Option<String>> {
    let normalized_service_name = service_name
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned);

    match (container_manifest, service_manifest) {
        (None, None) => Ok(normalized_service_name),
        (Some(_), None) | (None, Some(_)) => Err(eyre!(
            "`{command_name}` requires both --container and --service when resolving the service name from workspace manifests"
        )),
        (Some(container_manifest), Some(service_manifest)) => {
            let _: SoraContainerManifestV1 = load_json(container_manifest)?;
            let service: SoraServiceManifestV1 = load_json(service_manifest)?;
            let resolved_service_name = service.service_name.to_string();
            if let Some(expected_service_name) = normalized_service_name
                && expected_service_name != resolved_service_name
            {
                return Err(eyre!(
                    "--service-name `{expected_service_name}` does not match the service manifest `{}` resolved as `{resolved_service_name}`",
                    service_manifest.display()
                ));
            }
            Ok(Some(resolved_service_name))
        }
    }
}

fn resolve_required_workspace_service_name(
    service_name: Option<String>,
    container_manifest: Option<&Path>,
    service_manifest: Option<&Path>,
    command_name: &str,
) -> Result<String> {
    resolve_optional_workspace_service_name(
        service_name,
        container_manifest,
        service_manifest,
        command_name,
    )?
    .ok_or_else(|| {
        eyre!(
            "`{command_name}` requires --service-name or a manifest pair via --container and --service"
        )
    })
}

fn workspace_script_path_if_exists(workspace_dir: &Path, script_name: &str) -> Option<String> {
    let path = workspace_dir.join(script_name);
    path.is_file().then(|| path.to_string_lossy().into_owned())
}

fn app_service_workspace_dir(
    container_manifest: &Path,
    service_manifest: &Path,
) -> Option<PathBuf> {
    let container_dir = container_manifest.parent()?;
    let service_dir = service_manifest.parent()?;
    (container_dir == service_dir).then(|| container_dir.to_path_buf())
}

fn app_service_workspace_scripts(
    service_workspace_dir: Option<&Path>,
) -> AppLocalServiceWorkspaceScriptsOutput {
    AppLocalServiceWorkspaceScriptsOutput {
        dev: service_workspace_dir.and_then(|dir| workspace_script_path_if_exists(dir, "dev.sh")),
        build: service_workspace_dir
            .and_then(|dir| workspace_script_path_if_exists(dir, "build.sh")),
        verify_build: service_workspace_dir
            .and_then(|dir| workspace_script_path_if_exists(dir, "verify-build.sh")),
    }
}

struct AppServiceProjection {
    service_name: String,
    workspace_path: Option<PathBuf>,
    workspace_dir: String,
    workspace_scripts: AppLocalServiceWorkspaceScriptsOutput,
    execution_plane: String,
    runtime: String,
    route_host: Option<String>,
    route_path_prefix: Option<String>,
    route_visibility: Option<String>,
    is_hosted_http: bool,
    is_deterministic: bool,
}

fn project_app_service(
    container_path: &Path,
    service_path: &Path,
    manifest_dir: &Path,
    container: &SoraContainerManifestV1,
    service: &SoraServiceManifestV1,
) -> AppServiceProjection {
    let service_workspace_dir = app_service_workspace_dir(container_path, service_path);
    AppServiceProjection {
        service_name: service.service_name.to_string(),
        workspace_dir: service_workspace_dir
            .clone()
            .unwrap_or_else(|| manifest_dir.to_path_buf())
            .to_string_lossy()
            .into_owned(),
        workspace_scripts: app_service_workspace_scripts(service_workspace_dir.as_deref()),
        workspace_path: service_workspace_dir,
        execution_plane: format!("{:?}", service.execution_plane),
        runtime: format!("{:?}", container.runtime),
        route_host: service.route.as_ref().map(|route| route.host.clone()),
        route_path_prefix: service
            .route
            .as_ref()
            .map(|route| route.path_prefix.clone()),
        route_visibility: service
            .route
            .as_ref()
            .map(|route| format!("{:?}", route.visibility)),
        is_hosted_http: service.execution_plane == SoraServiceExecutionPlaneV1::HttpService
            && container.runtime == SoraContainerRuntimeV1::Inrou,
        is_deterministic: service.execution_plane
            == SoraServiceExecutionPlaneV1::DeterministicService
            && container.runtime == SoraContainerRuntimeV1::Ivm,
    }
}

struct ServiceWorkspacePlan {
    service_name: String,
    execution_plane: String,
    runtime: String,
    route_host: Option<String>,
    route_path_prefix: Option<String>,
    route_visibility: Option<String>,
    replica_count: u16,
    state_binding_count: u32,
    lease_volume_count: u32,
    handler_count: u32,
    routes: Vec<ServiceLocalRouteOutput>,
    workspace_dir: String,
    workspace_scripts: ServiceWorkspaceScriptsOutput,
    notes: Vec<String>,
}

fn resolve_service_workspace_script(
    container_manifest: &Path,
    service_manifest: &Path,
    script_name: &str,
) -> Result<PathBuf> {
    let container_dir = container_manifest
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let service_dir = service_manifest
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    if container_dir != service_dir {
        return Err(eyre!(
            "container manifest `{}` and service manifest `{}` must share a parent directory for workspace script resolution",
            container_manifest.display(),
            service_manifest.display()
        ));
    }
    let script_path = container_dir.join(script_name);
    if !script_path.is_file() {
        return Err(eyre!(
            "expected workspace script `{}` adjacent to `{}` and `{}`",
            script_path.display(),
            container_manifest.display(),
            service_manifest.display()
        ));
    }
    fs::canonicalize(&script_path).wrap_err_with(|| {
        format!(
            "failed to canonicalize workspace script {}",
            script_path.display()
        )
    })
}

fn build_service_workspace_plan(
    container_manifest: &Path,
    service_manifest: &Path,
) -> Result<ServiceWorkspacePlan> {
    let container_dir = container_manifest
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let container: SoraContainerManifestV1 = load_json(container_manifest)?;
    let service: SoraServiceManifestV1 = load_json(service_manifest)?;
    let bundle = SoraDeploymentBundleV1 {
        schema_version: SORA_DEPLOYMENT_BUNDLE_VERSION_V1,
        container: container.clone(),
        service: service.clone(),
    };
    bundle.validate_for_admission().wrap_err_with(|| {
        format!(
            "service `{}` is not locally admissible; run `iroha soracloud service sync-manifests --container {} --service {}` after manifest edits",
            service.service_name,
            container_manifest.display(),
            service_manifest.display()
        )
    })?;

    let mut notes = Vec::new();
    if service.execution_plane == SoraServiceExecutionPlaneV1::HttpService
        && container.runtime == SoraContainerRuntimeV1::Inrou
    {
        notes.push("workspace targets the hosted HttpService + Inrou production plane".to_owned());
    }
    if service.execution_plane == SoraServiceExecutionPlaneV1::DeterministicService
        && container.runtime == SoraContainerRuntimeV1::Ivm
    {
        notes.push("workspace targets the deterministic IVM production plane".to_owned());
    }
    let route_host = service.route.as_ref().map(|route| route.host.clone());
    let route_path_prefix = service
        .route
        .as_ref()
        .map(|route| route.path_prefix.clone());
    let route_visibility = service
        .route
        .as_ref()
        .map(|route| format!("{:?}", route.visibility));
    let mut routes = Vec::new();
    if let Some(route) = service.route.as_ref() {
        routes.push(ServiceLocalRouteOutput {
            route_kind: if service.execution_plane == SoraServiceExecutionPlaneV1::HttpService
                && container.runtime == SoraContainerRuntimeV1::Inrou
            {
                "hosted_http_prefix".to_owned()
            } else {
                "service_prefix".to_owned()
            },
            host: route.host.clone(),
            path: route.path_prefix.clone(),
            handler_name: None,
            handler_class: None,
            certified_response: None,
            mailbox_queue: None,
        });

        for handler in &service.handlers {
            if let Some(handler_path) = handler.route_path.as_deref() {
                routes.push(ServiceLocalRouteOutput {
                    route_kind: "handler".to_owned(),
                    host: route.host.clone(),
                    path: join_service_route_path(&route.path_prefix, handler_path),
                    handler_name: Some(handler.handler_name.to_string()),
                    handler_class: Some(format!("{:?}", handler.class)),
                    certified_response: Some(format!("{:?}", handler.certified_response)),
                    mailbox_queue: handler
                        .mailbox
                        .as_ref()
                        .map(|mailbox| mailbox.queue_name.to_string()),
                });
            }
        }
    }

    Ok(ServiceWorkspacePlan {
        service_name: service.service_name.to_string(),
        execution_plane: format!("{:?}", service.execution_plane),
        runtime: format!("{:?}", container.runtime),
        route_host,
        route_path_prefix,
        route_visibility,
        replica_count: service.replicas.get(),
        state_binding_count: u32::try_from(service.state_bindings.len())
            .expect("service state binding count fits in u32"),
        lease_volume_count: u32::try_from(service.lease_volumes.len())
            .expect("service lease volume count fits in u32"),
        handler_count: u32::try_from(service.handlers.len())
            .expect("service handler count fits in u32"),
        routes,
        workspace_dir: container_dir.to_string_lossy().into_owned(),
        workspace_scripts: ServiceWorkspaceScriptsOutput {
            local_dev: workspace_script_path_if_exists(&container_dir, "dev.sh"),
            build_and_sync: workspace_script_path_if_exists(&container_dir, "build-and-sync.sh"),
            doctor: workspace_script_path_if_exists(&container_dir, "doctor.sh"),
            release: workspace_script_path_if_exists(&container_dir, "release.sh"),
            deploy: workspace_script_path_if_exists(&container_dir, "deploy.sh"),
            upgrade: workspace_script_path_if_exists(&container_dir, "upgrade.sh"),
        },
        notes,
    })
}

fn build_service_local_plan_output(
    container_manifest: &Path,
    service_manifest: &Path,
) -> Result<ServiceLocalPlanOutput> {
    let plan = build_service_workspace_plan(container_manifest, service_manifest)?;
    Ok(ServiceLocalPlanOutput {
        service_name: plan.service_name,
        container_manifest_path: container_manifest.to_string_lossy().into_owned(),
        service_manifest_path: service_manifest.to_string_lossy().into_owned(),
        workspace_dir: plan.workspace_dir,
        workspace_scripts: plan.workspace_scripts,
        execution_plane: plan.execution_plane,
        runtime: plan.runtime,
        route_host: plan.route_host,
        route_path_prefix: plan.route_path_prefix,
        route_visibility: plan.route_visibility,
        replica_count: plan.replica_count,
        state_binding_count: plan.state_binding_count,
        lease_volume_count: plan.lease_volume_count,
        handler_count: plan.handler_count,
        routes: plan.routes,
        notes: plan.notes,
    })
}

fn build_direct_service_mutation_output(
    container_manifest: &Path,
    service_manifest: &Path,
    plan: ServiceWorkspacePlan,
    mode: MutationMode,
    torii_url: &str,
    uses_api_token: bool,
    published_public_discovery: Option<PublicServiceDiscoveryPublishOutput>,
    response: norito::json::Value,
) -> ServiceMutationOutput {
    let mut notes = plan.notes;
    notes.push(format!(
        "{} reconciled the local manifest pair against live Torii status",
        mode.label_lowercase()
    ));
    if uses_api_token {
        notes.push("API token was forwarded to the Torii control plane".to_owned());
    }
    let current_version = response
        .get("current_version")
        .and_then(norito::json::Value::as_str)
        .map(ToOwned::to_owned);
    let rollout_handle = response
        .get("rollout_handle")
        .and_then(norito::json::Value::as_str)
        .map(ToOwned::to_owned);
    let rollout_stage = response.get("rollout_stage").cloned();
    let stage = response.get("stage").cloned();
    let traffic_percent = response
        .get("traffic_percent")
        .and_then(norito::json::Value::as_u64)
        .and_then(|value| u8::try_from(value).ok());

    ServiceMutationOutput {
        service_name: plan.service_name,
        container_manifest_path: container_manifest.to_string_lossy().into_owned(),
        service_manifest_path: service_manifest.to_string_lossy().into_owned(),
        workspace_dir: plan.workspace_dir,
        workspace_scripts: plan.workspace_scripts,
        mode: match mode {
            MutationMode::Deploy => "Deploy",
            MutationMode::Upgrade => "Upgrade",
        }
        .to_owned(),
        execution_plane: plan.execution_plane,
        runtime: plan.runtime,
        route_host: plan.route_host,
        route_path_prefix: plan.route_path_prefix,
        route_visibility: plan.route_visibility,
        replica_count: plan.replica_count,
        state_binding_count: plan.state_binding_count,
        lease_volume_count: plan.lease_volume_count,
        handler_count: plan.handler_count,
        torii_url: torii_url.to_owned(),
        uses_api_token,
        routes: plan.routes,
        published_public_discovery,
        current_version,
        rollout_handle,
        rollout_stage,
        stage,
        traffic_percent,
        response,
        notes,
    }
}

fn attach_service_plan_to_output(
    output: &mut json::Value,
    service_plan: Option<ServiceLocalPlanOutput>,
) -> Result<()> {
    let Some(service_plan) = service_plan else {
        return Ok(());
    };
    let Some(root) = output.as_object_mut() else {
        return Err(eyre!("expected JSON object when attaching service plan"));
    };
    root.insert("service_plan".to_owned(), json::to_value(&service_plan)?);
    Ok(())
}

fn output_with_service_plan(
    mut output: json::Value,
    service_plan: Option<ServiceLocalPlanOutput>,
) -> Result<json::Value> {
    attach_service_plan_to_output(&mut output, service_plan)?;
    Ok(output)
}

fn app_phase_report(
    name: &str,
    ok: bool,
    skipped: bool,
    diagnostics: Vec<String>,
) -> SoracloudAppPhaseReportV1 {
    SoracloudAppPhaseReportV1 {
        name: name.to_owned(),
        ok,
        skipped,
        diagnostics,
    }
}

fn skipped_app_phase(name: &str, reason: &str) -> SoracloudAppPhaseReportV1 {
    app_phase_report(name, true, true, vec![reason.to_owned()])
}

fn app_report_services_from_plan(
    services: &[AppLocalServicePlanOutput],
) -> Vec<SoracloudAppReportServiceV1> {
    services
        .iter()
        .map(|service| SoracloudAppReportServiceV1 {
            service_name: service.service_name.clone(),
            execution_plane: service.execution_plane.clone(),
            runtime: service.runtime.clone(),
        })
        .collect()
}

fn app_report_services_from_mutation(
    services: &[AppServiceMutationOutput],
) -> Vec<SoracloudAppReportServiceV1> {
    services
        .iter()
        .map(|service| SoracloudAppReportServiceV1 {
            service_name: service.service_name.clone(),
            execution_plane: service.execution_plane.clone(),
            runtime: service.runtime.clone(),
        })
        .collect()
}

fn app_report_services_from_status(
    services: &[AppServiceStatusOutput],
) -> Vec<SoracloudAppReportServiceV1> {
    services
        .iter()
        .map(|service| SoracloudAppReportServiceV1 {
            service_name: service.service_name.clone(),
            execution_plane: service.execution_plane.clone(),
            runtime: service.runtime.clone(),
        })
        .collect()
}

fn build_soracloud_app_report(
    app_name: String,
    manifest_path: String,
    ok: bool,
    phases: Vec<SoracloudAppPhaseReportV1>,
    app_infra_manifest_hash: Option<Hash>,
    routes: Vec<AppLocalRoutePlanOutput>,
    services: Vec<SoracloudAppReportServiceV1>,
    static_site: Option<SoracloudAppStaticSiteV1>,
    blockers: Vec<String>,
    next_action: String,
) -> SoracloudAppReportV1 {
    SoracloudAppReportV1 {
        schema_version: SORACLOUD_APP_REPORT_SCHEMA_VERSION.to_owned(),
        app_name,
        manifest_path,
        ok,
        phases,
        app_infra_manifest_hash,
        routes,
        services,
        static_site,
        blockers,
        next_action,
    }
}

fn maybe_service_local_plan(
    container_manifest: Option<&Path>,
    service_manifest: Option<&Path>,
) -> Result<Option<ServiceLocalPlanOutput>> {
    match (container_manifest, service_manifest) {
        (Some(container_manifest), Some(service_manifest)) => Ok(Some(
            build_service_local_plan_output(container_manifest, service_manifest)?,
        )),
        _ => Ok(None),
    }
}

fn resolve_service_command_context(
    service_name: Option<String>,
    container_manifest: Option<&Path>,
    service_manifest: Option<&Path>,
    command_label: &str,
) -> Result<(Option<ServiceLocalPlanOutput>, String)> {
    let service_plan = maybe_service_local_plan(container_manifest, service_manifest)?;
    let service_name = resolve_required_workspace_service_name(
        service_name,
        container_manifest,
        service_manifest,
        command_label,
    )?;
    Ok((service_plan, service_name))
}

fn build_app_frontend_projection(
    public_url: &str,
    static_site: Option<&SoracloudAppStaticSiteV1>,
    manifest_path: &Path,
) -> Result<Option<AppLocalFrontendPlanOutput>> {
    let public_origin = normalize_app_public_origin_url(public_url, manifest_path)?;
    Ok(static_site.map(|static_site| {
        let cid_gateway_url_template = (static_site.publish_mode
            == APP_STATIC_SITE_PUBLISH_MODE_CID_ONLY)
            .then(|| format!("{public_origin}sorafs/cid/<cid>"));
        let root_binding_url = (static_site.publish_mode
            == APP_STATIC_SITE_PUBLISH_MODE_ROOT_BINDING)
            .then(|| public_origin.to_string());
        AppLocalFrontendPlanOutput {
            dist_dir: static_site.dist_dir.clone(),
            mount_path: static_site.mount_path.clone(),
            publish_mode: static_site.publish_mode.clone(),
            api_base_path: static_site.api_base_path.clone(),
            cid_gateway_url_template,
            root_binding_url,
        }
    }))
}

#[derive(Clone, Debug)]
struct AppRootProjection {
    manifest_path: String,
    public_url: String,
    hostname: String,
    workspace_dir: String,
    workspace_scripts: AppLocalWorkspaceScriptsOutput,
}

fn build_app_root_projection(manifest_path: &Path, public_url: &str) -> Result<AppRootProjection> {
    let manifest_dir = manifest_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let public_origin = normalize_app_public_origin_url(public_url, manifest_path)?;
    let hostname = public_origin
        .host_str()
        .ok_or_else(|| eyre!("app manifest public_url must include a hostname"))?
        .to_owned();

    Ok(AppRootProjection {
        manifest_path: manifest_path.to_string_lossy().into_owned(),
        public_url: public_url.to_owned(),
        hostname,
        workspace_dir: manifest_dir.to_string_lossy().into_owned(),
        workspace_scripts: AppLocalWorkspaceScriptsOutput {
            local_dev: workspace_script_path_if_exists(&manifest_dir, "dev.sh"),
            build_and_sync: workspace_script_path_if_exists(&manifest_dir, "build-and-sync.sh"),
            doctor: workspace_script_path_if_exists(&manifest_dir, "doctor.sh"),
            release: workspace_script_path_if_exists(&manifest_dir, "release.sh"),
            deploy: workspace_script_path_if_exists(&manifest_dir, "deploy.sh"),
            upgrade: workspace_script_path_if_exists(&manifest_dir, "upgrade.sh"),
        },
    })
}

fn build_app_local_plan_output(manifest_path: &Path) -> Result<AppLocalPlanOutput> {
    let manifest: SoracloudAppManifestV1 = load_json(manifest_path)?;
    manifest.validate()?;
    let manifest_dir = manifest_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let root = build_app_root_projection(manifest_path, &manifest.public_url)?;

    let frontend = build_app_frontend_projection(
        &manifest.public_url,
        manifest.static_site.as_ref(),
        manifest_path,
    )?;

    let mut services = Vec::with_capacity(manifest.services.len());
    let mut routes = Vec::new();
    let mut hosted_http_service_count = 0_u32;
    let mut deterministic_service_count = 0_u32;

    for service_ref in &manifest.services {
        let container_path = resolve_manifest_path(&manifest_dir, &service_ref.container_manifest);
        let service_path = resolve_manifest_path(&manifest_dir, &service_ref.service_manifest);
        let (_synced, bundle) = match project_sync_manifest_pair(
            &container_path,
            &service_path,
            None,
            Some(&service_ref.service_name),
        ) {
            Ok(projected) => projected,
            Err(error) if is_app_service_name_mismatch_error(&error) => return Err(error),
            Err(error) => {
                let context = format!(
                    "app service `{}` is not locally admissible; run `iroha soracloud service sync-manifests --app-manifest {}` after manifest edits",
                    service_ref.service_name,
                    manifest_path.display()
                );
                return Err(error.wrap_err(context));
            }
        };
        let container = bundle.container;
        let service = bundle.service;
        let projection = project_app_service(
            &container_path,
            &service_path,
            &manifest_dir,
            &container,
            &service,
        );
        let is_hosted_http = projection.is_hosted_http;
        let is_deterministic = projection.is_deterministic;
        if is_hosted_http {
            hosted_http_service_count += 1;
        }
        if is_deterministic {
            deterministic_service_count += 1;
        }

        services.push(AppLocalServicePlanOutput {
            service_name: projection.service_name,
            container_manifest_path: container_path.to_string_lossy().into_owned(),
            service_manifest_path: service_path.to_string_lossy().into_owned(),
            workspace_dir: projection.workspace_dir,
            workspace_scripts: projection.workspace_scripts,
            execution_plane: projection.execution_plane,
            runtime: projection.runtime,
            route_host: projection.route_host,
            route_path_prefix: projection.route_path_prefix,
            route_visibility: projection.route_visibility,
            replica_count: service.replicas.get(),
            state_binding_count: u32::try_from(service.state_bindings.len())
                .expect("service state binding count fits in u32"),
            lease_volume_count: u32::try_from(service.lease_volumes.len())
                .expect("service lease volume count fits in u32"),
            handler_count: u32::try_from(service.handlers.len())
                .expect("service handler count fits in u32"),
        });

        if let Some(route) = service.route.as_ref() {
            routes.push(AppLocalRoutePlanOutput {
                service_name: service.service_name.to_string(),
                route_kind: if is_hosted_http {
                    "hosted_http_prefix".to_owned()
                } else {
                    "service_prefix".to_owned()
                },
                host: route.host.clone(),
                path: route.path_prefix.clone(),
                handler_name: None,
                handler_class: None,
                certified_response: None,
                mailbox_queue: None,
            });

            for handler in &service.handlers {
                if let Some(handler_path) = handler.route_path.as_deref() {
                    routes.push(AppLocalRoutePlanOutput {
                        service_name: service.service_name.to_string(),
                        route_kind: "handler".to_owned(),
                        host: route.host.clone(),
                        path: join_service_route_path(&route.path_prefix, handler_path),
                        handler_name: Some(handler.handler_name.to_string()),
                        handler_class: Some(format!("{:?}", handler.class)),
                        certified_response: Some(format!("{:?}", handler.certified_response)),
                        mailbox_queue: handler
                            .mailbox
                            .as_ref()
                            .map(|mailbox| mailbox.queue_name.to_string()),
                    });
                }
            }
        }
    }

    let has_mixed_planes = hosted_http_service_count > 0 && deterministic_service_count > 0;
    let mut notes = Vec::new();
    if has_mixed_planes {
        notes.push(
            "mixed app plan includes both hosted HttpService + Inrou and deterministic IVM services"
                .to_owned(),
        );
    }
    if let Some(frontend) = frontend.as_ref()
        && frontend.publish_mode == APP_STATIC_SITE_PUBLISH_MODE_CID_ONLY
    {
        notes.push(
            "frontend is CID-only; Torii root remains unbound and the published build is expected under /sorafs/cid/<cid>"
                .to_owned(),
        );
    }

    Ok(AppLocalPlanOutput {
        app_name: manifest.app_name,
        manifest_path: root.manifest_path,
        public_url: root.public_url,
        hostname: root.hostname,
        has_mixed_planes,
        hosted_http_service_count,
        deterministic_service_count,
        frontend,
        workspace_dir: root.workspace_dir,
        workspace_scripts: root.workspace_scripts,
        services,
        routes,
        notes,
    })
}

/// Arguments for `soracloud service deploy` and `soracloud service upgrade`.
#[derive(clap::Args, Debug)]
pub struct ServiceMutationArgs {
    /// Path to a `SoraContainerManifestV1` JSON document.
    #[arg(long, value_name = "PATH", default_value = DEFAULT_CONTAINER_MANIFEST)]
    container: PathBuf,
    /// Path to a `SoraServiceManifestV1` JSON document.
    #[arg(long, value_name = "PATH", default_value = DEFAULT_SERVICE_MANIFEST)]
    service: PathBuf,
    /// Optional JSON file containing inline config values committed with the mutation.
    #[arg(long, value_name = "PATH")]
    initial_configs: Option<PathBuf>,
    /// Optional JSON file containing inline secret envelopes committed with the mutation.
    #[arg(long, value_name = "PATH")]
    initial_secrets: Option<PathBuf>,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
}

impl ServiceMutationArgs {
    fn run(
        self,
        mode: MutationMode,
        authority: &AccountId,
        key_pair: &KeyPair,
    ) -> Result<ServiceMutationOutput> {
        run_direct_service_mutation(
            DirectServiceMutationInput {
                container: &self.container,
                service: &self.service,
                initial_configs: self.initial_configs.as_deref(),
                initial_secrets: self.initial_secrets.as_deref(),
                torii_url: self.control.torii_url.as_deref(),
                api_token: self.control.api_token.as_deref(),
                timeout_secs: self.control.timeout_secs,
            },
            mode,
            authority,
            key_pair,
        )
    }
}

/// Upgrade uses the same manifest and transport arguments as deploy.
struct DirectServiceMutationInput<'a> {
    container: &'a Path,
    service: &'a Path,
    initial_configs: Option<&'a Path>,
    initial_secrets: Option<&'a Path>,
    torii_url: Option<&'a str>,
    api_token: Option<&'a str>,
    timeout_secs: u64,
}

fn run_direct_service_mutation(
    input: DirectServiceMutationInput<'_>,
    mode: MutationMode,
    authority: &AccountId,
    key_pair: &KeyPair,
) -> Result<ServiceMutationOutput> {
    let plan = build_service_workspace_plan(input.container, input.service)?;
    let bundle = SoraDeploymentBundleV1 {
        schema_version: SORA_DEPLOYMENT_BUNDLE_VERSION_V1,
        container: load_json(input.container)?,
        service: load_json(input.service)?,
    };
    bundle.validate_for_admission()?;
    let mut initial_service_configs = load_initial_service_configs(input.initial_configs)?;
    let initial_service_secrets = load_initial_service_secrets(input.initial_secrets)?;
    let torii_url = require_torii_url(input.torii_url)?.to_owned();
    let published_public_discovery = attach_public_service_discovery_config(
        &bundle,
        &mut initial_service_configs,
        &torii_url,
        input.api_token,
        input.timeout_secs,
        authority,
        key_pair,
    )?;
    let response = run_service_bundle_mutation(
        mode,
        bundle,
        initial_service_configs,
        initial_service_secrets,
        &torii_url,
        input.api_token,
        input.timeout_secs,
        authority,
        key_pair,
    )?;
    Ok(build_direct_service_mutation_output(
        input.container,
        input.service,
        plan,
        mode,
        &torii_url,
        input.api_token.is_some(),
        published_public_discovery,
        response,
    ))
}

/// Arguments for `soracloud service status`.
#[derive(clap::Args, Debug)]
pub struct StatusArgs {
    #[command(flatten)]
    context: ServiceCommandContextArgs,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
}

impl StatusArgs {
    fn run(self) -> Result<StatusOutput> {
        let service_plan = self.context.maybe_plan()?;
        let service_filter = self
            .context
            .resolve_optional("iroha soracloud service status")?;
        let live = self.control.client()?;
        let (endpoint, payload) = fetch_torii_soracloud_status(
            live.torii_url,
            service_filter.as_deref(),
            live.api_token,
            live.timeout_secs,
        )?;
        StatusOutput::from_network(endpoint, payload, service_plan)
    }
}

#[derive(clap::Args, Debug)]
struct ServiceCommandContextArgs {
    /// Service name selected by the command.
    #[arg(long, value_name = "NAME")]
    service_name: Option<String>,
    /// Optional path to the workspace container manifest.
    #[arg(long, value_name = "PATH")]
    container: Option<PathBuf>,
    /// Optional path to the workspace service manifest.
    #[arg(long, value_name = "PATH")]
    service: Option<PathBuf>,
}

impl ServiceCommandContextArgs {
    fn resolve(self, command_label: &str) -> Result<(Option<ServiceLocalPlanOutput>, String)> {
        resolve_service_command_context(
            self.service_name,
            self.container.as_deref(),
            self.service.as_deref(),
            command_label,
        )
    }

    fn maybe_plan(&self) -> Result<Option<ServiceLocalPlanOutput>> {
        maybe_service_local_plan(self.container.as_deref(), self.service.as_deref())
    }

    fn resolve_required(self, command_label: &str) -> Result<String> {
        resolve_required_workspace_service_name(
            self.service_name,
            self.container.as_deref(),
            self.service.as_deref(),
            command_label,
        )
    }

    fn resolve_optional(self, command_label: &str) -> Result<Option<String>> {
        resolve_optional_workspace_service_name(
            self.service_name,
            self.container.as_deref(),
            self.service.as_deref(),
            command_label,
        )
    }
}

#[derive(clap::Args, Debug)]
struct ServicePlanArgs {
    /// Optional path to the workspace container manifest.
    #[arg(long, value_name = "PATH")]
    container: Option<PathBuf>,
    /// Optional path to the workspace service manifest.
    #[arg(long, value_name = "PATH")]
    service: Option<PathBuf>,
}

impl ServicePlanArgs {
    fn load(&self) -> Result<Option<ServiceLocalPlanOutput>> {
        maybe_service_local_plan(self.container.as_deref(), self.service.as_deref())
    }
}

#[derive(clap::Args, Clone, Debug)]
struct LiveControlPlaneArgs {
    /// Torii base URL for authoritative Soracloud control-plane access.
    #[arg(long, value_name = "URL")]
    torii_url: Option<String>,
    /// Optional API token sent as `x-api-token`.
    #[arg(long, value_name = "TOKEN")]
    api_token: Option<String>,
    /// HTTP timeout for live control-plane access.
    #[arg(long, value_name = "SECS", default_value_t = 10)]
    timeout_secs: u64,
}

impl LiveControlPlaneArgs {
    fn client(&self) -> Result<ControlPlane<'_>> {
        Ok(ControlPlane::new(
            require_torii_url(self.torii_url.as_deref())?,
            self.api_token.as_deref(),
            self.timeout_secs,
        ))
    }
}

/// Arguments for `iroha soracloud service config-set`.
#[derive(clap::Args, Debug)]
pub struct ConfigSetArgs {
    #[command(flatten)]
    context: ServiceCommandContextArgs,
    /// Stable service-scoped config name.
    #[arg(long, value_name = "NAME")]
    config_name: String,
    /// Inline JSON value for the config entry.
    #[arg(long, value_name = "JSON")]
    value_json: Option<String>,
    /// Path to a JSON document used as the config value.
    #[arg(long, value_name = "PATH")]
    value_file: Option<PathBuf>,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
}

impl ConfigSetArgs {
    fn run(self, authority: &AccountId, key_pair: &KeyPair) -> Result<norito::json::Value> {
        let (service_plan, service_name) =
            self.context.resolve("iroha soracloud service config-set")?;
        let value_json =
            load_service_config_value(self.value_json.as_deref(), self.value_file.as_deref())?;
        let live = self.control.client()?;
        let request = signed_service_config_set_request(
            &service_name,
            &self.config_name,
            value_json,
            authority,
            key_pair,
        )?;
        let payload = live.post("v1/soracloud/service/config/set", &request)?;
        output_with_service_plan(payload, service_plan)
    }
}

/// Arguments for `iroha soracloud service config-delete`.
#[derive(clap::Args, Debug)]
pub struct ConfigDeleteArgs {
    #[command(flatten)]
    context: ServiceCommandContextArgs,
    /// Stable service-scoped config name.
    #[arg(long, value_name = "NAME")]
    config_name: String,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
}

impl ConfigDeleteArgs {
    fn run(self, authority: &AccountId, key_pair: &KeyPair) -> Result<norito::json::Value> {
        let (service_plan, service_name) = self
            .context
            .resolve("iroha soracloud service config-delete")?;
        let live = self.control.client()?;
        let request = signed_service_config_delete_request(
            &service_name,
            &self.config_name,
            authority,
            key_pair,
        )?;
        let payload = live.post("v1/soracloud/service/config/delete", &request)?;
        output_with_service_plan(payload, service_plan)
    }
}

/// Arguments for `soracloud service config-status`.
#[derive(clap::Args, Debug)]
pub struct ConfigStatusArgs {
    #[command(flatten)]
    context: ServiceCommandContextArgs,
    /// Optional config name filter.
    #[arg(long, value_name = "NAME")]
    config_name: Option<String>,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
}

impl ConfigStatusArgs {
    fn run(self) -> Result<norito::json::Value> {
        let (service_plan, service_name) = self
            .context
            .resolve("iroha soracloud service config-status")?;
        let live = self.control.client()?;
        let (_, payload) = fetch_torii_soracloud_service_config_status(
            live.torii_url,
            &service_name,
            self.config_name.as_deref(),
            live.api_token,
            live.timeout_secs,
        )?;
        output_with_service_plan(payload, service_plan)
    }
}

/// Arguments for `iroha soracloud service secret-set`.
#[derive(clap::Args, Debug)]
pub struct SecretSetArgs {
    #[command(flatten)]
    context: ServiceCommandContextArgs,
    /// Stable service-scoped secret name.
    #[arg(long, value_name = "NAME")]
    secret_name: String,
    /// Path to a `SecretEnvelopeV1` JSON document.
    #[arg(long, value_name = "PATH")]
    secret_file: PathBuf,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
}

impl SecretSetArgs {
    fn run(self, authority: &AccountId, key_pair: &KeyPair) -> Result<norito::json::Value> {
        let (service_plan, service_name) =
            self.context.resolve("iroha soracloud service secret-set")?;
        let secret: SecretEnvelopeV1 = load_json(&self.secret_file)?;
        secret.validate().wrap_err("invalid secret envelope")?;
        let live = self.control.client()?;
        let request = signed_service_secret_set_request(
            &service_name,
            &self.secret_name,
            secret,
            authority,
            key_pair,
        )?;
        let payload = live.post("v1/soracloud/service/secret/set", &request)?;
        output_with_service_plan(payload, service_plan)
    }
}

/// Arguments for `iroha soracloud service secret-delete`.
#[derive(clap::Args, Debug)]
pub struct SecretDeleteArgs {
    #[command(flatten)]
    context: ServiceCommandContextArgs,
    /// Stable service-scoped secret name.
    #[arg(long, value_name = "NAME")]
    secret_name: String,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
}

impl SecretDeleteArgs {
    fn run(self, authority: &AccountId, key_pair: &KeyPair) -> Result<norito::json::Value> {
        let (service_plan, service_name) = self
            .context
            .resolve("iroha soracloud service secret-delete")?;
        let live = self.control.client()?;
        let request = signed_service_secret_delete_request(
            &service_name,
            &self.secret_name,
            authority,
            key_pair,
        )?;
        let payload = live.post("v1/soracloud/service/secret/delete", &request)?;
        output_with_service_plan(payload, service_plan)
    }
}

/// Arguments for `soracloud service secret-status`.
#[derive(clap::Args, Debug)]
pub struct SecretStatusArgs {
    #[command(flatten)]
    context: ServiceCommandContextArgs,
    /// Optional secret name filter.
    #[arg(long, value_name = "NAME")]
    secret_name: Option<String>,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
}

impl SecretStatusArgs {
    fn run(self) -> Result<norito::json::Value> {
        let (service_plan, service_name) = self
            .context
            .resolve("iroha soracloud service secret-status")?;
        let live = self.control.client()?;
        let (_, payload) = fetch_torii_soracloud_service_secret_status(
            live.torii_url,
            &service_name,
            self.secret_name.as_deref(),
            live.api_token,
            live.timeout_secs,
        )?;
        output_with_service_plan(payload, service_plan)
    }
}

/// Arguments for `soracloud service rollback`.
#[derive(clap::Args, Debug)]
pub struct RollbackArgs {
    #[command(flatten)]
    context: ServiceCommandContextArgs,
    /// Optional target version. When omitted, rolls back to the previous version.
    #[arg(long, value_name = "VERSION")]
    target_version: Option<String>,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
}

impl RollbackArgs {
    fn run(self, authority: &AccountId, key_pair: &KeyPair) -> Result<norito::json::Value> {
        let (service_plan, service_name) =
            self.context.resolve("iroha soracloud service rollback")?;
        let live = self.control.client()?;
        let request = signed_rollback_request(
            &service_name,
            self.target_version.as_deref(),
            Some(authority),
            key_pair,
        )?;
        let payload = live.post("v1/soracloud/rollback", &request)?;
        let (_, status_payload) = fetch_torii_soracloud_status(
            live.torii_url,
            Some(&service_name),
            live.api_token,
            live.timeout_secs,
        )?;
        let mut output =
            build_service_mutation_output(payload, &status_payload, &service_name, "Rollback")?;
        attach_service_plan_to_output(&mut output, service_plan)?;
        Ok(output)
    }
}

/// Arguments for `soracloud service rollout`.
#[derive(clap::Args, Debug)]
pub struct RolloutArgs {
    #[command(flatten)]
    context: ServiceCommandContextArgs,
    /// Rollout handle emitted by `upgrade` output (`rollout_handle`).
    #[arg(long, value_name = "HANDLE")]
    rollout_handle: String,
    /// Health signal for this rollout step.
    #[arg(long, value_enum, default_value_t = RolloutHealth::Healthy)]
    health: RolloutHealth,
    /// Optional target traffic percentage for healthy promotions.
    #[arg(long, value_name = "PERCENT")]
    promote_to_percent: Option<u8>,
    /// Governance transaction hash linked to this rollout action.
    #[arg(long, value_name = "HASH")]
    governance_tx_hash: Hash,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
}

impl RolloutArgs {
    fn run(self, authority: &AccountId, key_pair: &KeyPair) -> Result<norito::json::Value> {
        let (service_plan, service_name) =
            self.context.resolve("iroha soracloud service rollout")?;
        let live = self.control.client()?;
        let request = signed_rollout_request(
            &service_name,
            &self.rollout_handle,
            self.health.is_healthy(),
            self.promote_to_percent,
            self.governance_tx_hash,
            Some(authority),
            key_pair,
        )?;
        let payload = live.post("v1/soracloud/rollout", &request)?;
        let (_, status_payload) = fetch_torii_soracloud_status(
            live.torii_url,
            Some(&service_name),
            live.api_token,
            live.timeout_secs,
        )?;
        let mut output =
            build_service_mutation_output(payload, &status_payload, &service_name, "Rollout")?;
        attach_service_plan_to_output(&mut output, service_plan)?;
        Ok(output)
    }
}

/// Arguments for `iroha soracloud agent deploy`.
#[derive(clap::Args, Debug)]
pub struct AgentDeployArgs {
    /// Path to an `AgentApartmentManifestV1` JSON document.
    #[arg(long, value_name = "PATH", default_value = DEFAULT_AGENT_APARTMENT_MANIFEST)]
    manifest: PathBuf,
    /// Lease length, measured in deterministic control-plane sequence ticks.
    #[arg(long, value_name = "TICKS", default_value_t = 120)]
    lease_ticks: u64,
    /// Initial autonomy execution budget units.
    #[arg(long, value_name = "UNITS", default_value_t = AGENT_AUTONOMY_DEFAULT_BUDGET_UNITS)]
    autonomy_budget_units: u64,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
}

impl AgentDeployArgs {
    fn run(self, key_pair: &KeyPair) -> Result<norito::json::Value> {
        ensure_positive_args(&[
            PositiveArg::U64("--lease-ticks", self.lease_ticks),
            PositiveArg::U64("--autonomy-budget-units", self.autonomy_budget_units),
        ])?;
        let manifest: AgentApartmentManifestV1 = load_json(&self.manifest)?;
        manifest.validate()?;
        let apartment_name = manifest.apartment_name.to_string();

        let live = self.control.client()?;
        let request = signed_agent_deploy_request(
            AgentDeployPayload {
                manifest,
                lease_ticks: self.lease_ticks,
                autonomy_budget_units: Some(self.autonomy_budget_units),
            },
            key_pair,
        )?;
        let payload = live.post("v1/soracloud/agent/deploy", &request)?;
        fetch_and_build_agent_mutation_output(
            payload,
            live.torii_url,
            &apartment_name,
            live.api_token,
            live.timeout_secs,
            "Deploy",
        )
    }
}

/// Arguments for `iroha soracloud agent lease-renew`.
#[derive(clap::Args, Debug)]
pub struct AgentLeaseRenewArgs {
    /// Apartment name to renew.
    #[arg(long, value_name = "NAME")]
    apartment_name: String,
    /// Lease extension ticks.
    #[arg(long, value_name = "TICKS", default_value_t = 120)]
    lease_ticks: u64,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
}

impl AgentLeaseRenewArgs {
    fn run(self, key_pair: &KeyPair) -> Result<norito::json::Value> {
        if self.lease_ticks == 0 {
            return Err(eyre!("--lease-ticks must be greater than zero"));
        }

        let live = self.control.client()?;
        let request = signed_agent_lease_renew_request(
            AgentLeaseRenewPayload {
                apartment_name: self.apartment_name.clone(),
                lease_ticks: self.lease_ticks,
            },
            key_pair,
        )?;
        let payload = live.post("v1/soracloud/agent/lease/renew", &request)?;
        fetch_and_build_agent_mutation_output(
            payload,
            live.torii_url,
            &self.apartment_name,
            live.api_token,
            live.timeout_secs,
            "LeaseRenew",
        )
    }
}

/// Arguments for `iroha soracloud agent restart`.
#[derive(clap::Args, Debug)]
pub struct AgentRestartArgs {
    /// Apartment name to restart.
    #[arg(long, value_name = "NAME")]
    apartment_name: String,
    /// Human-readable reason captured in scheduler events.
    #[arg(long, value_name = "TEXT")]
    reason: String,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
}

impl AgentRestartArgs {
    fn run(self, key_pair: &KeyPair) -> Result<norito::json::Value> {
        let live = self.control.client()?;
        let request = signed_agent_restart_request(
            AgentRestartPayload {
                apartment_name: self.apartment_name.clone(),
                reason: self.reason,
            },
            key_pair,
        )?;
        let payload = live.post("v1/soracloud/agent/restart", &request)?;
        fetch_and_build_agent_mutation_output(
            payload,
            live.torii_url,
            &self.apartment_name,
            live.api_token,
            live.timeout_secs,
            "Restart",
        )
    }
}

/// Arguments for `iroha soracloud agent status`.
#[derive(clap::Args, Debug)]
pub struct AgentStatusArgs {
    /// Optional apartment name filter.
    #[arg(long, value_name = "NAME")]
    apartment_name: Option<String>,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
}

impl AgentStatusArgs {
    fn run(self) -> Result<norito::json::Value> {
        let live = self.control.client()?;
        let (_, payload) = fetch_torii_soracloud_agent_status(
            live.torii_url,
            self.apartment_name.as_deref(),
            live.api_token,
            live.timeout_secs,
        )?;
        Ok(payload)
    }
}

/// Arguments for `iroha soracloud agent wallet-spend`.
#[derive(clap::Args, Debug)]
pub struct AgentWalletSpendArgs {
    /// Apartment name issuing the spend request.
    #[arg(long, value_name = "NAME")]
    apartment_name: String,
    /// Asset definition identifier (canonical unprefixed Base58 address).
    #[arg(long, value_name = "ASSET")]
    asset_definition: String,
    /// Exact, positive spend amount.
    #[arg(long, value_name = "QUANTITY", value_parser = parse_positive_quantity)]
    amount: Quantity,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
}

impl AgentWalletSpendArgs {
    fn run(self, key_pair: &KeyPair) -> Result<norito::json::Value> {
        let live = self.control.client()?;
        let request = signed_agent_wallet_spend_request(
            AgentWalletSpendPayload {
                apartment_name: self.apartment_name.clone(),
                asset_definition: self.asset_definition,
                amount: self.amount,
            },
            key_pair,
        )?;
        let payload = live.post("v1/soracloud/agent/wallet/spend", &request)?;
        let (_, status_payload) = fetch_torii_soracloud_agent_status(
            live.torii_url,
            Some(&self.apartment_name),
            live.api_token,
            live.timeout_secs,
        )?;
        build_wallet_spend_output(payload, &status_payload, &self.apartment_name)
    }
}

/// Arguments for `iroha soracloud agent wallet-approve`.
#[derive(clap::Args, Debug)]
pub struct AgentWalletApproveArgs {
    /// Apartment name owning the request.
    #[arg(long, value_name = "NAME")]
    apartment_name: String,
    /// Wallet request identifier emitted by `agent wallet-spend`.
    #[arg(long, value_name = "REQUEST")]
    request_id: String,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
}

impl AgentWalletApproveArgs {
    fn run(self, key_pair: &KeyPair) -> Result<norito::json::Value> {
        let live = self.control.client()?;
        let request = signed_agent_wallet_approve_request(
            AgentWalletApprovePayload {
                apartment_name: self.apartment_name.clone(),
                request_id: self.request_id,
            },
            key_pair,
        )?;
        let payload = live.post("v1/soracloud/agent/wallet/approve", &request)?;
        fetch_and_build_agent_mutation_output(
            payload,
            live.torii_url,
            &self.apartment_name,
            live.api_token,
            live.timeout_secs,
            "WalletSpendApproved",
        )
    }
}

/// Arguments for `iroha soracloud agent policy-revoke`.
#[derive(clap::Args, Debug)]
pub struct AgentPolicyRevokeArgs {
    /// Apartment name whose policy should be updated.
    #[arg(long, value_name = "NAME")]
    apartment_name: String,
    /// Capability identifier to revoke (for example `wallet.sign`).
    #[arg(long, value_name = "CAPABILITY")]
    capability: String,
    /// Optional reason included in audit events.
    #[arg(long, value_name = "TEXT")]
    reason: Option<String>,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
}

impl AgentPolicyRevokeArgs {
    fn run(self, key_pair: &KeyPair) -> Result<norito::json::Value> {
        let live = self.control.client()?;
        let request = signed_agent_policy_revoke_request(
            AgentPolicyRevokePayload {
                apartment_name: self.apartment_name.clone(),
                capability: self.capability,
                reason: self.reason,
            },
            key_pair,
        )?;
        let payload = live.post("v1/soracloud/agent/policy/revoke", &request)?;
        fetch_and_build_agent_mutation_output(
            payload,
            live.torii_url,
            &self.apartment_name,
            live.api_token,
            live.timeout_secs,
            "PolicyRevoked",
        )
    }
}

/// Arguments for `iroha soracloud agent message-send`.
#[derive(clap::Args, Debug)]
pub struct AgentMessageSendArgs {
    /// Sender apartment name.
    #[arg(long, value_name = "NAME")]
    from_apartment: String,
    /// Recipient apartment name.
    #[arg(long, value_name = "NAME")]
    to_apartment: String,
    /// Logical mailbox channel.
    #[arg(long, value_name = "CHANNEL", default_value = "default")]
    channel: String,
    /// Message payload (UTF-8 text).
    #[arg(long, value_name = "TEXT")]
    payload: String,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
}

impl AgentMessageSendArgs {
    fn run(self, key_pair: &KeyPair) -> Result<norito::json::Value> {
        let live = self.control.client()?;
        let request = signed_agent_message_send_request(
            AgentMessageSendPayload {
                from_apartment: self.from_apartment.clone(),
                to_apartment: self.to_apartment.clone(),
                channel: self.channel.clone(),
                payload: self.payload.clone(),
            },
            key_pair,
        )?;
        let payload = live.post("v1/soracloud/agent/message/send", &request)?;
        let (_, mailbox_status_payload) = fetch_torii_soracloud_agent_mailbox_status(
            live.torii_url,
            &self.to_apartment,
            live.api_token,
            live.timeout_secs,
        )?;
        build_message_send_output(
            payload,
            &mailbox_status_payload,
            &self.from_apartment,
            &self.channel,
            &self.payload,
        )
    }
}

/// Arguments for `iroha soracloud agent message-ack`.
#[derive(clap::Args, Debug)]
pub struct AgentMessageAckArgs {
    /// Apartment name consuming the message.
    #[arg(long, value_name = "NAME")]
    apartment_name: String,
    /// Message identifier emitted by `agent message-send`.
    #[arg(long, value_name = "MESSAGE")]
    message_id: String,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
}

impl AgentMessageAckArgs {
    fn run(self, key_pair: &KeyPair) -> Result<norito::json::Value> {
        let live = self.control.client()?;
        let request = signed_agent_message_ack_request(
            AgentMessageAckPayload {
                apartment_name: self.apartment_name.clone(),
                message_id: self.message_id.clone(),
            },
            key_pair,
        )?;
        let payload = live.post("v1/soracloud/agent/message/ack", &request)?;
        let (_, mailbox_status_payload) = fetch_torii_soracloud_agent_mailbox_status(
            live.torii_url,
            &self.apartment_name,
            live.api_token,
            live.timeout_secs,
        )?;
        build_message_ack_output(payload, &mailbox_status_payload, &self.message_id)
    }
}

/// Arguments for `iroha soracloud agent mailbox-status`.
#[derive(clap::Args, Debug)]
pub struct AgentMailboxStatusArgs {
    /// Apartment name to inspect.
    #[arg(long, value_name = "NAME")]
    apartment_name: String,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
}

impl AgentMailboxStatusArgs {
    fn run(self) -> Result<norito::json::Value> {
        let live = self.control.client()?;
        let (_, payload) = fetch_torii_soracloud_agent_mailbox_status(
            live.torii_url,
            &self.apartment_name,
            live.api_token,
            live.timeout_secs,
        )?;
        Ok(payload)
    }
}

/// Arguments for `iroha soracloud agent artifact-allow`.
#[derive(clap::Args, Debug)]
pub struct AgentArtifactAllowArgs {
    /// Apartment name whose allowlist should be updated.
    #[arg(long, value_name = "NAME")]
    apartment_name: String,
    /// Artifact hash identifier.
    #[arg(long, value_name = "HASH")]
    artifact_hash: String,
    /// Optional provenance hash required for this artifact.
    #[arg(long, value_name = "HASH")]
    provenance_hash: Option<String>,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
}

impl AgentArtifactAllowArgs {
    fn run(self, key_pair: &KeyPair) -> Result<norito::json::Value> {
        let live = self.control.client()?;
        let request = signed_agent_artifact_allow_request(
            AgentArtifactAllowPayload {
                apartment_name: self.apartment_name.clone(),
                artifact_hash: self.artifact_hash,
                provenance_hash: self.provenance_hash,
            },
            key_pair,
        )?;
        let payload = live.post("v1/soracloud/agent/autonomy/allow", &request)?;
        fetch_and_build_agent_mutation_output(
            payload,
            live.torii_url,
            &self.apartment_name,
            live.api_token,
            live.timeout_secs,
            "ArtifactAllowed",
        )
    }
}

/// Arguments for `iroha soracloud agent autonomy-run`.
#[derive(clap::Args, Debug)]
pub struct AgentAutonomyRunArgs {
    /// Apartment name requesting autonomous execution.
    #[arg(long, value_name = "NAME")]
    apartment_name: String,
    /// Artifact hash identifier.
    #[arg(long, value_name = "HASH")]
    artifact_hash: String,
    /// Optional provenance hash for this run request.
    #[arg(long, value_name = "HASH")]
    provenance_hash: Option<String>,
    /// Budget units requested for this run.
    #[arg(long, value_name = "UNITS")]
    budget_units: u64,
    /// Human-readable run label.
    #[arg(long, value_name = "LABEL")]
    run_label: String,
    /// Optional canonical JSON body to forward to the generated HF `/infer` handler.
    #[arg(long, value_name = "JSON", conflicts_with = "workflow_input_json_file")]
    workflow_input_json: Option<String>,
    /// Optional path to a JSON file forwarded to the generated HF `/infer` handler.
    #[arg(long, value_name = "PATH", conflicts_with = "workflow_input_json")]
    workflow_input_json_file: Option<PathBuf>,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
}

impl AgentAutonomyRunArgs {
    fn run(self, key_pair: &KeyPair) -> Result<norito::json::Value> {
        if self.budget_units == 0 {
            return Err(eyre!("--budget-units must be greater than zero"));
        }

        let live = self.control.client()?;
        let apartment_name = self.apartment_name.clone();
        let artifact_hash = self.artifact_hash.clone();
        let provenance_hash = self.provenance_hash.clone();
        let run_label = self.run_label.clone();
        let workflow_input_json = match (
            self.workflow_input_json.as_deref(),
            self.workflow_input_json_file.as_deref(),
        ) {
            (Some(raw), None) => Some(raw.to_owned()),
            (None, Some(path)) => Some(fs::read_to_string(path).wrap_err_with(|| {
                format!(
                    "failed to read workflow input JSON from `{}`",
                    path.display()
                )
            })?),
            (None, None) => None,
            (Some(_), Some(_)) => unreachable!("clap enforces workflow input exclusivity"),
        };
        let request = signed_agent_autonomy_run_request(
            AgentAutonomyRunPayload {
                apartment_name: self.apartment_name,
                artifact_hash: self.artifact_hash,
                provenance_hash: self.provenance_hash,
                budget_units: self.budget_units,
                run_label: self.run_label,
                workflow_input_json,
            },
            key_pair,
        )?;
        let initial_payload = live.post("v1/soracloud/agent/autonomy/run", &request)?;
        let (_, status_after_approval) = fetch_torii_soracloud_agent_autonomy_status(
            live.torii_url,
            &apartment_name,
            live.api_token,
            live.timeout_secs,
        )?;
        let run_id = find_agent_autonomy_run_id(
            &status_after_approval,
            &artifact_hash,
            provenance_hash.as_deref(),
            &run_label,
        )?;
        let finalize_request = AgentAutonomyFinalizeRequest {
            apartment_name: apartment_name.clone(),
            run_id: run_id.clone(),
        };
        let finalize_payload = live.post(
            "v1/soracloud/agent/autonomy/run/finalize",
            &finalize_request,
        )?;
        let (_, mut final_status) = fetch_torii_soracloud_agent_autonomy_status(
            live.torii_url,
            &apartment_name,
            live.api_token,
            live.timeout_secs,
        )?;
        if let Some(root) = final_status.as_object_mut() {
            root.insert("run_id".to_owned(), json::Value::String(run_id));
            if let Some(value) = extract_json_field(&initial_payload, "submitted_tx_hash")? {
                root.insert("approval_submitted_tx_hash".to_owned(), value);
            }
            if let Some(value) = extract_json_field(&finalize_payload, "submitted_tx_hash")? {
                root.insert("finalize_submitted_tx_hash".to_owned(), value);
            }
            root.insert(
                "submission_mode".to_owned(),
                json::Value::String("client_signed".to_owned()),
            );
        }
        Ok(final_status)
    }
}

/// Arguments for `iroha soracloud agent autonomy-status`.
#[derive(clap::Args, Debug)]
pub struct AgentAutonomyStatusArgs {
    /// Apartment name to inspect.
    #[arg(long, value_name = "NAME")]
    apartment_name: String,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
}

impl AgentAutonomyStatusArgs {
    fn run(self) -> Result<norito::json::Value> {
        let live = self.control.client()?;
        let (_, payload) = fetch_torii_soracloud_agent_autonomy_status(
            live.torii_url,
            &self.apartment_name,
            live.api_token,
            live.timeout_secs,
        )?;
        Ok(payload)
    }
}

/// Arguments for `iroha soracloud model training-job-start`.
#[derive(clap::Args, Debug)]
pub struct TrainingJobStartArgs {
    #[command(flatten)]
    context: ServiceCommandContextArgs,
    /// Model name for the training job.
    #[arg(long, value_name = "NAME")]
    model_name: String,
    /// Deterministic training job identifier.
    #[arg(long, value_name = "ID")]
    job_id: String,
    /// Worker-group size for the distributed training run.
    #[arg(long, value_name = "COUNT", default_value_t = 1)]
    worker_group_size: u16,
    /// Target number of steps to complete the training job.
    #[arg(long, value_name = "STEPS")]
    target_steps: u32,
    /// Step cadence for checkpoint creation.
    #[arg(long, value_name = "STEPS")]
    checkpoint_interval_steps: u32,
    /// Maximum allowed retries for the training job.
    #[arg(long, value_name = "COUNT", default_value_t = 3)]
    max_retries: u8,
    /// Compute units charged per step.
    #[arg(long, value_name = "UNITS")]
    step_compute_units: u64,
    /// Total compute budget units for the training job.
    #[arg(long, value_name = "UNITS")]
    compute_budget_units: u64,
    /// Total storage budget bytes for checkpoints.
    #[arg(long, value_name = "BYTES")]
    storage_budget_bytes: u64,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
}

impl TrainingJobStartArgs {
    fn run(self, _authority: &AccountId, key_pair: &KeyPair) -> Result<norito::json::Value> {
        let service_plan = self.context.maybe_plan()?;
        ensure_positive_args(&[
            PositiveArg::U16("--worker-group-size", self.worker_group_size),
            PositiveArg::U32("--target-steps", self.target_steps),
            PositiveArg::U32(
                "--checkpoint-interval-steps",
                self.checkpoint_interval_steps,
            ),
            PositiveArg::U64("--step-compute-units", self.step_compute_units),
            PositiveArg::U64("--compute-budget-units", self.compute_budget_units),
            PositiveArg::U64("--storage-budget-bytes", self.storage_budget_bytes),
        ])?;
        let service_name = self
            .context
            .resolve_required("iroha soracloud model training-job-start")?;
        let live = self.control.client()?;
        let request = signed_training_job_start_request(
            TrainingJobStartPayload {
                service_name,
                model_name: self.model_name,
                job_id: self.job_id,
                worker_group_size: self.worker_group_size,
                target_steps: self.target_steps,
                checkpoint_interval_steps: self.checkpoint_interval_steps,
                max_retries: self.max_retries,
                step_compute_units: self.step_compute_units,
                compute_budget_units: self.compute_budget_units,
                storage_budget_bytes: self.storage_budget_bytes,
            },
            key_pair,
        )?;
        let payload = live.post("v1/soracloud/training/job/start", &request)?;
        output_with_service_plan(payload, service_plan)
    }
}

/// Arguments for `iroha soracloud model training-job-checkpoint`.
#[derive(clap::Args, Debug)]
pub struct TrainingJobCheckpointArgs {
    #[command(flatten)]
    context: ServiceCommandContextArgs,
    /// Training job identifier.
    #[arg(long, value_name = "ID")]
    job_id: String,
    /// Completed step represented by this checkpoint.
    #[arg(long, value_name = "STEP")]
    completed_step: u32,
    /// Checkpoint payload size in bytes.
    #[arg(long, value_name = "BYTES")]
    checkpoint_size_bytes: u64,
    /// Hash of metrics/telemetry emitted for this checkpoint.
    #[arg(long, value_name = "HASH")]
    metrics_hash: Hash,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
}

impl TrainingJobCheckpointArgs {
    fn run(self, key_pair: &KeyPair) -> Result<norito::json::Value> {
        let service_plan = self.context.maybe_plan()?;
        ensure_positive_args(&[
            PositiveArg::U32("--completed-step", self.completed_step),
            PositiveArg::U64("--checkpoint-size-bytes", self.checkpoint_size_bytes),
        ])?;
        let service_name = self
            .context
            .resolve_required("iroha soracloud model training-job-checkpoint")?;
        let live = self.control.client()?;
        let request = signed_training_job_checkpoint_request(
            TrainingJobCheckpointPayload {
                service_name,
                job_id: self.job_id,
                completed_step: self.completed_step,
                checkpoint_size_bytes: self.checkpoint_size_bytes,
                metrics_hash: self.metrics_hash,
            },
            key_pair,
        )?;
        let payload = live.post("v1/soracloud/training/job/checkpoint", &request)?;
        output_with_service_plan(payload, service_plan)
    }
}

/// Arguments for `iroha soracloud model training-job-retry`.
#[derive(clap::Args, Debug)]
pub struct TrainingJobRetryArgs {
    #[command(flatten)]
    context: ServiceCommandContextArgs,
    /// Training job identifier.
    #[arg(long, value_name = "ID")]
    job_id: String,
    /// Human-readable retry reason recorded in audit logs.
    #[arg(long, value_name = "TEXT")]
    reason: String,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
}

impl TrainingJobRetryArgs {
    fn run(self, key_pair: &KeyPair) -> Result<norito::json::Value> {
        let (service_plan, service_name) = self
            .context
            .resolve("iroha soracloud model training-job-retry")?;
        let live = self.control.client()?;
        let request = signed_training_job_retry_request(
            TrainingJobRetryPayload {
                service_name,
                job_id: self.job_id,
                reason: self.reason,
            },
            key_pair,
        )?;
        let payload = live.post("v1/soracloud/training/job/retry", &request)?;
        output_with_service_plan(payload, service_plan)
    }
}

/// Arguments for `iroha soracloud model training-job-status`.
#[derive(clap::Args, Debug)]
pub struct TrainingJobStatusArgs {
    #[command(flatten)]
    context: ServiceCommandContextArgs,
    /// Training job identifier.
    #[arg(long, value_name = "ID")]
    job_id: String,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
}

impl TrainingJobStatusArgs {
    fn run(self) -> Result<norito::json::Value> {
        let (service_plan, service_name) = self
            .context
            .resolve("iroha soracloud model training-job-status")?;
        let live = self.control.client()?;
        let (_, payload) = fetch_torii_soracloud_training_job_status(
            live.torii_url,
            &service_name,
            &self.job_id,
            live.api_token,
            live.timeout_secs,
        )?;
        output_with_service_plan(payload, service_plan)
    }
}

/// Arguments for `iroha soracloud model artifact-register`.
#[derive(clap::Args, Debug)]
pub struct ModelArtifactRegisterArgs {
    #[command(flatten)]
    context: ServiceCommandContextArgs,
    /// Model name.
    #[arg(long, value_name = "NAME")]
    model_name: String,
    /// Training job identifier backing this artifact registration.
    #[arg(long, value_name = "ID")]
    training_job_id: String,
    /// Weight artifact hash.
    #[arg(long, value_name = "HASH")]
    weight_artifact_hash: Hash,
    /// Dataset reference identifier.
    #[arg(long, value_name = "REF")]
    dataset_ref: String,
    /// Hash of training config used for the run.
    #[arg(long, value_name = "HASH")]
    training_config_hash: Hash,
    /// Reproducibility metadata hash.
    #[arg(long, value_name = "HASH")]
    reproducibility_hash: Hash,
    /// Provenance attestation hash.
    #[arg(long, value_name = "HASH")]
    provenance_attestation_hash: Hash,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
}

impl ModelArtifactRegisterArgs {
    fn run(self, key_pair: &KeyPair) -> Result<norito::json::Value> {
        let (service_plan, service_name) = self
            .context
            .resolve("iroha soracloud model artifact-register")?;
        let live = self.control.client()?;
        let request = signed_model_artifact_register_request(
            ModelArtifactRegisterPayload {
                service_name,
                model_name: self.model_name,
                training_job_id: self.training_job_id,
                weight_artifact_hash: self.weight_artifact_hash,
                dataset_ref: self.dataset_ref,
                training_config_hash: self.training_config_hash,
                reproducibility_hash: self.reproducibility_hash,
                provenance_attestation_hash: self.provenance_attestation_hash,
            },
            key_pair,
        )?;
        let payload = live.post("v1/soracloud/model/artifact/register", &request)?;
        output_with_service_plan(payload, service_plan)
    }
}

/// Arguments for `iroha soracloud model artifact-status`.
#[derive(clap::Args, Debug)]
pub struct ModelArtifactStatusArgs {
    #[command(flatten)]
    context: ServiceCommandContextArgs,
    /// Training job identifier associated with the artifact.
    #[arg(long, value_name = "ID")]
    training_job_id: String,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
}

impl ModelArtifactStatusArgs {
    fn run(self) -> Result<norito::json::Value> {
        let (service_plan, service_name) = self
            .context
            .resolve("iroha soracloud model artifact-status")?;
        let live = self.control.client()?;
        let (_, payload) = fetch_torii_soracloud_model_artifact_status(
            live.torii_url,
            &service_name,
            &self.training_job_id,
            live.api_token,
            live.timeout_secs,
        )?;
        output_with_service_plan(payload, service_plan)
    }
}

/// Arguments for `iroha soracloud model weight-register`.
#[derive(clap::Args, Debug)]
pub struct ModelWeightRegisterArgs {
    #[command(flatten)]
    context: ServiceCommandContextArgs,
    /// Model name.
    #[arg(long, value_name = "NAME")]
    model_name: String,
    /// New weight version identifier.
    #[arg(long, value_name = "VERSION")]
    weight_version: String,
    /// Training job identifier backing this weight version.
    #[arg(long, value_name = "ID")]
    training_job_id: String,
    /// Optional lineage parent version.
    #[arg(long, value_name = "VERSION")]
    parent_version: Option<String>,
    /// Weight artifact hash.
    #[arg(long, value_name = "HASH")]
    weight_artifact_hash: Hash,
    /// Dataset reference identifier.
    #[arg(long, value_name = "REF")]
    dataset_ref: String,
    /// Hash of training config used for the run.
    #[arg(long, value_name = "HASH")]
    training_config_hash: Hash,
    /// Reproducibility metadata hash.
    #[arg(long, value_name = "HASH")]
    reproducibility_hash: Hash,
    /// Provenance attestation hash.
    #[arg(long, value_name = "HASH")]
    provenance_attestation_hash: Hash,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
}

impl ModelWeightRegisterArgs {
    fn run(self, _authority: &AccountId, key_pair: &KeyPair) -> Result<norito::json::Value> {
        let (service_plan, service_name) = self
            .context
            .resolve("iroha soracloud model weight-register")?;
        let live = self.control.client()?;
        let request = signed_model_weight_register_request(
            ModelWeightRegisterPayload {
                service_name,
                model_name: self.model_name,
                weight_version: self.weight_version,
                training_job_id: self.training_job_id,
                parent_version: self.parent_version,
                weight_artifact_hash: self.weight_artifact_hash,
                dataset_ref: self.dataset_ref,
                training_config_hash: self.training_config_hash,
                reproducibility_hash: self.reproducibility_hash,
                provenance_attestation_hash: self.provenance_attestation_hash,
            },
            key_pair,
        )?;
        let payload = live.post("v1/soracloud/model/weight/register", &request)?;
        output_with_service_plan(payload, service_plan)
    }
}

/// Arguments for `iroha soracloud model weight-promote`.
#[derive(clap::Args, Debug)]
pub struct ModelWeightPromoteArgs {
    #[command(flatten)]
    context: ServiceCommandContextArgs,
    /// Model name.
    #[arg(long, value_name = "NAME")]
    model_name: String,
    /// Weight version to promote.
    #[arg(long, value_name = "VERSION")]
    weight_version: String,
    /// Gate approval flag.
    #[arg(long)]
    gate_approved: bool,
    /// Hash of gate report/evidence for this promotion decision.
    #[arg(long, value_name = "HASH")]
    gate_report_hash: Hash,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
}

impl ModelWeightPromoteArgs {
    fn run(self, key_pair: &KeyPair) -> Result<norito::json::Value> {
        let (service_plan, service_name) = self
            .context
            .resolve("iroha soracloud model weight-promote")?;
        let live = self.control.client()?;
        let request = signed_model_weight_promote_request(
            ModelWeightPromotePayload {
                service_name,
                model_name: self.model_name,
                weight_version: self.weight_version,
                gate_approved: self.gate_approved,
                gate_report_hash: self.gate_report_hash,
            },
            key_pair,
        )?;
        let payload = live.post("v1/soracloud/model/weight/promote", &request)?;
        output_with_service_plan(payload, service_plan)
    }
}

/// Arguments for `iroha soracloud model weight-rollback`.
#[derive(clap::Args, Debug)]
pub struct ModelWeightRollbackArgs {
    #[command(flatten)]
    context: ServiceCommandContextArgs,
    /// Model name.
    #[arg(long, value_name = "NAME")]
    model_name: String,
    /// Target version to roll back to.
    #[arg(long, value_name = "VERSION")]
    target_version: String,
    /// Human-readable rollback reason.
    #[arg(long, value_name = "TEXT")]
    reason: String,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
}

impl ModelWeightRollbackArgs {
    fn run(self, key_pair: &KeyPair) -> Result<norito::json::Value> {
        let (service_plan, service_name) = self
            .context
            .resolve("iroha soracloud model weight-rollback")?;
        let live = self.control.client()?;
        let request = signed_model_weight_rollback_request(
            ModelWeightRollbackPayload {
                service_name,
                model_name: self.model_name,
                target_version: self.target_version,
                reason: self.reason,
            },
            key_pair,
        )?;
        let payload = live.post("v1/soracloud/model/weight/rollback", &request)?;
        output_with_service_plan(payload, service_plan)
    }
}

/// Arguments for `iroha soracloud model weight-status`.
#[derive(clap::Args, Debug)]
pub struct ModelWeightStatusArgs {
    #[command(flatten)]
    context: ServiceCommandContextArgs,
    /// Model name.
    #[arg(long, value_name = "NAME")]
    model_name: String,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
}

impl ModelWeightStatusArgs {
    fn run(self) -> Result<norito::json::Value> {
        let (service_plan, service_name) = self
            .context
            .resolve("iroha soracloud model weight-status")?;
        let live = self.control.client()?;
        let (_, payload) = fetch_torii_soracloud_model_weight_status(
            live.torii_url,
            &service_name,
            &self.model_name,
            live.api_token,
            live.timeout_secs,
        )?;
        output_with_service_plan(payload, service_plan)
    }
}

/// Arguments for `iroha soracloud model upload-encryption-recipient`.
#[derive(clap::Args, Debug)]
pub struct ModelUploadEncryptionRecipientArgs {
    #[command(flatten)]
    service_plan: ServicePlanArgs,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
}

impl ModelUploadEncryptionRecipientArgs {
    fn run(self) -> Result<norito::json::Value> {
        let service_plan = self.service_plan.load()?;
        let live = self.control.client()?;
        let (_, mut payload) = fetch_torii_soracloud_uploaded_model_encryption_recipient(
            live.torii_url,
            live.api_token,
            live.timeout_secs,
        )?;
        attach_service_plan_to_output(&mut payload, service_plan)?;
        Ok(payload)
    }
}

/// Arguments for `iroha soracloud model upload-register`.
#[derive(clap::Args, Debug)]
pub struct ModelUploadRegisterArgs {
    /// Path to a `SoraUploadedModelBundleV1` JSON document with an approved SoraFS digest.
    #[arg(long, value_name = "PATH")]
    bundle_file: PathBuf,
    /// Path to an `UploadedModelFinalizePayload` JSON document describing registry metadata.
    #[arg(long, value_name = "PATH")]
    request_file: PathBuf,
    #[command(flatten)]
    context: ServiceCommandContextArgs,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
}

impl ModelUploadRegisterArgs {
    fn run(self, authority: &AccountId, key_pair: &KeyPair) -> Result<norito::json::Value> {
        let service_plan = self.context.maybe_plan()?;
        let resolved_service_name = self
            .context
            .resolve_optional("iroha soracloud model upload-register")?;
        let mut bundle: SoraUploadedModelBundleV1 = load_json(&self.bundle_file)?;
        let mut finalize: UploadedModelFinalizePayload = load_json(&self.request_file)?;
        apply_uploaded_model_register_service_name_override(
            &mut bundle,
            &mut finalize,
            resolved_service_name.as_deref(),
        )?;
        let request =
            signed_uploaded_model_register_request(bundle, finalize, authority, key_pair)?;
        let live = self.control.client()?;
        let payload = live.post("v1/soracloud/model/upload/register", &request)?;
        output_with_service_plan(payload, service_plan)
    }
}

fn apply_uploaded_model_register_service_name_override(
    bundle: &mut SoraUploadedModelBundleV1,
    finalize: &mut UploadedModelFinalizePayload,
    service_name: Option<&str>,
) -> Result<()> {
    let Some(service_name) = service_name else {
        return Ok(());
    };
    bundle.service_name = service_name.parse().wrap_err_with(|| {
        format!("resolved service name `{service_name}` is not a valid Soracloud service name")
    })?;
    finalize.service_name = service_name.to_owned();
    Ok(())
}

/// Arguments for `iroha soracloud model upload-status`.
#[derive(clap::Args, Debug)]
pub struct ModelUploadStatusArgs {
    #[command(flatten)]
    context: ServiceCommandContextArgs,
    /// Uploaded-model pinned weight version.
    #[arg(long, value_name = "VERSION")]
    weight_version: String,
    /// Optional uploaded-model identifier.
    #[arg(long, value_name = "ID", conflicts_with = "model_name")]
    model_id: Option<String>,
    /// Optional logical model name used to resolve the uploaded-model record.
    #[arg(long, value_name = "NAME", conflicts_with = "model_id")]
    model_name: Option<String>,
    /// Optional bundle-root filter.
    #[arg(long, value_name = "HASH")]
    bundle_root: Option<Hash>,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
}

impl ModelUploadStatusArgs {
    fn run(self) -> Result<norito::json::Value> {
        let (service_plan, service_name) = self
            .context
            .resolve("iroha soracloud model upload-status")?;
        let live = self.control.client()?;
        let (_, payload) = fetch_torii_soracloud_uploaded_model_status(
            live.torii_url,
            "v1/soracloud/model/upload/status",
            &service_name,
            &self.weight_version,
            self.model_id.as_deref(),
            self.model_name.as_deref(),
            self.bundle_root,
            live.api_token,
            live.timeout_secs,
        )?;
        output_with_service_plan(payload, service_plan)
    }
}

#[derive(Clone, Copy)]
enum HfLeaseJoinMode {
    Deploy,
    Renew,
}

impl HfLeaseJoinMode {
    fn command_label(self) -> &'static str {
        match self {
            Self::Deploy => "iroha soracloud hf deploy",
            Self::Renew => "iroha soracloud hf lease-renew",
        }
    }

    fn endpoint_path(self) -> &'static str {
        match self {
            Self::Deploy => "v1/soracloud/hf/deploy",
            Self::Renew => "v1/soracloud/hf/lease/renew",
        }
    }
}

/// Arguments for `iroha soracloud hf deploy`.
#[derive(clap::Args, Debug)]
pub struct HfDeployArgs {
    /// Hugging Face repository identifier (for example `openai/gpt-oss`).
    #[arg(long, value_name = "REPO")]
    repo_id: String,
    /// Optional Hugging Face revision. Defaults to `main` when omitted.
    #[arg(long, value_name = "REVISION")]
    revision: Option<String>,
    /// Optional local model label. Defaults to the repo slug.
    #[arg(long, value_name = "NAME")]
    model_name: Option<String>,
    #[command(flatten)]
    context: ServiceCommandContextArgs,
    /// Optional agent apartment name bound to this lease membership.
    #[arg(long, value_name = "NAME")]
    apartment_name: Option<String>,
    /// Shared-lease storage tier.
    #[arg(long, value_enum, default_value_t = HfStorageClassArg::Warm)]
    storage_class: HfStorageClassArg,
    /// Shared-lease window length in milliseconds.
    #[arg(long, value_name = "MS")]
    lease_term_ms: u64,
    /// Settlement asset definition identifier.
    #[arg(long, value_name = "ASSET")]
    lease_asset_definition: String,
    /// Exact, positive base lease fee in the settlement asset.
    #[arg(long, value_name = "QUANTITY", value_parser = parse_positive_quantity)]
    base_fee: Quantity,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
}

impl HfDeployArgs {
    fn run(self, authority: &AccountId, key_pair: &KeyPair) -> Result<norito::json::Value> {
        let (service_plan, service_name) = self
            .context
            .resolve(HfLeaseJoinMode::Deploy.command_label())?;
        let live = self.control.client()?;
        let request = signed_hf_lease_join_request(
            HfLeaseJoinMode::Deploy,
            &self.repo_id,
            self.revision.as_deref(),
            self.model_name.as_deref(),
            &service_name,
            self.apartment_name.as_deref(),
            self.storage_class.to_storage_class(),
            self.lease_term_ms,
            &self.lease_asset_definition,
            &self.base_fee,
            key_pair,
        )?;
        let payload = live.post(HfLeaseJoinMode::Deploy.endpoint_path(), &request)?;
        let account_id = authority.to_string();
        let (_, status_payload) = fetch_torii_soracloud_hf_status(
            live.torii_url,
            &self.repo_id,
            self.revision.as_deref(),
            self.storage_class.to_storage_class(),
            self.lease_term_ms,
            Some(account_id.as_str()),
            live.api_token,
            live.timeout_secs,
        )?;
        let mut output = build_hf_mutation_output(payload, &status_payload)?;
        attach_service_plan_to_output(&mut output, service_plan)?;
        Ok(output)
    }
}

/// Arguments for `iroha soracloud hf status`.
#[derive(clap::Args, Debug)]
pub struct HfStatusArgs {
    /// Hugging Face repository identifier (for example `openai/gpt-oss`).
    #[arg(long, value_name = "REPO")]
    repo_id: String,
    /// Optional Hugging Face revision. Defaults to `main` when omitted.
    #[arg(long, value_name = "REVISION")]
    revision: Option<String>,
    /// Shared-lease storage tier.
    #[arg(long, value_enum, default_value_t = HfStorageClassArg::Warm)]
    storage_class: HfStorageClassArg,
    /// Shared-lease window length in milliseconds.
    #[arg(long, value_name = "MS")]
    lease_term_ms: u64,
    /// Optional account filter for membership-specific status.
    #[arg(long, value_name = "ACCOUNT")]
    account_id: Option<String>,
    #[command(flatten)]
    service_plan: ServicePlanArgs,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
}

impl HfStatusArgs {
    fn run(self) -> Result<norito::json::Value> {
        let service_plan = self.service_plan.load()?;
        let live = self.control.client()?;
        let (_, mut payload) = fetch_torii_soracloud_hf_status(
            live.torii_url,
            &self.repo_id,
            self.revision.as_deref(),
            self.storage_class.to_storage_class(),
            self.lease_term_ms,
            self.account_id.as_deref(),
            live.api_token,
            live.timeout_secs,
        )?;
        attach_service_plan_to_output(&mut payload, service_plan)?;
        Ok(payload)
    }
}

/// Arguments for `iroha soracloud hf lease-leave`.
#[derive(clap::Args, Debug)]
pub struct HfLeaseLeaveArgs {
    /// Hugging Face repository identifier.
    #[arg(long, value_name = "REPO")]
    repo_id: String,
    /// Optional Hugging Face revision. Defaults to `main` when omitted.
    #[arg(long, value_name = "REVISION")]
    revision: Option<String>,
    /// Shared-lease storage tier.
    #[arg(long, value_enum, default_value_t = HfStorageClassArg::Warm)]
    storage_class: HfStorageClassArg,
    /// Shared-lease window length in milliseconds.
    #[arg(long, value_name = "MS")]
    lease_term_ms: u64,
    #[command(flatten)]
    context: ServiceCommandContextArgs,
    /// Optional apartment binding to include in the signed leave request.
    #[arg(long, value_name = "NAME")]
    apartment_name: Option<String>,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
}

impl HfLeaseLeaveArgs {
    fn run(self, authority: &AccountId, key_pair: &KeyPair) -> Result<norito::json::Value> {
        let service_plan = self.context.maybe_plan()?;
        let service_name = self
            .context
            .resolve_optional("iroha soracloud hf lease-leave")?;
        let live = self.control.client()?;
        let request = signed_hf_lease_leave_request(
            &self.repo_id,
            self.revision.as_deref(),
            self.storage_class.to_storage_class(),
            self.lease_term_ms,
            service_name.as_deref(),
            self.apartment_name.as_deref(),
            authority,
            key_pair,
        )?;
        let payload = live.post("v1/soracloud/hf/lease/leave", &request)?;
        let account_id = authority.to_string();
        let (_, status_payload) = fetch_torii_soracloud_hf_status(
            live.torii_url,
            &self.repo_id,
            self.revision.as_deref(),
            self.storage_class.to_storage_class(),
            self.lease_term_ms,
            Some(account_id.as_str()),
            live.api_token,
            live.timeout_secs,
        )?;
        let mut output = build_hf_mutation_output(payload, &status_payload)?;
        attach_service_plan_to_output(&mut output, service_plan)?;
        Ok(output)
    }
}

/// Arguments for `iroha soracloud hf lease-renew`.
#[derive(clap::Args, Debug)]
pub struct HfLeaseRenewArgs {
    /// Hugging Face repository identifier.
    #[arg(long, value_name = "REPO")]
    repo_id: String,
    /// Optional Hugging Face revision. Defaults to `main` when omitted.
    #[arg(long, value_name = "REVISION")]
    revision: Option<String>,
    /// Optional local model label. Defaults to the repo slug.
    #[arg(long, value_name = "NAME")]
    model_name: Option<String>,
    #[command(flatten)]
    context: ServiceCommandContextArgs,
    /// Optional agent apartment name bound to the renewed lease membership.
    #[arg(long, value_name = "NAME")]
    apartment_name: Option<String>,
    /// Shared-lease storage tier.
    #[arg(long, value_enum, default_value_t = HfStorageClassArg::Warm)]
    storage_class: HfStorageClassArg,
    /// Shared-lease window length in milliseconds.
    #[arg(long, value_name = "MS")]
    lease_term_ms: u64,
    /// Settlement asset definition identifier.
    #[arg(long, value_name = "ASSET")]
    lease_asset_definition: String,
    /// Exact, positive base lease fee in the settlement asset.
    #[arg(long, value_name = "QUANTITY", value_parser = parse_positive_quantity)]
    base_fee: Quantity,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
}

impl HfLeaseRenewArgs {
    fn run(self, authority: &AccountId, key_pair: &KeyPair) -> Result<norito::json::Value> {
        let (service_plan, service_name) = self
            .context
            .resolve(HfLeaseJoinMode::Renew.command_label())?;
        let live = self.control.client()?;
        let request = signed_hf_lease_join_request(
            HfLeaseJoinMode::Renew,
            &self.repo_id,
            self.revision.as_deref(),
            self.model_name.as_deref(),
            &service_name,
            self.apartment_name.as_deref(),
            self.storage_class.to_storage_class(),
            self.lease_term_ms,
            &self.lease_asset_definition,
            &self.base_fee,
            key_pair,
        )?;
        let payload = live.post(HfLeaseJoinMode::Renew.endpoint_path(), &request)?;
        let account_id = authority.to_string();
        let (_, status_payload) = fetch_torii_soracloud_hf_status(
            live.torii_url,
            &self.repo_id,
            self.revision.as_deref(),
            self.storage_class.to_storage_class(),
            self.lease_term_ms,
            Some(account_id.as_str()),
            live.api_token,
            live.timeout_secs,
        )?;
        let output = build_hf_mutation_output(payload, &status_payload)?;
        output_with_service_plan(output, service_plan)
    }
}

/// Arguments for `iroha soracloud model host-advertise`.
#[derive(clap::Args, Debug)]
pub struct ModelHostAdvertiseArgs {
    /// Peer identifier used for Soracloud routing.
    #[arg(long, value_name = "PEER_ID")]
    peer_id: String,
    /// Supported backend families.
    #[arg(long, value_enum, value_delimiter = ',', num_args = 1..)]
    backends: Vec<ModelHostBackendArg>,
    /// Supported model formats.
    #[arg(long, value_enum, value_delimiter = ',', num_args = 1..)]
    formats: Vec<ModelHostModelFormatArg>,
    /// Maximum canonical model bytes accepted by this host.
    #[arg(long, value_name = "BYTES")]
    max_model_bytes: u64,
    /// Maximum disk cache bytes reserved for resident models.
    #[arg(long, value_name = "BYTES")]
    max_disk_cache_bytes: u64,
    /// Maximum system RAM bytes reserved for resident models.
    #[arg(long, value_name = "BYTES")]
    max_ram_bytes: u64,
    /// Maximum accelerator VRAM bytes reserved for resident models.
    #[arg(long, value_name = "BYTES", default_value_t = 0)]
    max_vram_bytes: u64,
    /// Maximum concurrent resident-model slots.
    #[arg(long, value_name = "COUNT")]
    max_concurrent_resident_models: u16,
    /// Governance-defined host class used for compute tariff lookup.
    #[arg(long, value_name = "CLASS")]
    host_class: String,
    /// Heartbeat expiry timestamp (unix ms) for this advert.
    #[arg(long, value_name = "UNIX_MS")]
    heartbeat_expires_at_ms: u64,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
}

impl ModelHostAdvertiseArgs {
    fn run(self, authority: &AccountId, key_pair: &KeyPair) -> Result<norito::json::Value> {
        let live = self.control.client()?;
        let request = signed_model_host_advertise_request(&self, authority, key_pair)?;
        live.post("v1/soracloud/model-host/advertise", &request)
    }
}

/// Arguments for `iroha soracloud model host-heartbeat`.
#[derive(clap::Args, Debug)]
pub struct ModelHostHeartbeatArgs {
    /// Heartbeat expiry timestamp (unix ms) for this advert.
    #[arg(long, value_name = "UNIX_MS")]
    heartbeat_expires_at_ms: u64,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
}

impl ModelHostHeartbeatArgs {
    fn run(self, authority: &AccountId, key_pair: &KeyPair) -> Result<norito::json::Value> {
        let live = self.control.client()?;
        let request =
            signed_model_host_heartbeat_request(self.heartbeat_expires_at_ms, authority, key_pair)?;
        let payload = live.post("v1/soracloud/model-host/heartbeat", &request)?;
        Ok(payload)
    }
}

/// Arguments for `iroha soracloud model host-withdraw`.
#[derive(clap::Args, Debug)]
pub struct ModelHostWithdrawArgs {
    #[command(flatten)]
    control: LiveControlPlaneArgs,
}

impl ModelHostWithdrawArgs {
    fn run(self, authority: &AccountId, key_pair: &KeyPair) -> Result<norito::json::Value> {
        let live = self.control.client()?;
        let request = signed_model_host_withdraw_request(authority, key_pair)?;
        let payload = live.post("v1/soracloud/model-host/withdraw", &request)?;
        Ok(payload)
    }
}

/// Arguments for `iroha soracloud model host-status`.
#[derive(clap::Args, Debug)]
pub struct ModelHostStatusArgs {
    /// Optional validator account identifier filter.
    #[arg(long, value_name = "ACCOUNT")]
    validator_account_id: Option<String>,
    #[command(flatten)]
    control: LiveControlPlaneArgs,
}

impl ModelHostStatusArgs {
    fn run(self) -> Result<norito::json::Value> {
        let live = self.control.client()?;
        let (_, payload) = fetch_torii_soracloud_model_host_status(
            live.torii_url,
            self.validator_account_id.as_deref(),
            live.api_token,
            live.timeout_secs,
        )?;
        Ok(payload)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MutationMode {
    Deploy,
    Upgrade,
}

impl MutationMode {
    const fn label_lowercase(self) -> &'static str {
        match self {
            Self::Deploy => "deploy",
            Self::Upgrade => "upgrade",
        }
    }

    const fn workspace_script_name(self) -> &'static str {
        match self {
            Self::Deploy => "deploy.sh",
            Self::Upgrade => "upgrade.sh",
        }
    }
}

fn should_retry_app_deploy_as_upgrade(error: &Report) -> bool {
    let detail = format!("{error:#}").to_ascii_lowercase();
    detail.contains("already deployed") || detail.contains("already exists")
}

#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
enum HfStorageClassArg {
    Hot,
    #[default]
    Warm,
    Cold,
}

impl HfStorageClassArg {
    const fn to_storage_class(self) -> StorageClass {
        match self {
            Self::Hot => StorageClass::Hot,
            Self::Warm => StorageClass::Warm,
            Self::Cold => StorageClass::Cold,
        }
    }
}

#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
enum ModelHostBackendArg {
    Transformers,
    Gguf,
}

impl ModelHostBackendArg {
    const fn to_backend_family(self) -> SoraHfBackendFamilyV1 {
        match self {
            Self::Transformers => SoraHfBackendFamilyV1::Transformers,
            Self::Gguf => SoraHfBackendFamilyV1::Gguf,
        }
    }
}

#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
enum ModelHostModelFormatArg {
    Safetensors,
    Pytorch,
    Gguf,
}

impl ModelHostModelFormatArg {
    const fn to_model_format(self) -> SoraHfModelFormatV1 {
        match self {
            Self::Safetensors => SoraHfModelFormatV1::Safetensors,
            Self::Pytorch => SoraHfModelFormatV1::PyTorch,
            Self::Gguf => SoraHfModelFormatV1::Gguf,
        }
    }
}

#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
enum RolloutHealth {
    #[default]
    Healthy,
    Unhealthy,
}

impl RolloutHealth {
    fn is_healthy(self) -> bool {
        matches!(self, Self::Healthy)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(tag = "action", content = "value")]
enum SoracloudAction {
    Deploy,
    Upgrade,
    Rollback,
    Rollout,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(tag = "stage", content = "value")]
enum RolloutStage {
    Canary,
    Promoted,
    RolledBack,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
struct RolloutRuntimeState {
    rollout_handle: String,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    baseline_version: Option<String>,
    candidate_version: String,
    canary_percent: u8,
    traffic_percent: u8,
    stage: RolloutStage,
    health_failures: u32,
    max_health_failures: u32,
    health_window_secs: u32,
    created_sequence: u64,
    updated_sequence: u64,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
struct ControlPlaneServiceRevision {
    sequence: u64,
    action: SoracloudAction,
    service_version: String,
    service_manifest_hash: Hash,
    container_manifest_hash: Hash,
    replicas: u16,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    route_host: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    route_path_prefix: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    base_url: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    healthcheck_url: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    public_discovery_content_cid: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    public_discovery_url: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    public_discovery_cid_host_url: Option<String>,
    state_binding_count: u32,
}

#[derive(Clone, Debug, JsonSerialize)]
struct InitOutput {
    template: String,
    container_manifest_path: String,
    service_manifest_path: String,
    container_manifest_hash: Hash,
    service_manifest_hash: Hash,
    #[norito(default)]
    template_artifacts: Vec<String>,
}

#[derive(Clone, Debug, JsonSerialize)]
struct BundlePackOutput {
    source_file: String,
    source_size_bytes: u64,
    archive_member_path: String,
    archive_member_mode: u32,
    bundle_file: String,
    bundle_size_bytes: u64,
    bundle_hash: Hash,
}

#[derive(Clone, Debug, JsonSerialize)]
struct SyncManifestsOutput {
    #[norito(default, skip_serializing_if = "Option::is_none")]
    app_manifest_path: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    container_manifest_path: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    service_manifest_path: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    container_manifest_hash: Option<Hash>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    service_manifest_hash: Option<Hash>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    bundle_file: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    bundle_hash: Option<Hash>,
    #[norito(default)]
    services: Vec<SyncManifestEntryOutput>,
}

#[derive(Clone, Debug, JsonSerialize)]
struct SyncManifestEntryOutput {
    service_name: String,
    container_manifest_path: String,
    service_manifest_path: String,
    container_manifest_hash: Hash,
    service_manifest_hash: Hash,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    bundle_file: Option<String>,
    bundle_hash: Hash,
}

#[derive(Clone, Debug, JsonSerialize)]
struct StatusOutput {
    source: String,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    torii_endpoint: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    schema_version: Option<u16>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    service_count: Option<u32>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    audit_event_count: Option<u32>,
    #[norito(default)]
    services: Vec<ServiceStatusOutput>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    network_status: Option<norito::json::Value>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    service_plan: Option<ServiceLocalPlanOutput>,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
struct ServiceStatusOutput {
    service_name: String,
    current_version: String,
    revision_count: u32,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    public_discovery_content_cid: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    public_discovery_url: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    public_discovery_cid_host_url: Option<String>,
    #[norito(default)]
    latest_revision: Option<ControlPlaneServiceRevision>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    active_rollout: Option<RolloutRuntimeState>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    last_rollout: Option<RolloutRuntimeState>,
}

impl StatusOutput {
    fn from_network(
        endpoint: String,
        network_status: norito::json::Value,
        service_plan: Option<ServiceLocalPlanOutput>,
    ) -> Result<Self> {
        let schema_version = network_status
            .get("schema_version")
            .and_then(json::Value::as_u64)
            .and_then(|value| u16::try_from(value).ok());
        let services = if let Some(entries) = network_status
            .get("control_plane")
            .and_then(json::Value::as_object)
            .and_then(|control_plane| control_plane.get("services"))
            .and_then(json::Value::as_array)
        {
            entries
                .iter()
                .map(|entry| {
                    json::from_value(entry.clone())
                        .wrap_err("failed to decode embedded Soracloud service status")
                })
                .collect::<Result<Vec<_>>>()?
        } else {
            Vec::new()
        };
        let service_count = network_status
            .get("control_plane")
            .and_then(json::Value::as_object)
            .and_then(|control_plane| control_plane.get("service_count"))
            .and_then(json::Value::as_u64)
            .and_then(|value| u32::try_from(value).ok())
            .or_else(|| u32::try_from(services.len()).ok());
        let audit_event_count = network_status
            .get("control_plane")
            .and_then(json::Value::as_object)
            .and_then(|control_plane| control_plane.get("recent_audit_events"))
            .and_then(json::Value::as_array)
            .and_then(|events| u32::try_from(events.len()).ok());
        Ok(Self {
            source: "torii_control_plane".to_owned(),
            torii_endpoint: Some(endpoint),
            schema_version,
            service_count,
            audit_event_count,
            services,
            network_status: Some(network_status),
            service_plan,
        })
    }
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
struct SoracloudAppManifestV1 {
    schema_version: u16,
    app_name: String,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    app_version: Option<String>,
    public_url: String,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    static_site: Option<SoracloudAppStaticSiteV1>,
    #[norito(default)]
    services: Vec<SoracloudAppServiceRefV1>,
}

impl SoracloudAppManifestV1 {
    fn validate(&self) -> Result<()> {
        if self.schema_version != SORACLOUD_APP_MANIFEST_VERSION_V1 {
            return Err(eyre!(
                "unsupported app manifest schema version {}; expected {}",
                self.schema_version,
                SORACLOUD_APP_MANIFEST_VERSION_V1
            ));
        }
        if self.app_name.trim().is_empty() {
            return Err(eyre!("app manifest field `app_name` must not be empty"));
        }
        if let Some(app_version) = self.app_version.as_deref()
            && app_version.trim().is_empty()
        {
            return Err(eyre!(
                "app manifest field `app_version` must not be empty when provided"
            ));
        }
        if !(self.public_url.starts_with("https://") || self.public_url.starts_with("http://")) {
            return Err(eyre!(
                "app manifest field `public_url` must start with http:// or https://"
            ));
        }
        if self.services.is_empty() {
            return Err(eyre!("app manifest must declare at least one service"));
        }

        let mut seen_service_names = BTreeSet::new();
        for service in &self.services {
            service.validate()?;
            if !seen_service_names.insert(service.service_name.clone()) {
                return Err(eyre!(
                    "duplicate app service `{}` in app manifest",
                    service.service_name
                ));
            }
        }

        if let Some(static_site) = self.static_site.as_ref() {
            static_site.validate()?;
        }

        Ok(())
    }
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
struct SoracloudAppStaticSiteV1 {
    dist_dir: String,
    mount_path: String,
    #[norito(default = "default_app_static_site_publish_mode")]
    publish_mode: String,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    api_base_path: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    publish_label: Option<String>,
}

const APP_STATIC_SITE_PUBLISH_MODE_ROOT_BINDING: &str = "RootBinding";
const APP_STATIC_SITE_PUBLISH_MODE_CID_ONLY: &str = "CidOnly";

fn default_app_static_site_publish_mode() -> String {
    APP_STATIC_SITE_PUBLISH_MODE_ROOT_BINDING.to_owned()
}

impl SoracloudAppStaticSiteV1 {
    fn validate(&self) -> Result<()> {
        if self.dist_dir.trim().is_empty() {
            return Err(eyre!("app static site field `dist_dir` must not be empty"));
        }
        if !self.mount_path.starts_with('/') {
            return Err(eyre!(
                "app static site field `mount_path` must start with '/'"
            ));
        }
        if self.publish_mode != APP_STATIC_SITE_PUBLISH_MODE_ROOT_BINDING
            && self.publish_mode != APP_STATIC_SITE_PUBLISH_MODE_CID_ONLY
        {
            return Err(eyre!(
                "app static site field `publish_mode` must be `{APP_STATIC_SITE_PUBLISH_MODE_ROOT_BINDING}` or `{APP_STATIC_SITE_PUBLISH_MODE_CID_ONLY}`"
            ));
        }
        if let Some(api_base_path) = self.api_base_path.as_deref()
            && !api_base_path.starts_with('/')
        {
            return Err(eyre!(
                "app static site field `api_base_path` must start with '/'"
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
struct SoracloudAppServiceRefV1 {
    service_name: String,
    container_manifest: String,
    service_manifest: String,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    bundle_file: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    initial_configs: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    initial_secrets: Option<String>,
}

impl SoracloudAppServiceRefV1 {
    fn validate(&self) -> Result<()> {
        if self.service_name.trim().is_empty() {
            return Err(eyre!("app service field `service_name` must not be empty"));
        }
        if self.container_manifest.trim().is_empty() {
            return Err(eyre!(
                "app service `{}` field `container_manifest` must not be empty",
                self.service_name
            ));
        }
        if self.service_manifest.trim().is_empty() {
            return Err(eyre!(
                "app service `{}` field `service_manifest` must not be empty",
                self.service_name
            ));
        }
        if let Some(bundle_file) = self.bundle_file.as_deref()
            && bundle_file.trim().is_empty()
        {
            return Err(eyre!(
                "app service `{}` field `bundle_file` must not be empty when provided",
                self.service_name
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, JsonSerialize)]
struct AppInitOutput {
    template: String,
    manifest_path: String,
    public_url: String,
    service_manifest_paths: Vec<String>,
    #[norito(default)]
    template_artifacts: Vec<String>,
}

const SORACLOUD_APP_REPORT_SCHEMA_VERSION: &str = "soracloud.app.report.v1";

#[derive(Clone, Debug, JsonSerialize)]
struct SoracloudAppPhaseReportV1 {
    name: String,
    ok: bool,
    skipped: bool,
    #[norito(default)]
    diagnostics: Vec<String>,
}

#[derive(Clone, Debug, JsonSerialize)]
struct SoracloudAppReportServiceV1 {
    service_name: String,
    execution_plane: String,
    runtime: String,
}

#[derive(Clone, Debug, JsonSerialize)]
struct SoracloudAppReportV1 {
    schema_version: String,
    app_name: String,
    manifest_path: String,
    ok: bool,
    phases: Vec<SoracloudAppPhaseReportV1>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    app_infra_manifest_hash: Option<Hash>,
    #[norito(default)]
    routes: Vec<AppLocalRoutePlanOutput>,
    #[norito(default)]
    services: Vec<SoracloudAppReportServiceV1>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    static_site: Option<SoracloudAppStaticSiteV1>,
    #[norito(default)]
    blockers: Vec<String>,
    next_action: String,
}

#[derive(Clone, Debug, JsonSerialize)]
struct AppMutationOutput {
    report: SoracloudAppReportV1,
    app_name: String,
    manifest_path: String,
    public_url: String,
    hostname: String,
    workspace_dir: String,
    workspace_scripts: AppLocalWorkspaceScriptsOutput,
    mode: String,
    has_mixed_planes: bool,
    hosted_http_service_count: u32,
    deterministic_service_count: u32,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    static_site: Option<SoracloudAppStaticSiteV1>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    published_static_site: Option<AppStaticSitePublishOutput>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    frontend: Option<AppLocalFrontendPlanOutput>,
    #[norito(default)]
    synced_manifests: Vec<SyncManifestEntryOutput>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    app_infra_manifest_hash: Option<Hash>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    app_infra_response: Option<norito::json::Value>,
    services: Vec<AppServiceMutationOutput>,
    #[norito(default)]
    routes: Vec<AppLocalRoutePlanOutput>,
    #[norito(default)]
    notes: Vec<String>,
}

#[derive(Clone, Debug, JsonSerialize)]
struct AppServiceMutationOutput {
    service_name: String,
    container_manifest: String,
    service_manifest: String,
    workspace_dir: String,
    workspace_scripts: AppLocalServiceWorkspaceScriptsOutput,
    execution_plane: String,
    runtime: String,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    route_host: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    route_path_prefix: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    route_visibility: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    published_public_discovery: Option<PublicServiceDiscoveryPublishOutput>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    published_bundle: Option<ServiceBundlePublishOutput>,
    #[norito(default, skip_serializing_if = "Vec::is_empty")]
    published_inrou_guest_images: Vec<InrouGuestImageArtifactPublishOutput>,
    response: norito::json::Value,
    #[norito(default)]
    notes: Vec<String>,
}

#[derive(Clone, Debug, JsonSerialize)]
struct ServiceWorkspaceScriptOutput {
    service_name: String,
    container_manifest_path: String,
    service_manifest_path: String,
    working_dir: String,
    script_path: String,
    script_name: String,
    mode: String,
    execution_plane: String,
    runtime: String,
    workspace_scripts: ServiceWorkspaceScriptsOutput,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    route_host: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    route_path_prefix: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    route_visibility: Option<String>,
    replica_count: u16,
    state_binding_count: u32,
    lease_volume_count: u32,
    handler_count: u32,
    #[norito(default)]
    routes: Vec<ServiceLocalRouteOutput>,
    command: Vec<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    exit_status: Option<i32>,
    #[norito(default)]
    notes: Vec<String>,
}

#[derive(Clone, Debug, JsonSerialize)]
struct ServiceWorkspaceMutationScriptOutput {
    service_name: String,
    container_manifest_path: String,
    service_manifest_path: String,
    working_dir: String,
    script_path: String,
    script_name: String,
    mode: String,
    execution_plane: String,
    runtime: String,
    workspace_scripts: ServiceWorkspaceScriptsOutput,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    route_host: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    route_path_prefix: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    route_visibility: Option<String>,
    replica_count: u16,
    state_binding_count: u32,
    lease_volume_count: u32,
    handler_count: u32,
    #[norito(default)]
    routes: Vec<ServiceLocalRouteOutput>,
    torii_url: String,
    uses_api_token: bool,
    command: Vec<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    exit_status: Option<i32>,
    #[norito(default)]
    notes: Vec<String>,
}

#[derive(Clone, Debug, JsonSerialize)]
struct ServiceMutationOutput {
    service_name: String,
    container_manifest_path: String,
    service_manifest_path: String,
    workspace_dir: String,
    workspace_scripts: ServiceWorkspaceScriptsOutput,
    mode: String,
    execution_plane: String,
    runtime: String,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    route_host: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    route_path_prefix: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    route_visibility: Option<String>,
    replica_count: u16,
    state_binding_count: u32,
    lease_volume_count: u32,
    handler_count: u32,
    torii_url: String,
    uses_api_token: bool,
    routes: Vec<ServiceLocalRouteOutput>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    published_public_discovery: Option<PublicServiceDiscoveryPublishOutput>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    current_version: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    rollout_handle: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    rollout_stage: Option<norito::json::Value>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    stage: Option<norito::json::Value>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    traffic_percent: Option<u8>,
    response: norito::json::Value,
    #[norito(default)]
    notes: Vec<String>,
}

#[derive(Clone, Debug, JsonSerialize)]
struct ServiceLocalPlanOutput {
    service_name: String,
    container_manifest_path: String,
    service_manifest_path: String,
    workspace_dir: String,
    workspace_scripts: ServiceWorkspaceScriptsOutput,
    execution_plane: String,
    runtime: String,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    route_host: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    route_path_prefix: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    route_visibility: Option<String>,
    replica_count: u16,
    state_binding_count: u32,
    lease_volume_count: u32,
    handler_count: u32,
    routes: Vec<ServiceLocalRouteOutput>,
    #[norito(default)]
    notes: Vec<String>,
}

#[derive(Clone, Debug, JsonSerialize)]
struct ServiceWorkspaceScriptsOutput {
    #[norito(default, skip_serializing_if = "Option::is_none")]
    local_dev: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    build_and_sync: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    doctor: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    release: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    deploy: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    upgrade: Option<String>,
}

#[derive(Clone, Debug, JsonSerialize)]
struct ServiceLocalRouteOutput {
    route_kind: String,
    host: String,
    path: String,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    handler_name: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    handler_class: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    certified_response: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    mailbox_queue: Option<String>,
}

#[derive(Clone, Debug, JsonSerialize)]
struct AppStatusOutput {
    report: SoracloudAppReportV1,
    app_name: String,
    manifest_path: String,
    public_url: String,
    hostname: String,
    workspace_dir: String,
    workspace_scripts: AppLocalWorkspaceScriptsOutput,
    source: String,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    torii_endpoint: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    static_site: Option<SoracloudAppStaticSiteV1>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    frontend: Option<AppLocalFrontendPlanOutput>,
    has_mixed_planes: bool,
    hosted_http_service_count: u32,
    deterministic_service_count: u32,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    app_infra_status: Option<norito::json::Value>,
    services: Vec<AppServiceStatusOutput>,
    #[norito(default)]
    routes: Vec<AppLocalRoutePlanOutput>,
    #[norito(default)]
    notes: Vec<String>,
}

#[derive(Clone, Debug, JsonSerialize)]
struct AppDoctorCheckOutput {
    name: String,
    status: String,
    detail: String,
}

#[derive(Clone, Debug, JsonSerialize)]
struct AppDoctorOutput {
    report: SoracloudAppReportV1,
    app_name: String,
    manifest_path: String,
    public_url: String,
    hostname: String,
    workspace_dir: String,
    workspace_scripts: AppLocalWorkspaceScriptsOutput,
    ok: bool,
    has_mixed_planes: bool,
    hosted_http_service_count: u32,
    deterministic_service_count: u32,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    frontend: Option<AppLocalFrontendPlanOutput>,
    services: Vec<AppLocalServicePlanOutput>,
    #[norito(default)]
    routes: Vec<AppLocalRoutePlanOutput>,
    checks: Vec<AppDoctorCheckOutput>,
    #[norito(default)]
    notes: Vec<String>,
}

#[derive(Clone, Debug, JsonSerialize)]
struct AppReleaseOutput {
    report: SoracloudAppReportV1,
    mode: String,
    release_mode: String,
    torii_url: String,
    uses_api_token: bool,
    skip_build: bool,
    plan: AppLocalPlanOutput,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    build_and_sync: Option<AppBuildAndSyncOutput>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    release_response: Option<AppMutationOutput>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    status_response: Option<AppStatusOutput>,
    #[norito(default)]
    notes: Vec<String>,
}

#[derive(Clone, Debug, JsonSerialize)]
struct AppSimulateOutput {
    report: SoracloudAppReportV1,
    mode: String,
    plan: AppLocalPlanOutput,
    #[norito(default)]
    synced_manifests: Vec<SyncManifestEntryOutput>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    planned_static_site: Option<AppStaticSitePublishOutput>,
    #[norito(default)]
    app_infra_request: Option<norito::json::Value>,
    #[norito(default)]
    notes: Vec<String>,
}

#[derive(Clone, Debug, JsonSerialize)]
struct AppServiceStatusOutput {
    service_name: String,
    container_manifest_path: String,
    service_manifest_path: String,
    workspace_dir: String,
    workspace_scripts: AppLocalServiceWorkspaceScriptsOutput,
    execution_plane: String,
    runtime: String,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    route_host: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    route_path_prefix: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    route_visibility: Option<String>,
    present_in_control_plane: bool,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    status: Option<norito::json::Value>,
    #[norito(default)]
    notes: Vec<String>,
}

#[derive(Clone, Debug, JsonSerialize)]
struct AppLocalPlanOutput {
    app_name: String,
    manifest_path: String,
    public_url: String,
    hostname: String,
    has_mixed_planes: bool,
    hosted_http_service_count: u32,
    deterministic_service_count: u32,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    frontend: Option<AppLocalFrontendPlanOutput>,
    workspace_dir: String,
    workspace_scripts: AppLocalWorkspaceScriptsOutput,
    services: Vec<AppLocalServicePlanOutput>,
    routes: Vec<AppLocalRoutePlanOutput>,
    #[norito(default)]
    notes: Vec<String>,
}

type AppLocalWorkspaceScriptsOutput = ServiceWorkspaceScriptsOutput;

#[derive(Clone, Debug, JsonSerialize)]
struct AppLocalDevOutput {
    app_name: String,
    public_url: String,
    hostname: String,
    manifest_path: String,
    workspace_dir: String,
    workspace_scripts: AppLocalWorkspaceScriptsOutput,
    working_dir: String,
    script_path: String,
    #[norito(default, skip_serializing_if = "String::is_empty")]
    script_name: String,
    mode: String,
    has_mixed_planes: bool,
    hosted_http_service_count: u32,
    deterministic_service_count: u32,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    frontend: Option<AppLocalFrontendPlanOutput>,
    #[norito(default)]
    services: Vec<AppLocalServicePlanOutput>,
    #[norito(default)]
    routes: Vec<AppLocalRoutePlanOutput>,
    command: Vec<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    exit_status: Option<i32>,
    #[norito(default)]
    notes: Vec<String>,
}

type AppBuildAndSyncOutput = AppLocalDevOutput;

#[cfg(test)]
type AppDoctorWorkspaceOutput = AppLocalDevOutput;

fn app_workspace_process_output(
    mut plan: AppLocalPlanOutput,
    manifest: &Path,
    script_path: &Path,
    script_name: &str,
    process: WorkspaceProcess,
    command: Vec<String>,
) -> AppLocalDevOutput {
    let WorkspaceProcess {
        working_dir,
        mode,
        exit_status,
        notes,
    } = process;
    plan.notes.extend(notes);
    AppLocalDevOutput {
        app_name: plan.app_name,
        public_url: plan.public_url,
        hostname: plan.hostname,
        manifest_path: manifest.to_string_lossy().into_owned(),
        workspace_dir: plan.workspace_dir,
        workspace_scripts: plan.workspace_scripts,
        working_dir: working_dir.to_string_lossy().into_owned(),
        script_path: script_path.to_string_lossy().into_owned(),
        script_name: script_name.to_owned(),
        mode: mode.to_owned(),
        has_mixed_planes: plan.has_mixed_planes,
        hosted_http_service_count: plan.hosted_http_service_count,
        deterministic_service_count: plan.deterministic_service_count,
        frontend: plan.frontend,
        services: plan.services,
        routes: plan.routes,
        command,
        exit_status,
        notes: plan.notes,
    }
}

#[cfg(test)]
#[derive(Clone, Debug, JsonSerialize)]
struct AppWorkspaceMutationScriptOutput {
    app_name: String,
    public_url: String,
    hostname: String,
    manifest_path: String,
    workspace_dir: String,
    workspace_scripts: AppLocalWorkspaceScriptsOutput,
    working_dir: String,
    script_path: String,
    script_name: String,
    mode: String,
    torii_url: String,
    uses_api_token: bool,
    has_mixed_planes: bool,
    hosted_http_service_count: u32,
    deterministic_service_count: u32,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    frontend: Option<AppLocalFrontendPlanOutput>,
    #[norito(default)]
    services: Vec<AppLocalServicePlanOutput>,
    #[norito(default)]
    routes: Vec<AppLocalRoutePlanOutput>,
    command: Vec<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    exit_status: Option<i32>,
    #[norito(default)]
    notes: Vec<String>,
}

#[derive(Clone, Debug, JsonSerialize)]
struct AppLocalFrontendPlanOutput {
    dist_dir: String,
    mount_path: String,
    publish_mode: String,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    api_base_path: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    cid_gateway_url_template: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    root_binding_url: Option<String>,
}

#[derive(Clone, Debug, JsonSerialize)]
struct AppLocalServicePlanOutput {
    service_name: String,
    container_manifest_path: String,
    service_manifest_path: String,
    workspace_dir: String,
    workspace_scripts: AppLocalServiceWorkspaceScriptsOutput,
    execution_plane: String,
    runtime: String,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    route_host: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    route_path_prefix: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    route_visibility: Option<String>,
    replica_count: u16,
    state_binding_count: u32,
    lease_volume_count: u32,
    handler_count: u32,
}

#[derive(Clone, Debug, JsonSerialize)]
struct AppLocalServiceWorkspaceScriptsOutput {
    #[norito(default, skip_serializing_if = "Option::is_none")]
    dev: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    build: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    verify_build: Option<String>,
}

#[derive(Clone, Debug, JsonSerialize)]
struct AppLocalRoutePlanOutput {
    service_name: String,
    route_kind: String,
    host: String,
    path: String,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    handler_name: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    handler_class: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    certified_response: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    mailbox_queue: Option<String>,
}

#[derive(Clone, Debug, JsonSerialize)]
struct AppStaticSiteBindingV1 {
    schema_version: u16,
    app_name: String,
    public_url: String,
    hostname: String,
    mount_path: String,
    index_document: String,
    spa_fallback: bool,
    manifest_digest_hex: String,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    api_base_path: Option<String>,
}

#[derive(Clone, Debug, JsonSerialize)]
struct AppStaticSitePublishOutput {
    hostname: String,
    public_url: String,
    cid_gateway_url: String,
    content_cid: String,
    manifest_digest_hex: String,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    manifest_id_hex: Option<String>,
}

#[derive(Clone, Debug, JsonSerialize)]
struct InrouGuestImageArtifactPublishOutput {
    service_name: String,
    guest_isa: String,
    source_dir: String,
    hydrate_mount_path: String,
    member_paths: Vec<String>,
    content_cid: String,
    manifest_digest_hex: String,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    manifest_id_hex: Option<String>,
    distribution: SoraArtifactDistributionPolicyV1,
    note: String,
}

#[derive(Clone, Debug, JsonSerialize)]
struct ServiceBundlePublishOutput {
    service_name: String,
    bundle_file: String,
    content_cid: String,
    manifest_digest_hex: String,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    manifest_id_hex: Option<String>,
    bundle_hash: String,
    note: String,
}

#[derive(Clone, Debug)]
struct PublishedSorafsDirectoryArtifact {
    content_cid: String,
    manifest_digest_hex: String,
    manifest_id_hex: Option<String>,
}

#[derive(Clone, Debug)]
struct PublishedSorafsFileArtifact {
    content_cid: String,
    manifest_digest_hex: String,
    manifest_id_hex: Option<String>,
    payload_hash: Hash,
}

#[derive(Clone, Debug)]
struct AppStaticSiteRootBindingPlan {
    target_host: String,
    binding_value: Json,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
struct SoracloudPublicServiceDiscoveryV1 {
    schema_version: u16,
    service_name: String,
    service_version: String,
    execution_plane: String,
    runtime: String,
    route_host: String,
    path_prefix: String,
    base_url: String,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    healthcheck_path: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    healthcheck_url: Option<String>,
    service_manifest_hash: Hash,
    container_manifest_hash: Hash,
    deployment_bundle_hash: Hash,
    content_cid: String,
    public_discovery_url: String,
    public_discovery_cid_host_url: String,
    manifest_digest_hex: String,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    manifest_id_hex: Option<String>,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
struct SoracloudPublicServiceDiscoveryRegistryV1 {
    schema_version: u16,
    service_name: String,
    current_version: String,
    revisions: BTreeMap<String, SoracloudPublicServiceDiscoveryV1>,
}

#[derive(Clone, Debug, JsonSerialize)]
struct PublicServiceDiscoveryPublishOutput {
    service_name: String,
    service_version: String,
    route_host: String,
    base_url: String,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    healthcheck_url: Option<String>,
    content_cid: String,
    public_discovery_url: String,
    public_discovery_cid_host_url: String,
    manifest_digest_hex: String,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    manifest_id_hex: Option<String>,
}

#[derive(Clone, Debug, JsonSerialize)]
struct ServiceConfigSetPayload {
    service_name: String,
    config_name: String,
    value_json: Json,
}

#[derive(Clone, Debug, JsonSerialize)]
struct SignedSoracloudRequest<T> {
    payload: T,
    provenance: ManifestProvenance,
}

impl<T> SignedSoracloudRequest<T> {
    fn new(payload: T, encoded: &[u8], key_pair: &KeyPair) -> Result<Self> {
        Ok(Self {
            payload,
            provenance: signed_manifest_provenance(key_pair, encoded)?,
        })
    }
}

type SignedServiceConfigSetRequest = SignedSoracloudRequest<ServiceConfigSetPayload>;

#[derive(Clone, Debug, JsonSerialize)]
struct ServiceConfigDeletePayload {
    service_name: String,
    config_name: String,
}

type SignedServiceConfigDeleteRequest = SignedSoracloudRequest<ServiceConfigDeletePayload>;

#[derive(Clone, Debug, JsonSerialize)]
struct ServiceSecretSetPayload {
    service_name: String,
    secret_name: String,
    secret: SecretEnvelopeV1,
}

type SignedServiceSecretSetRequest = SignedSoracloudRequest<ServiceSecretSetPayload>;

#[derive(Clone, Debug, JsonSerialize)]
struct ServiceSecretDeletePayload {
    service_name: String,
    secret_name: String,
}

type SignedServiceSecretDeleteRequest = SignedSoracloudRequest<ServiceSecretDeletePayload>;

#[derive(Clone, Debug, JsonSerialize)]
struct SignedBundleRequest {
    bundle: SoraDeploymentBundleV1,
    #[norito(default)]
    initial_service_configs: BTreeMap<String, Json>,
    #[norito(default)]
    initial_service_secrets: BTreeMap<String, SecretEnvelopeV1>,
    provenance: ManifestProvenance,
}

#[derive(Clone, Debug, JsonSerialize)]
struct SignedAppInfraRequest {
    #[norito(default)]
    deploy_services: Vec<SignedBundleRequest>,
    #[norito(default)]
    upgrade_services: Vec<SignedBundleRequest>,
    manifest: SoraAppInfraManifestV1,
    provenance: ManifestProvenance,
}

#[derive(Clone, Debug, JsonSerialize)]
struct RollbackPayload {
    service_name: String,
    #[norito(default)]
    target_version: Option<String>,
}

type SignedRollbackRequest = SignedSoracloudRequest<RollbackPayload>;

#[derive(Clone, Debug, JsonSerialize)]
struct RolloutAdvancePayload {
    service_name: String,
    rollout_handle: String,
    healthy: bool,
    #[norito(default)]
    promote_to_percent: Option<u8>,
    governance_tx_hash: Hash,
}

type SignedRolloutAdvanceRequest = SignedSoracloudRequest<RolloutAdvancePayload>;

#[derive(Clone, Debug, JsonSerialize)]
struct AgentDeployPayload {
    manifest: AgentApartmentManifestV1,
    lease_ticks: u64,
    #[norito(default)]
    autonomy_budget_units: Option<u64>,
}

type SignedAgentDeployRequest = SignedSoracloudRequest<AgentDeployPayload>;

#[derive(Clone, Debug, JsonSerialize)]
struct AgentLeaseRenewPayload {
    apartment_name: String,
    lease_ticks: u64,
}

type SignedAgentLeaseRenewRequest = SignedSoracloudRequest<AgentLeaseRenewPayload>;

#[derive(Clone, Debug, JsonSerialize)]
struct HfDeployPayload {
    repo_id: String,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    revision: Option<String>,
    model_name: String,
    service_name: String,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    apartment_name: Option<String>,
    storage_class: StorageClass,
    lease_term_ms: u64,
    lease_asset_definition_id: AssetDefinitionId,
    base_fee: Quantity,
}

#[derive(Clone, Debug, JsonSerialize)]
struct SignedHfDeployRequest {
    payload: HfDeployPayload,
    provenance: ManifestProvenance,
    #[norito(default)]
    generated_service_provenance: Option<ManifestProvenance>,
    #[norito(default)]
    generated_apartment_provenance: Option<ManifestProvenance>,
}

#[derive(Clone, Debug, JsonSerialize)]
struct HfLeaseLeavePayload {
    repo_id: String,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    revision: Option<String>,
    storage_class: StorageClass,
    lease_term_ms: u64,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    service_name: Option<String>,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    apartment_name: Option<String>,
}

type SignedHfLeaseLeaveRequest = SignedSoracloudRequest<HfLeaseLeavePayload>;

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
struct SignedHfLeaseRenewRequest {
    payload: HfDeployPayload,
    provenance: ManifestProvenance,
    #[norito(default)]
    generated_service_provenance: Option<ManifestProvenance>,
    #[norito(default)]
    generated_apartment_provenance: Option<ManifestProvenance>,
}

#[derive(Clone, Debug, JsonSerialize)]
struct ModelHostAdvertisePayload {
    capability: SoraModelHostCapabilityRecordV1,
}

type SignedModelHostAdvertiseRequest = SignedSoracloudRequest<ModelHostAdvertisePayload>;

#[derive(Clone, Debug, JsonSerialize)]
struct ModelHostHeartbeatPayload {
    validator_account_id: AccountId,
    heartbeat_expires_at_ms: u64,
}

type SignedModelHostHeartbeatRequest = SignedSoracloudRequest<ModelHostHeartbeatPayload>;

#[derive(Clone, Debug, JsonSerialize)]
struct ModelHostWithdrawPayload {
    validator_account_id: AccountId,
}

type SignedModelHostWithdrawRequest = SignedSoracloudRequest<ModelHostWithdrawPayload>;

#[derive(Clone, Debug, JsonSerialize)]
struct AgentRestartPayload {
    apartment_name: String,
    reason: String,
}

type SignedAgentRestartRequest = SignedSoracloudRequest<AgentRestartPayload>;

#[derive(Clone, Debug, JsonSerialize)]
struct AgentPolicyRevokePayload {
    apartment_name: String,
    capability: String,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
}

type SignedAgentPolicyRevokeRequest = SignedSoracloudRequest<AgentPolicyRevokePayload>;

#[derive(Clone, Debug, JsonSerialize)]
struct AgentWalletSpendPayload {
    apartment_name: String,
    asset_definition: String,
    amount: Quantity,
}

type SignedAgentWalletSpendRequest = SignedSoracloudRequest<AgentWalletSpendPayload>;

#[derive(Clone, Debug, JsonSerialize)]
struct AgentWalletApprovePayload {
    apartment_name: String,
    request_id: String,
}

type SignedAgentWalletApproveRequest = SignedSoracloudRequest<AgentWalletApprovePayload>;

#[derive(Clone, Debug, JsonSerialize)]
struct AgentMessageSendPayload {
    from_apartment: String,
    to_apartment: String,
    channel: String,
    payload: String,
}

type SignedAgentMessageSendRequest = SignedSoracloudRequest<AgentMessageSendPayload>;

#[derive(Clone, Debug, JsonSerialize)]
struct AgentMessageAckPayload {
    apartment_name: String,
    message_id: String,
}

type SignedAgentMessageAckRequest = SignedSoracloudRequest<AgentMessageAckPayload>;

#[derive(Clone, Debug, JsonSerialize)]
struct AgentArtifactAllowPayload {
    apartment_name: String,
    artifact_hash: String,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    provenance_hash: Option<String>,
}

type SignedAgentArtifactAllowRequest = SignedSoracloudRequest<AgentArtifactAllowPayload>;

#[derive(Clone, Debug, JsonSerialize)]
struct AgentAutonomyRunPayload {
    apartment_name: String,
    artifact_hash: String,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    provenance_hash: Option<String>,
    budget_units: u64,
    run_label: String,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    workflow_input_json: Option<String>,
}

type SignedAgentAutonomyRunRequest = SignedSoracloudRequest<AgentAutonomyRunPayload>;

#[derive(Clone, Debug, JsonSerialize)]
struct AgentAutonomyFinalizeRequest {
    apartment_name: String,
    run_id: String,
}

#[derive(Clone, Debug, JsonSerialize)]
struct TrainingJobStartPayload {
    service_name: String,
    model_name: String,
    job_id: String,
    worker_group_size: u16,
    target_steps: u32,
    checkpoint_interval_steps: u32,
    max_retries: u8,
    step_compute_units: u64,
    compute_budget_units: u64,
    storage_budget_bytes: u64,
}

type SignedTrainingJobStartRequest = SignedSoracloudRequest<TrainingJobStartPayload>;

#[derive(Clone, Debug, JsonSerialize)]
struct TrainingJobCheckpointPayload {
    service_name: String,
    job_id: String,
    completed_step: u32,
    checkpoint_size_bytes: u64,
    metrics_hash: Hash,
}

type SignedTrainingJobCheckpointRequest = SignedSoracloudRequest<TrainingJobCheckpointPayload>;

#[derive(Clone, Debug, JsonSerialize)]
struct TrainingJobRetryPayload {
    service_name: String,
    job_id: String,
    reason: String,
}

type SignedTrainingJobRetryRequest = SignedSoracloudRequest<TrainingJobRetryPayload>;

#[derive(Clone, Debug, JsonSerialize)]
struct ModelArtifactRegisterPayload {
    service_name: String,
    model_name: String,
    training_job_id: String,
    weight_artifact_hash: Hash,
    dataset_ref: String,
    training_config_hash: Hash,
    reproducibility_hash: Hash,
    provenance_attestation_hash: Hash,
}

type SignedModelArtifactRegisterRequest = SignedSoracloudRequest<ModelArtifactRegisterPayload>;

#[derive(Clone, Debug, JsonSerialize)]
struct ModelWeightRegisterPayload {
    service_name: String,
    model_name: String,
    weight_version: String,
    training_job_id: String,
    #[norito(default, skip_serializing_if = "Option::is_none")]
    parent_version: Option<String>,
    weight_artifact_hash: Hash,
    dataset_ref: String,
    training_config_hash: Hash,
    reproducibility_hash: Hash,
    provenance_attestation_hash: Hash,
}

type SignedModelWeightRegisterRequest = SignedSoracloudRequest<ModelWeightRegisterPayload>;

#[derive(Clone, Debug, JsonSerialize)]
struct ModelWeightPromotePayload {
    service_name: String,
    model_name: String,
    weight_version: String,
    gate_approved: bool,
    gate_report_hash: Hash,
}

type SignedModelWeightPromoteRequest = SignedSoracloudRequest<ModelWeightPromotePayload>;

#[derive(Clone, Debug, JsonSerialize)]
struct ModelWeightRollbackPayload {
    service_name: String,
    model_name: String,
    target_version: String,
    reason: String,
}

type SignedModelWeightRollbackRequest = SignedSoracloudRequest<ModelWeightRollbackPayload>;

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
struct UploadedModelFinalizePayload {
    service_name: String,
    model_name: String,
    model_id: String,
    artifact_id: String,
    weight_version: String,
    bundle_root: Hash,
    weight_artifact_hash: Hash,
    dataset_ref: String,
    training_config_hash: Hash,
    reproducibility_hash: Hash,
    provenance_attestation_hash: Hash,
}

#[derive(Clone, Debug, JsonSerialize)]
struct UploadedModelRegisterPayload {
    bundle: SoraUploadedModelBundleV1,
    model_name: String,
    artifact_id: String,
    weight_artifact_hash: Hash,
    dataset_ref: String,
    training_config_hash: Hash,
    reproducibility_hash: Hash,
    provenance_attestation_hash: Hash,
}

#[derive(Clone, Debug, JsonSerialize)]
struct SignedUploadedModelRegisterRequest {
    payload: UploadedModelRegisterPayload,
    bundle_provenance: ManifestProvenance,
    finalize_provenance: ManifestProvenance,
}

struct SoracloudTempDir {
    path: PathBuf,
}

impl SoracloudTempDir {
    fn new(prefix: &str) -> Result<Self> {
        Self::new_with_rng(prefix, &mut OsRng)
    }

    fn new_with_rng<R: TryCryptoRng + ?Sized>(prefix: &str, rng: &mut R) -> Result<Self> {
        for _ in 0..8 {
            let mut suffix = [0_u8; 8];
            rng.try_fill_bytes(&mut suffix).map_err(|error| {
                eyre!("Soracloud temporary directory suffix OS RNG failed: {error}")
            })?;
            let path = std::env::temp_dir().join(format!("{prefix}-{}", hex::encode(suffix)));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self { path }),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => {
                    return Err(error)
                        .wrap_err_with(|| format!("failed to create `{}`", path.display()));
                }
            }
        }
        Err(eyre!(
            "failed to allocate a unique Soracloud temporary directory"
        ))
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for SoracloudTempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn run_service_bundle_mutation(
    mode: MutationMode,
    bundle: SoraDeploymentBundleV1,
    initial_service_configs: BTreeMap<String, Json>,
    initial_service_secrets: BTreeMap<String, SecretEnvelopeV1>,
    torii_url: &str,
    api_token: Option<&str>,
    timeout_secs: u64,
    authority: &AccountId,
    key_pair: &KeyPair,
) -> Result<norito::json::Value> {
    let request = signed_bundle_request(
        bundle,
        initial_service_configs,
        initial_service_secrets,
        Some(authority),
        key_pair,
    )?;
    run_signed_service_bundle_mutation(mode, &request, torii_url, api_token, timeout_secs)
}

fn run_signed_service_bundle_mutation(
    mode: MutationMode,
    request: &SignedBundleRequest,
    torii_url: &str,
    api_token: Option<&str>,
    timeout_secs: u64,
) -> Result<norito::json::Value> {
    let service_name = request.bundle.service.service_name.to_string();
    let endpoint_path = match mode {
        MutationMode::Deploy => "v1/soracloud/deploy",
        MutationMode::Upgrade => "v1/soracloud/upgrade",
    };
    let payload =
        ControlPlane::new(torii_url, api_token, timeout_secs).post(endpoint_path, request)?;
    let (_, status_payload) =
        fetch_torii_soracloud_status(torii_url, Some(&service_name), api_token, timeout_secs)?;
    build_service_mutation_output(
        payload,
        &status_payload,
        &service_name,
        match mode {
            MutationMode::Deploy => "Deploy",
            MutationMode::Upgrade => "Upgrade",
        },
    )
}

fn run_app_infra_mutation(
    mode: MutationMode,
    request: &SignedAppInfraRequest,
    torii_url: &str,
    api_token: Option<&str>,
    timeout_secs: u64,
) -> Result<norito::json::Value> {
    let endpoint_path = match mode {
        MutationMode::Deploy => "v1/soracloud/apps/deploy",
        MutationMode::Upgrade => "v1/soracloud/apps/upgrade",
    };
    let (endpoint, mut payload) =
        post_torii_soracloud_mutation(torii_url, endpoint_path, request, api_token, timeout_secs)?;
    if let Some(root) = payload.as_object_mut() {
        root.insert(
            "app_infra_endpoint".to_owned(),
            json::Value::String(endpoint),
        );
        root.insert(
            "app_infra_manifest_hash".to_owned(),
            json::to_value(&request.manifest.manifest_hash())?,
        );
    }
    Ok(payload)
}

fn should_fallback_app_infra_to_service_level(error: &Report) -> bool {
    let detail = format!("{error:#}").to_ascii_lowercase();
    detail.contains("/v1/soracloud/apps/")
        && (detail.contains("404")
            || detail.contains("405")
            || detail.contains("not found")
            || detail.contains("unknown"))
}

fn build_app_static_site_binding_value(
    app_name: &str,
    _public_url: &str,
    publication: &AppStaticSitePublishOutput,
    static_site: &SoracloudAppStaticSiteV1,
) -> Result<Json> {
    let binding = AppStaticSiteBindingV1 {
        schema_version: APP_STATIC_SITE_BINDING_SCHEMA_VERSION_V1,
        app_name: app_name.to_owned(),
        public_url: publication.public_url.clone(),
        hostname: publication.hostname.clone(),
        mount_path: static_site.mount_path.clone(),
        index_document: APP_STATIC_SITE_INDEX_DOCUMENT.to_owned(),
        spa_fallback: true,
        manifest_digest_hex: publication.manifest_digest_hex.clone(),
        api_base_path: static_site.api_base_path.clone(),
    };
    Ok(Json::from(json::to_value(&binding).wrap_err(
        "failed to encode app static site binding JSON",
    )?))
}

fn plan_app_static_site_root_binding(
    app_name: &str,
    public_url: &str,
    static_site: Option<&SoracloudAppStaticSiteV1>,
    publication: Option<&AppStaticSitePublishOutput>,
) -> Result<Option<AppStaticSiteRootBindingPlan>> {
    match (static_site, publication) {
        (Some(static_site), Some(publication))
            if static_site.publish_mode == APP_STATIC_SITE_PUBLISH_MODE_ROOT_BINDING =>
        {
            Ok(Some(AppStaticSiteRootBindingPlan {
                target_host: publication.hostname.clone(),
                binding_value: build_app_static_site_binding_value(
                    app_name,
                    public_url,
                    publication,
                    static_site,
                )?,
            }))
        }
        _ => Ok(None),
    }
}

fn apply_app_static_site_root_binding(
    service_name: &str,
    service_manifest: &SoraServiceManifestV1,
    initial_service_configs: &mut BTreeMap<String, Json>,
    binding_plan: Option<&AppStaticSiteRootBindingPlan>,
    binding_already_attached: bool,
) -> Result<bool> {
    if initial_service_configs.contains_key(APP_STATIC_SITE_CONFIG_NAME) {
        return Err(eyre!(
            "app service `{}` initial configs may not set reserved config `{APP_STATIC_SITE_CONFIG_NAME}`",
            service_name
        ));
    }
    let Some(binding_plan) = binding_plan else {
        return Ok(false);
    };
    if binding_already_attached {
        return Ok(false);
    }
    let route_matches_static_site = service_manifest.route.as_ref().is_some_and(|route| {
        route.visibility == SoraRouteVisibilityV1::Public
            && route
                .host
                .eq_ignore_ascii_case(binding_plan.target_host.as_str())
    });
    if !route_matches_static_site {
        return Ok(false);
    }
    initial_service_configs.insert(
        APP_STATIC_SITE_CONFIG_NAME.to_owned(),
        binding_plan.binding_value.clone(),
    );
    Ok(true)
}

fn ensure_app_static_site_root_binding_attached(
    binding_plan: Option<&AppStaticSiteRootBindingPlan>,
    binding_attached: bool,
) -> Result<()> {
    if let Some(binding_plan) = binding_plan
        && !binding_attached
    {
        return Err(eyre!(
            "app static site host `{}` has no matching public service route in the app manifest",
            binding_plan.target_host
        ));
    }
    Ok(())
}

fn normalize_app_public_origin_url(public_url: &str, manifest_path: &Path) -> Result<reqwest::Url> {
    let mut public_origin = reqwest::Url::parse(public_url).wrap_err_with(|| {
        format!(
            "app manifest `{}` field `public_url` is not a valid URL: {public_url}",
            manifest_path.display()
        )
    })?;
    public_origin.set_query(None);
    public_origin.set_fragment(None);
    public_origin.set_path("/");
    if public_origin.host_str().is_none() {
        return Err(eyre!(
            "app manifest `{}` field `public_url` must include a hostname",
            manifest_path.display()
        ));
    }
    Ok(public_origin)
}

fn join_service_route_path(path_prefix: &str, route_path: &str) -> String {
    if route_path == "/" {
        return format!("{}/", path_prefix.trim_end_matches('/'));
    }
    let trimmed_prefix = path_prefix.trim_end_matches('/');
    if trimmed_prefix.is_empty() {
        return route_path.to_owned();
    }
    format!("{trimmed_prefix}/{}", route_path.trim_start_matches('/'))
}

fn service_uses_public_inrou_http_route(bundle: &SoraDeploymentBundleV1) -> bool {
    bundle.service.execution_plane == SoraServiceExecutionPlaneV1::HttpService
        && bundle.container.runtime == SoraContainerRuntimeV1::Inrou
        && bundle
            .service
            .route
            .as_ref()
            .is_some_and(|route| route.visibility == SoraRouteVisibilityV1::Public)
}

fn normalize_public_service_base_url(bundle: &SoraDeploymentBundleV1) -> Result<reqwest::Url> {
    let route = bundle.service.route.as_ref().ok_or_else(|| {
        eyre!(
            "service `{}` does not declare a public route",
            bundle.service.service_name
        )
    })?;
    let scheme = match route.tls_mode {
        SoraTlsModeV1::Disabled => "http",
        SoraTlsModeV1::Optional | SoraTlsModeV1::Required => "https",
    };
    let mut base_url = reqwest::Url::parse(&format!("{scheme}://{}", route.host))
        .wrap_err_with(|| format!("invalid public route host `{}`", route.host))?;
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
    Ok(base_url)
}

fn sorafs_cid_host_suffix_for_hostname(hostname: &str) -> String {
    let hostname = hostname.trim().trim_end_matches('.').to_ascii_lowercase();
    if hostname == "taira.sora.org" || hostname.ends_with(".taira.sora.org") {
        return "sorafs.taira.sora.org".to_owned();
    }
    if hostname == "sora.org" || hostname.ends_with(".sora.org") {
        return "sorafs.sora.org".to_owned();
    }
    if let Some((_, suffix)) = hostname.split_once('.') {
        return format!("sorafs.{suffix}");
    }
    format!("sorafs.{hostname}")
}

fn fetch_existing_public_service_discovery_registry(
    torii_url: &str,
    service_name: &str,
    api_token: Option<&str>,
    timeout_secs: u64,
) -> Result<Option<SoracloudPublicServiceDiscoveryRegistryV1>> {
    let service_name = service_name
        .trim()
        .parse::<Name>()
        .map(|name| name.to_string())
        .wrap_err("invalid --service-name")?;
    let mut endpoint = torii_endpoint(torii_url, "v1/soracloud/service/config/status")?;
    {
        let mut query = endpoint.query_pairs_mut();
        query.append_pair("service_name", service_name.as_str());
        query.append_pair("config_name", PUBLIC_SERVICE_DISCOVERY_CONFIG_NAME);
    }
    let (_, status, body) = send_torii_soracloud_authenticated_get(
        endpoint,
        api_token,
        timeout_secs,
        "failed to build HTTP client for public service discovery config status",
        "failed to read Torii public discovery config status response body",
    )?;
    if status == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !status.is_success() {
        let body_text = String::from_utf8_lossy(&body);
        return Err(eyre!(
            "Torii /v1/soracloud/service/config/status returned {} while loading `{}`: {}",
            status,
            PUBLIC_SERVICE_DISCOVERY_CONFIG_NAME,
            body_text
        ));
    }
    let payload: norito::json::Value = json::from_slice(&body)
        .wrap_err("failed to decode Torii public discovery config status JSON payload")?;
    let Some(entry) = payload
        .get("configs")
        .and_then(norito::json::Value::as_array)
        .and_then(|configs| configs.first())
    else {
        return Ok(None);
    };
    let value_json = entry
        .get("value_json")
        .cloned()
        .ok_or_else(|| eyre!("public discovery config payload is missing value_json"))?;
    let registry: SoracloudPublicServiceDiscoveryRegistryV1 = json::from_value(value_json)
        .wrap_err("failed to decode public service discovery registry JSON")?;
    Ok(Some(registry))
}

fn encode_sorafs_manifest_for_storage(manifest: &ManifestV1) -> Result<(Vec<u8>, blake3::Hash)> {
    let manifest_bytes = manifest
        .encode()
        .wrap_err("failed to encode SoraFS manifest")?;
    let manifest_digest = blake3::hash(&manifest_bytes);
    Ok((manifest_bytes, manifest_digest))
}

fn sign_soracloud_payload(key_pair: &KeyPair, payload: &[u8]) -> Result<Signature> {
    Signature::try_new(key_pair.private_key(), payload)
        .wrap_err("failed to sign Soracloud CLI payload")
}

fn signed_manifest_provenance(key_pair: &KeyPair, payload: &[u8]) -> Result<ManifestProvenance> {
    Ok(ManifestProvenance {
        signer: key_pair.public_key().clone(),
        signature: sign_soracloud_payload(key_pair, payload)?,
    })
}

fn attach_sorafs_release_governance(
    mut manifest: ManifestV1,
    key_pair: &KeyPair,
) -> Result<ManifestV1> {
    let release_nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
        .to_string();
    manifest.metadata.push(MetadataEntry {
        key: "soracloud.release_nonce_unix_nanos".to_owned(),
        value: release_nonce,
    });
    let (_unsigned_manifest_bytes, unsigned_manifest_digest) =
        encode_sorafs_manifest_for_storage(&manifest)?;
    let (_, signer_bytes) = key_pair
        .public_key()
        .try_to_bytes()
        .wrap_err("SoraFS release governance signer public key is malformed")?;
    let signer: [u8; 32] = signer_bytes.try_into().map_err(|_| {
        eyre!(
            "SoraFS release governance proof requires a 32-byte Ed25519 public key, got {} bytes",
            signer_bytes.len()
        )
    })?;
    let signature = sign_soracloud_payload(key_pair, unsigned_manifest_digest.as_bytes())?;
    manifest.governance = GovernanceProofs {
        council_signatures: vec![CouncilSignature {
            signer,
            signature: signature.payload().to_vec(),
        }],
    };
    Ok(manifest)
}

fn sorafs_pin_manifest_registered(client: &Client, manifest_digest_hex: &str) -> Result<bool> {
    let response = client
        .get_sorafs_pin_manifest(manifest_digest_hex)
        .wrap_err_with(|| {
            format!("failed to query SoraFS pin registry for {manifest_digest_hex}")
        })?;
    match response.status() {
        iroha::http::StatusCode::OK => Ok(true),
        iroha::http::StatusCode::NOT_FOUND => Ok(false),
        status => Err(eyre!(
            "failed to query SoraFS pin registry for {manifest_digest_hex}: {} {}",
            status,
            std::str::from_utf8(response.body()).unwrap_or("")
        )),
    }
}

fn wait_for_sorafs_pin_manifest(
    client: &Client,
    manifest_digest_hex: &str,
    description: &str,
    timeout_secs: u64,
) -> Result<()> {
    let timeout = Duration::from_secs(timeout_secs.max(1));
    let deadline = Instant::now() + timeout;
    loop {
        if sorafs_pin_manifest_registered(client, manifest_digest_hex)? {
            return Ok(());
        }
        let now = Instant::now();
        if now >= deadline {
            return Err(eyre!(
                "timed out waiting for {description} pin registry record {manifest_digest_hex}"
            ));
        }
        std::thread::sleep((deadline - now).min(Duration::from_secs(2)));
    }
}

fn register_sorafs_pin_manifest_and_wait(
    client: &Client,
    args: iroha::client::SorafsPinRegisterArgs<'_>,
    manifest_digest_hex: &str,
    description: &str,
    timeout_secs: u64,
) -> Result<()> {
    if sorafs_pin_manifest_registered(client, manifest_digest_hex)? {
        return Ok(());
    }
    client
        .post_sorafs_pin_register(args)
        .wrap_err_with(|| format!("failed to register {description} manifest"))?;
    wait_for_sorafs_pin_manifest(client, manifest_digest_hex, description, timeout_secs)
}

fn sorafs_pin_retention_epoch() -> Result<u64> {
    let current_epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .wrap_err("system clock is before the Unix epoch")?
        .as_secs();
    current_epoch
        .checked_add(SORAFS_DEFAULT_PIN_RETENTION_EPOCHS)
        .ok_or_else(|| eyre!("SoraFS pin retention epoch overflow"))
}

struct PreparedSorafsArtifact {
    content_cid: String,
    manifest_bytes: Vec<u8>,
    manifest_digest_hex: String,
    submitted_epoch: u64,
}

fn prepare_sorafs_artifact(
    plan: &CarBuildPlan,
    payload: &[u8],
    car_description: &str,
    manifest_description: &str,
    key_pair: &KeyPair,
) -> Result<PreparedSorafsArtifact> {
    let descriptor = chunker_registry::default_descriptor();
    let writer = CarWriter::new(plan, payload)
        .wrap_err_with(|| format!("failed to prepare {car_description} CAR writer"))?;
    let mut sink = io::sink();
    let car_stats = writer
        .write_to(&mut sink)
        .wrap_err_with(|| format!("failed to compute {car_description} CAR metadata"))?;
    let root_cid = car_stats
        .root_cids
        .first()
        .cloned()
        .ok_or_else(|| eyre!("{car_description} CAR planning produced no root CID"))?;
    let chunk_digest_sha3_256 = compute_chunk_digest_sha3(&plan.chunks);
    let (submitted_epoch, retention_epoch) = sorafs_pin_epoch_window()?;
    let manifest = ManifestBuilder::new()
        .root_cid(root_cid)
        .dag_codec(DagCodecId(car_stats.dag_codec))
        .chunking_profile(ChunkingProfileV1::from_descriptor(descriptor))
        .chunk_digest_sha3_256(chunk_digest_sha3_256)
        .por_root(
            compute_por_root(payload, plan)
                .wrap_err_with(|| format!("failed to compute {manifest_description} PoR root"))?,
        )
        .content_length(plan.content_length)
        .car_digest(*car_stats.car_archive_digest.as_bytes())
        .car_size(car_stats.car_size)
        .pin_policy(PinPolicy {
            min_replicas: 3,
            storage_class: ManifestStorageClass::Hot,
            retention_epoch,
        })
        .governance(GovernanceProofs::default())
        .build()
        .wrap_err_with(|| format!("failed to build {manifest_description} manifest"))?;
    let manifest = attach_sorafs_release_governance(manifest, key_pair)
        .wrap_err_with(|| format!("failed to attach {manifest_description} governance proof"))?;
    let (manifest_bytes, _stored_manifest_digest) =
        encode_sorafs_manifest_for_storage(&manifest)
            .wrap_err_with(|| format!("failed to encode {manifest_description} manifest"))?;
    let manifest_digest = manifest.digest().wrap_err_with(|| {
        format!("failed to compute {manifest_description} canonical manifest digest")
    })?;
    Ok(PreparedSorafsArtifact {
        content_cid: encode_content_cid(&manifest.root_cid),
        manifest_bytes,
        manifest_digest_hex: hex::encode(manifest_digest.as_bytes()),
        submitted_epoch,
    })
}

fn register_prepared_sorafs_artifact(
    prepared: &PreparedSorafsArtifact,
    description: &str,
    torii_url: &str,
    authority: &AccountId,
    key_pair: &KeyPair,
    timeout_secs: u64,
) -> Result<()> {
    let mut client_config = soracloud_submission_config()?;
    client_config.torii_api_url = url::Url::parse(torii_url)
        .wrap_err_with(|| format!("invalid --torii-url `{torii_url}`"))?;
    client_config.torii_request_timeout = Duration::from_secs(timeout_secs.max(1));
    client_config.account = authority.clone();
    client_config.key_pair = key_pair.clone();
    register_sorafs_pin_manifest_and_wait(
        &Client::new(client_config),
        iroha::client::SorafsPinRegisterArgs {
            manifest_payload: &prepared.manifest_bytes,
            submitted_epoch: prepared.submitted_epoch,
            alias: None,
            successor_of: None,
        },
        &prepared.manifest_digest_hex,
        description,
        timeout_secs,
    )
}

fn publish_public_service_discovery(
    bundle: &SoraDeploymentBundleV1,
    torii_url: &str,
    authority: &AccountId,
    key_pair: &KeyPair,
    timeout_secs: u64,
) -> Result<(
    SoracloudPublicServiceDiscoveryV1,
    PublicServiceDiscoveryPublishOutput,
)> {
    let base_url = normalize_public_service_base_url(bundle)?;
    let route = bundle.service.route.as_ref().ok_or_else(|| {
        eyre!(
            "service `{}` does not declare a route",
            bundle.service.service_name
        )
    })?;
    let healthcheck_path = bundle.container.lifecycle.healthcheck_path.clone();
    let healthcheck_url = healthcheck_path.as_ref().map(|path| {
        let mut url = base_url.clone();
        url.set_path(&join_service_route_path(route.path_prefix.as_str(), path));
        url.set_query(None);
        url.set_fragment(None);
        url.to_string()
    });

    let tempdir = SoracloudTempDir::new("iroha-public-service-discovery")
        .wrap_err("failed to create temporary public discovery dir")?;
    let discovery_stub = SoracloudPublicServiceDiscoveryV1 {
        schema_version: PUBLIC_SERVICE_DISCOVERY_SCHEMA_VERSION_V1,
        service_name: bundle.service.service_name.to_string(),
        service_version: bundle.service.service_version.clone(),
        execution_plane: format!("{:?}", bundle.service.execution_plane),
        runtime: format!("{:?}", bundle.container.runtime),
        route_host: route.host.clone(),
        path_prefix: route.path_prefix.clone(),
        base_url: base_url.to_string(),
        healthcheck_path: healthcheck_path.clone(),
        healthcheck_url: healthcheck_url.clone(),
        service_manifest_hash: bundle.service_manifest_hash(),
        container_manifest_hash: bundle.container_manifest_hash(),
        deployment_bundle_hash: Hash::new(Encode::encode(bundle)),
        content_cid: String::new(),
        public_discovery_url: String::new(),
        public_discovery_cid_host_url: String::new(),
        manifest_digest_hex: String::new(),
        manifest_id_hex: None,
    };
    write_json(
        &tempdir.path().join(PUBLIC_SERVICE_DISCOVERY_INDEX_DOCUMENT),
        &discovery_stub,
    )
    .wrap_err("failed to write public discovery document")?;

    let descriptor = chunker_registry::default_descriptor();
    let (plan, payload) =
        CarBuildPlan::from_directory_with_profile(tempdir.path(), descriptor.profile).map_err(
            |err| {
                eyre!(
                    "failed to package public discovery `{}`: {err}",
                    tempdir.path().display()
                )
            },
        )?;
    let writer = CarWriter::new(&plan, &payload)
        .wrap_err("failed to prepare public discovery CAR writer")?;
    let mut sink = io::sink();
    let car_stats = writer
        .write_to(&mut sink)
        .wrap_err("failed to compute public discovery CAR metadata")?;
    let root_cid = car_stats
        .root_cids
        .first()
        .cloned()
        .ok_or_else(|| eyre!("public discovery CAR planning produced no root CID"))?;
    let car_archive_digest = *car_stats.car_archive_digest.as_bytes();
    let chunk_digest_sha3_256 = compute_chunk_digest_sha3(&plan.chunks);
    let retention_epoch = sorafs_pin_retention_epoch()?;
    let manifest = ManifestBuilder::new()
        .root_cid(root_cid)
        .dag_codec(DagCodecId(car_stats.dag_codec))
        .chunking_profile(ChunkingProfileV1::from_descriptor(descriptor))
        .chunk_digest_sha3_256(chunk_digest_sha3_256)
        .por_root(
            compute_por_root(&payload, &plan)
                .wrap_err("failed to compute public discovery PoR root")?,
        )
        .content_length(plan.content_length)
        .car_digest(car_archive_digest)
        .car_size(car_stats.car_size)
        .pin_policy(PinPolicy {
            min_replicas: 3,
            storage_class: ManifestStorageClass::Hot,
            retention_epoch,
        })
        .governance(GovernanceProofs::default())
        .build()
        .wrap_err("failed to build public discovery manifest")?;
    let manifest = attach_sorafs_release_governance(manifest, key_pair)
        .wrap_err("failed to attach public discovery governance proof")?;
    let (manifest_bytes, _stored_manifest_digest) =
        encode_sorafs_manifest_for_storage(&manifest)
            .wrap_err("failed to encode public discovery manifest")?;
    let manifest_digest = manifest
        .digest()
        .wrap_err("failed to compute public discovery canonical manifest digest")?;
    let manifest_digest_hex = hex::encode(manifest_digest.as_bytes());
    let mut client_config = soracloud_submission_config()?;
    client_config.torii_api_url = url::Url::parse(torii_url)
        .wrap_err_with(|| format!("invalid --torii-url `{torii_url}`"))?;
    client_config.torii_request_timeout = Duration::from_secs(timeout_secs.max(1));
    client_config.account = authority.clone();
    client_config.key_pair = key_pair.clone();
    let client = Client::new(client_config);
    register_sorafs_pin_manifest_and_wait(
        &client,
        iroha::client::SorafsPinRegisterArgs {
            manifest_payload: &manifest_bytes,
            alias: None,
            successor_of: None,
        },
        &manifest_digest_hex,
        "public discovery",
        key_pair,
    )?;
    register_prepared_sorafs_artifact(
        &published,
        "public discovery",
        torii_url,
        authority,
        key_pair,
        timeout_secs,
    )?;
    let manifest_id_hex = None;
    let content_cid = published.content_cid;
    let manifest_digest_hex = published.manifest_digest_hex;
    let mut public_discovery_url = base_url.clone();
    public_discovery_url.set_path(&format!(
        "/sorafs/cid/{content_cid}/{PUBLIC_SERVICE_DISCOVERY_INDEX_DOCUMENT}"
    ));
    let cid_host_suffix = sorafs_cid_host_suffix_for_hostname(route.host.as_str());
    let public_discovery_cid_host_url = format!(
        "https://{content_cid}.{cid_host_suffix}/{PUBLIC_SERVICE_DISCOVERY_INDEX_DOCUMENT}"
    );

    let discovery = SoracloudPublicServiceDiscoveryV1 {
        content_cid: content_cid.clone(),
        public_discovery_url: public_discovery_url.to_string(),
        public_discovery_cid_host_url: public_discovery_cid_host_url.clone(),
        manifest_digest_hex: manifest_digest_hex.clone(),
        manifest_id_hex: manifest_id_hex.clone(),
        ..discovery_stub
    };
    let output = PublicServiceDiscoveryPublishOutput {
        service_name: discovery.service_name.clone(),
        service_version: discovery.service_version.clone(),
        route_host: discovery.route_host.clone(),
        base_url: discovery.base_url.clone(),
        healthcheck_url: discovery.healthcheck_url.clone(),
        content_cid,
        public_discovery_url: public_discovery_url.to_string(),
        public_discovery_cid_host_url,
        manifest_digest_hex,
        manifest_id_hex,
    };
    Ok((discovery, output))
}

fn attach_public_service_discovery_config(
    bundle: &SoraDeploymentBundleV1,
    initial_service_configs: &mut BTreeMap<String, Json>,
    torii_url: &str,
    api_token: Option<&str>,
    timeout_secs: u64,
    authority: &AccountId,
    key_pair: &KeyPair,
) -> Result<Option<PublicServiceDiscoveryPublishOutput>> {
    if initial_service_configs.contains_key(PUBLIC_SERVICE_DISCOVERY_CONFIG_NAME) {
        return Err(eyre!(
            "service `{}` initial configs may not set reserved config `{PUBLIC_SERVICE_DISCOVERY_CONFIG_NAME}`",
            bundle.service.service_name
        ));
    }
    if !service_uses_public_inrou_http_route(bundle) {
        return Ok(None);
    }

    let existing_registry = fetch_existing_public_service_discovery_registry(
        torii_url,
        bundle.service.service_name.as_ref(),
        api_token,
        timeout_secs,
    )?;
    let (discovery, publication) =
        publish_public_service_discovery(bundle, torii_url, authority, key_pair, timeout_secs)?;
    let mut revisions = existing_registry
        .as_ref()
        .map(|registry| registry.revisions.clone())
        .unwrap_or_default();
    revisions.insert(discovery.service_version.clone(), discovery.clone());
    let registry = SoracloudPublicServiceDiscoveryRegistryV1 {
        schema_version: PUBLIC_SERVICE_DISCOVERY_SCHEMA_VERSION_V1,
        service_name: discovery.service_name.clone(),
        current_version: discovery.service_version.clone(),
        revisions,
    };
    initial_service_configs.insert(
        PUBLIC_SERVICE_DISCOVERY_CONFIG_NAME.to_owned(),
        Json::from(
            json::to_value(&registry)
                .wrap_err("failed to encode public service discovery registry JSON")?,
        ),
    );
    Ok(Some(publication))
}

fn publish_app_static_site(
    app_manifest: &SoracloudAppManifestV1,
    manifest_dir: &Path,
    static_site: &SoracloudAppStaticSiteV1,
    torii_url: &str,
    authority: &AccountId,
    key_pair: &KeyPair,
    timeout_secs: u64,
) -> Result<AppStaticSitePublishOutput> {
    let planned =
        plan_app_static_site_publication(app_manifest, manifest_dir, static_site, key_pair)?;
    let dist_dir = resolve_manifest_path(manifest_dir, &static_site.dist_dir);
    let descriptor = chunker_registry::default_descriptor();
    let (plan, payload) = CarBuildPlan::from_directory_with_profile(&dist_dir, descriptor.profile)
        .map_err(|err| {
            eyre!(
                "failed to package static site `{}`: {err}",
                dist_dir.display()
            )
        })?;
    let writer = CarWriter::new(&plan, &payload).wrap_err("failed to prepare site CAR writer")?;
    let mut sink = io::sink();
    let car_stats = writer
        .write_to(&mut sink)
        .wrap_err("failed to compute site CAR metadata")?;
    let root_cid = car_stats
        .root_cids
        .first()
        .cloned()
        .ok_or_else(|| eyre!("site CAR planning produced no root CID"))?;
    let car_archive_digest = *car_stats.car_archive_digest.as_bytes();
    let chunk_digest_sha3_256 = compute_chunk_digest_sha3(&plan.chunks);
    let retention_epoch = sorafs_pin_retention_epoch()?;
    let manifest = ManifestBuilder::new()
        .root_cid(root_cid)
        .dag_codec(DagCodecId(car_stats.dag_codec))
        .chunking_profile(ChunkingProfileV1::from_descriptor(descriptor))
        .chunk_digest_sha3_256(chunk_digest_sha3_256)
        .por_root(
            compute_por_root(&payload, &plan)
                .wrap_err("failed to compute app static site PoR root")?,
        )
        .content_length(plan.content_length)
        .car_digest(car_archive_digest)
        .car_size(car_stats.car_size)
        .pin_policy(PinPolicy {
            min_replicas: 3,
            storage_class: ManifestStorageClass::Hot,
            retention_epoch,
        })
        .governance(GovernanceProofs::default())
        .build()
        .wrap_err("failed to build app static site manifest")?;
    let manifest = attach_sorafs_release_governance(manifest, key_pair)
        .wrap_err("failed to attach app static site governance proof")?;
    let (manifest_bytes, _stored_manifest_digest) =
        encode_sorafs_manifest_for_storage(&manifest)
            .wrap_err("failed to encode app static site manifest")?;
    let manifest_digest = manifest
        .digest()
        .wrap_err("failed to compute app static site canonical manifest digest")?;
    let manifest_digest_hex = hex::encode(manifest_digest.as_bytes());
    let mut client_config = soracloud_submission_config()?;
    client_config.torii_api_url = url::Url::parse(torii_url)
        .wrap_err_with(|| format!("invalid --torii-url `{torii_url}`"))?;
    client_config.torii_request_timeout = Duration::from_secs(timeout_secs.max(1));
    client_config.account = authority.clone();
    client_config.key_pair = key_pair.clone();
    let client = Client::new(client_config);
    register_sorafs_pin_manifest_and_wait(
        &client,
        iroha::client::SorafsPinRegisterArgs {
            manifest_payload: &manifest_bytes,
            alias: None,
            successor_of: None,
        },
        &manifest_digest_hex,
        "app static site",
        torii_url,
        authority,
        key_pair,
        timeout_secs,
    )?;

    Ok(AppStaticSitePublishOutput {
        manifest_id_hex: None,
        ..planned
    })
}

fn plan_app_static_site_publication(
    app_manifest: &SoracloudAppManifestV1,
    manifest_dir: &Path,
    static_site: &SoracloudAppStaticSiteV1,
    key_pair: &KeyPair,
) -> Result<AppStaticSitePublishOutput> {
    if static_site.mount_path != "/" {
        return Err(eyre!(
            "app static site mount_path `{}` is not supported yet; only `/` is supported for published app static sites",
            static_site.mount_path
        ));
    }

    let mut public_url = reqwest::Url::parse(&app_manifest.public_url).wrap_err_with(|| {
        format!(
            "app manifest field `public_url` is not a valid URL: {}",
            app_manifest.public_url
        )
    })?;
    if public_url.path() != "/" {
        return Err(eyre!(
            "app manifest field `public_url` must target the host origin when static_site is enabled; got path `{}`",
            public_url.path()
        ));
    }
    public_url.set_query(None);
    public_url.set_fragment(None);
    let hostname = public_url
        .host_str()
        .ok_or_else(|| eyre!("app manifest field `public_url` must include a hostname"))?
        .trim()
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if hostname.is_empty() {
        return Err(eyre!(
            "app manifest field `public_url` resolved to an empty hostname"
        ));
    }

    let dist_dir = resolve_manifest_path(manifest_dir, &static_site.dist_dir);
    let metadata = fs::metadata(&dist_dir).wrap_err_with(|| {
        format!(
            "failed to access app static site dist_dir `{}`",
            dist_dir.display()
        )
    })?;
    if !metadata.is_dir() {
        return Err(eyre!(
            "app static site dist_dir `{}` must be a directory",
            dist_dir.display()
        ));
    }

    let descriptor = chunker_registry::default_descriptor();
    let (plan, payload) = CarBuildPlan::from_directory_with_profile(&dist_dir, descriptor.profile)
        .map_err(|err| {
            eyre!(
                "failed to package static site `{}`: {err}",
                dist_dir.display()
            )
        })?;
    let published = prepare_sorafs_artifact(&plan, &payload, "site", "app static site", key_pair)?;
    let mut cid_gateway_url = public_url.clone();
    cid_gateway_url.set_path(&format!("/sorafs/cid/{}", published.content_cid));

    Ok(AppStaticSitePublishOutput {
        hostname,
        public_url: public_url.to_string(),
        cid_gateway_url: cid_gateway_url.to_string(),
        content_cid: published.content_cid,
        manifest_digest_hex: published.manifest_digest_hex,
        manifest_id_hex: None,
    })
}

struct PublishedSorafsArtifact {
    content_cid: String,
    manifest_digest_hex: String,
    manifest_id_hex: Option<String>,
}

fn publish_sorafs_artifact_plan(
    plan: CarBuildPlan,
    payload: Vec<u8>,
    description: &str,
    torii_url: &str,
    authority: &AccountId,
    key_pair: &KeyPair,
    timeout_secs: u64,
) -> Result<PublishedSorafsArtifact> {
    let prepared = prepare_sorafs_artifact(&plan, &payload, description, description, key_pair)?;
    register_prepared_sorafs_artifact(
        &prepared,
        description,
        torii_url,
        authority,
        key_pair,
        timeout_secs,
    )?;
    Ok(PublishedSorafsArtifact {
        content_cid: prepared.content_cid,
        manifest_digest_hex: prepared.manifest_digest_hex,
        manifest_id_hex: None,
    })
}

fn publish_sorafs_directory_artifact(
    input_dir: &Path,
    description: &str,
    torii_url: &str,
    authority: &AccountId,
    key_pair: &KeyPair,
    timeout_secs: u64,
) -> Result<PublishedSorafsDirectoryArtifact> {
    let metadata = fs::metadata(input_dir)
        .wrap_err_with(|| format!("failed to access {description} `{}`", input_dir.display()))?;
    if !metadata.is_dir() {
        return Err(eyre!(
            "{description} `{}` must be a directory",
            input_dir.display()
        ));
    }

    let descriptor = chunker_registry::default_descriptor();
    let (plan, payload) = CarBuildPlan::from_directory_with_profile(input_dir, descriptor.profile)
        .map_err(|err| {
            eyre!(
                "failed to package {description} `{}`: {err}",
                input_dir.display()
            )
        })?;
    let writer = CarWriter::new(&plan, &payload)
        .wrap_err_with(|| format!("failed to prepare {description} CAR writer"))?;
    let mut sink = io::sink();
    let car_stats = writer
        .write_to(&mut sink)
        .wrap_err_with(|| format!("failed to compute {description} CAR metadata"))?;
    let root_cid = car_stats
        .root_cids
        .first()
        .cloned()
        .ok_or_else(|| eyre!("{description} CAR planning produced no root CID"))?;
    let car_archive_digest = *car_stats.car_archive_digest.as_bytes();
    let chunk_digest_sha3_256 = compute_chunk_digest_sha3(&plan.chunks);
    let retention_epoch = sorafs_pin_retention_epoch()?;
    let manifest = ManifestBuilder::new()
        .root_cid(root_cid)
        .dag_codec(DagCodecId(car_stats.dag_codec))
        .chunking_profile(ChunkingProfileV1::from_descriptor(descriptor))
        .chunk_digest_sha3_256(chunk_digest_sha3_256)
        .por_root(
            compute_por_root(&payload, &plan)
                .wrap_err_with(|| format!("failed to compute {description} PoR root"))?,
        )
        .content_length(plan.content_length)
        .car_digest(car_archive_digest)
        .car_size(car_stats.car_size)
        .pin_policy(PinPolicy {
            min_replicas: 3,
            storage_class: ManifestStorageClass::Hot,
            retention_epoch,
        })
        .governance(GovernanceProofs::default())
        .build()
        .wrap_err_with(|| format!("failed to build {description} manifest"))?;
    let manifest = attach_sorafs_release_governance(manifest, key_pair)
        .wrap_err_with(|| format!("failed to attach {description} governance proof"))?;
    let (manifest_bytes, _stored_manifest_digest) =
        encode_sorafs_manifest_for_storage(&manifest)
            .wrap_err_with(|| format!("failed to encode {description} manifest"))?;
    let manifest_digest = manifest
        .digest()
        .wrap_err_with(|| format!("failed to compute {description} canonical manifest digest"))?;
    let manifest_digest_hex = hex::encode(manifest_digest.as_bytes());
    let mut client_config = soracloud_submission_config()?;
    client_config.torii_api_url = url::Url::parse(torii_url)
        .wrap_err_with(|| format!("invalid --torii-url `{torii_url}`"))?;
    client_config.torii_request_timeout = Duration::from_secs(timeout_secs.max(1));
    client_config.account = authority.clone();
    client_config.key_pair = key_pair.clone();
    let client = Client::new(client_config);
    register_sorafs_pin_manifest_and_wait(
        &client,
        iroha::client::SorafsPinRegisterArgs {
            manifest_payload: &manifest_bytes,
            alias: None,
            successor_of: None,
        },
        &manifest_digest_hex,
        description,
        torii_url,
        authority,
        key_pair,
        timeout_secs,
    )?;
    Ok(PublishedSorafsDirectoryArtifact {
        content_cid: published.content_cid,
        manifest_digest_hex: published.manifest_digest_hex,
        manifest_id_hex: published.manifest_id_hex,
    })
}

fn publish_sorafs_file_artifact(
    input_file: &Path,
    description: &str,
    torii_url: &str,
    authority: &AccountId,
    key_pair: &KeyPair,
    timeout_secs: u64,
) -> Result<PublishedSorafsFileArtifact> {
    let metadata = fs::metadata(input_file)
        .wrap_err_with(|| format!("failed to access {description} `{}`", input_file.display()))?;
    if !metadata.is_file() {
        return Err(eyre!(
            "{description} `{}` must be a file",
            input_file.display()
        ));
    }
    let payload = fs::read(input_file)
        .wrap_err_with(|| format!("failed to read {description} `{}`", input_file.display()))?;
    let payload_hash = Hash::new(&payload);
    let descriptor = chunker_registry::default_descriptor();
    let plan =
        CarBuildPlan::single_file_with_profile(&payload, descriptor.profile).map_err(|err| {
            eyre!(
                "failed to package {description} `{}`: {err}",
                input_file.display()
            )
        })?;
    let writer = CarWriter::new(&plan, &payload)
        .wrap_err_with(|| format!("failed to prepare {description} CAR writer"))?;
    let mut sink = io::sink();
    let car_stats = writer
        .write_to(&mut sink)
        .wrap_err_with(|| format!("failed to compute {description} CAR metadata"))?;
    let root_cid = car_stats
        .root_cids
        .first()
        .cloned()
        .ok_or_else(|| eyre!("{description} CAR planning produced no root CID"))?;
    let car_archive_digest = *car_stats.car_archive_digest.as_bytes();
    let chunk_digest_sha3_256 = compute_chunk_digest_sha3(&plan.chunks);
    let retention_epoch = sorafs_pin_retention_epoch()?;
    let manifest = ManifestBuilder::new()
        .root_cid(root_cid)
        .dag_codec(DagCodecId(car_stats.dag_codec))
        .chunking_profile(ChunkingProfileV1::from_descriptor(descriptor))
        .chunk_digest_sha3_256(chunk_digest_sha3_256)
        .por_root(
            compute_por_root(&payload, &plan)
                .wrap_err_with(|| format!("failed to compute {description} PoR root"))?,
        )
        .content_length(plan.content_length)
        .car_digest(car_archive_digest)
        .car_size(car_stats.car_size)
        .pin_policy(PinPolicy {
            min_replicas: 3,
            storage_class: ManifestStorageClass::Hot,
            retention_epoch,
        })
        .governance(GovernanceProofs::default())
        .build()
        .wrap_err_with(|| format!("failed to build {description} manifest"))?;
    let manifest = attach_sorafs_release_governance(manifest, key_pair)
        .wrap_err_with(|| format!("failed to attach {description} governance proof"))?;
    let (manifest_bytes, _stored_manifest_digest) =
        encode_sorafs_manifest_for_storage(&manifest)
            .wrap_err_with(|| format!("failed to encode {description} manifest"))?;
    let manifest_digest = manifest
        .digest()
        .wrap_err_with(|| format!("failed to compute {description} canonical manifest digest"))?;
    let manifest_digest_hex = hex::encode(manifest_digest.as_bytes());

    let mut client_config = soracloud_submission_config()?;
    client_config.torii_api_url = url::Url::parse(torii_url)
        .wrap_err_with(|| format!("invalid --torii-url `{torii_url}`"))?;
    client_config.torii_request_timeout = Duration::from_secs(timeout_secs.max(1));
    client_config.account = authority.clone();
    client_config.key_pair = key_pair.clone();
    let client = Client::new(client_config);
    register_sorafs_pin_manifest_and_wait(
        &client,
        iroha::client::SorafsPinRegisterArgs {
            manifest_payload: &manifest_bytes,
            alias: None,
            successor_of: None,
        },
        &manifest_digest_hex,
        description,
        torii_url,
        authority,
        key_pair,
        timeout_secs,
    )?;
    Ok(PublishedSorafsFileArtifact {
        content_cid: published.content_cid,
        manifest_digest_hex: published.manifest_digest_hex,
        manifest_id_hex: published.manifest_id_hex,
        payload_hash,
    })
}

fn inrou_member_path(path: &str) -> Result<String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err(eyre!("Inrou guest image member path must not be empty"));
    }
    trimmed
        .strip_prefix("/inrou/")
        .filter(|relative| !relative.is_empty())
        .map(ToOwned::to_owned)
        .ok_or_else(|| {
            eyre!(
                "Inrou guest image path `{path}` must live under `/inrou/` so it can hydrate from the published guest-image artifact"
            )
        })
}

fn validate_local_inrou_member(inrou_dir: &Path, member_path: &str) -> Result<String> {
    let relative_member = inrou_member_path(member_path)?;
    let local_path = inrou_dir.join(&relative_member);
    let metadata = fs::metadata(&local_path).wrap_err_with(|| {
        format!(
            "missing Inrou guest image member `{member_path}` at `{}`; stage real guest images before release",
            local_path.display()
        )
    })?;
    if !metadata.is_file() {
        return Err(eyre!(
            "Inrou guest image member `{member_path}` resolved to `{}` but it is not a file",
            local_path.display()
        ));
    }
    Ok(relative_member)
}

fn publish_inrou_guest_image_artifacts(
    service_workspace_dir: Option<&Path>,
    bundle: &mut SoraDeploymentBundleV1,
    torii_url: &str,
    authority: &AccountId,
    key_pair: &KeyPair,
    timeout_secs: u64,
) -> Result<Vec<InrouGuestImageArtifactPublishOutput>> {
    if bundle.service.execution_plane != SoraServiceExecutionPlaneV1::HttpService
        || bundle.container.runtime != SoraContainerRuntimeV1::Inrou
    {
        return Ok(Vec::new());
    }

    let Some(inrou) = bundle.container.inrou.as_mut() else {
        return Ok(Vec::new());
    };
    let service_name = bundle.service.service_name.to_string();
    let workspace_dir = service_workspace_dir.ok_or_else(|| {
        eyre!(
            "service `{service_name}` uses Inrou but its container and service manifests are not in a shared workspace directory"
        )
    })?;
    let inrou_dir = workspace_dir.join("inrou");

    let mut outputs = Vec::new();
    let guest_isas = inrou.guest_images.keys().copied().collect::<Vec<_>>();
    for guest_isa in guest_isas {
        let image = inrou
            .guest_images
            .get(&guest_isa)
            .expect("guest image exists while publishing");
        let mut member_paths = vec![
            inrou_member_path(&image.kernel_image_path)?,
            inrou_member_path(&image.rootfs_image_path)?,
        ];
        if let Some(initrd_image_path) = image.initrd_image_path.as_deref() {
            member_paths.push(inrou_member_path(initrd_image_path)?);
        }
        let distribution = image.distribution.clone();
        if let Some(mut published_artifact) = image.published_artifact.clone() {
            published_artifact.distribution = distribution.clone();
            let image = inrou
                .guest_images
                .get_mut(&guest_isa)
                .expect("guest image exists while reusing published artifact");
            image.published_artifact = Some(published_artifact.clone());
            outputs.push(InrouGuestImageArtifactPublishOutput {
                service_name: service_name.clone(),
                guest_isa: guest_isa.as_str().to_owned(),
                source_dir: inrou_dir.join(guest_isa.as_str()).to_string_lossy().into_owned(),
                hydrate_mount_path: "/inrou".to_owned(),
                member_paths,
                content_cid: published_artifact.content_cid.clone(),
                manifest_digest_hex: published_artifact.manifest_digest_hex.clone(),
                manifest_id_hex: published_artifact.manifest_id_hex.clone(),
                distribution,
                note: "reused a prepublished Inrou guest-image artifact from the manifest and skipped local artifact staging".to_owned(),
            });
            continue;
        }
        member_paths = member_paths
            .into_iter()
            .map(|member_path| {
                validate_local_inrou_member(&inrou_dir, &format!("/inrou/{member_path}"))
            })
            .collect::<Result<Vec<_>>>()?;

        let staged_artifact = SoracloudTempDir::new("iroha-inrou-guest-image-artifact")
            .wrap_err_with(|| {
                format!(
                    "failed to stage guest-image artifact for {}",
                    guest_isa.as_str()
                )
            })?;
        for member_path in &member_paths {
            let source_path = inrou_dir.join(member_path);
            let destination_path = staged_artifact.path().join(member_path);
            if let Some(parent) = destination_path.parent() {
                fs::create_dir_all(parent).wrap_err_with(|| {
                    format!(
                        "failed to create staged guest-image artifact directory `{}`",
                        parent.display()
                    )
                })?;
            }
            fs::copy(&source_path, &destination_path).wrap_err_with(|| {
                format!(
                    "failed to stage guest-image artifact member `{}` into `{}`",
                    source_path.display(),
                    destination_path.display()
                )
            })?;
        }

        let published = publish_sorafs_directory_artifact(
            staged_artifact.path(),
            &format!("Inrou guest-image artifact ({})", guest_isa.as_str()),
            torii_url,
            authority,
            key_pair,
            timeout_secs,
        )?;

        let image = inrou
            .guest_images
            .get_mut(&guest_isa)
            .expect("guest image was validated before publishing");
        image.published_artifact = Some(SoraPublishedInrouGuestImageArtifactV1 {
            manifest_digest_hex: published.manifest_digest_hex.clone(),
            content_cid: published.content_cid.clone(),
            manifest_id_hex: published.manifest_id_hex.clone(),
            distribution: distribution.clone(),
        });
        outputs.push(InrouGuestImageArtifactPublishOutput {
            service_name: service_name.clone(),
            guest_isa: guest_isa.as_str().to_owned(),
            source_dir: inrou_dir.join(guest_isa.as_str()).to_string_lossy().into_owned(),
            hydrate_mount_path: "/inrou".to_owned(),
            member_paths,
            content_cid: published.content_cid.clone(),
            manifest_digest_hex: published.manifest_digest_hex.clone(),
            manifest_id_hex: published.manifest_id_hex.clone(),
            distribution,
            note: "hosts hydrate these members from SoraFS; geography targets are best-effort and fall back to lower observed latency when host geography is unknown".to_owned(),
        });
    }

    bundle.service.container.manifest_hash = bundle.container_manifest_hash();
    bundle
        .validate_for_admission()
        .wrap_err("published Inrou guest-image artifact refs made the deployment bundle invalid")?;

    Ok(outputs)
}

fn compute_chunk_digest_sha3(chunks: &[CarChunk]) -> [u8; 32] {
    let mut hasher = Sha3::v256();
    for chunk in chunks {
        hasher.update(&chunk.offset.to_le_bytes());
        hasher.update(&u64::from(chunk.length).to_le_bytes());
        hasher.update(&chunk.digest);
    }
    let mut digest = [0u8; 32];
    hasher.finalize(&mut digest);
    digest
}

fn encode_content_cid(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
    if bytes.is_empty() {
        return "b".to_owned();
    }

    let mut acc = 0u32;
    let mut bits = 0u32;
    let mut out = Vec::with_capacity((bytes.len() * 8).div_ceil(5) + 1);
    out.push(b'b');

    for byte in bytes {
        acc = (acc << 8) | (*byte as u32);
        bits += 8;
        while bits >= 5 {
            let index = ((acc >> (bits - 5)) & 0x1f) as usize;
            out.push(ALPHABET[index]);
            bits -= 5;
        }
    }

    if bits > 0 {
        let index = ((acc << (5 - bits)) & 0x1f) as usize;
        out.push(ALPHABET[index]);
    }

    String::from_utf8(out).expect("lowercase base32 CID should be valid UTF-8")
}

fn signed_bundle_request(
    bundle: SoraDeploymentBundleV1,
    initial_service_configs: BTreeMap<String, Json>,
    initial_service_secrets: BTreeMap<String, SecretEnvelopeV1>,
    _authority: Option<&AccountId>,
    key_pair: &KeyPair,
) -> Result<SignedBundleRequest> {
    let payload = encode_bundle_with_materials_provenance_payload(
        &bundle,
        &initial_service_configs,
        &initial_service_secrets,
    )
    .wrap_err("failed to encode deployment bundle payload for signing")?;
    Ok(SignedBundleRequest {
        bundle,
        initial_service_configs,
        initial_service_secrets,
        provenance: signed_manifest_provenance(key_pair, &payload)?,
    })
}

fn signed_app_infra_request(
    mode: MutationMode,
    manifest: SoraAppInfraManifestV1,
    services: Vec<SignedBundleRequest>,
    key_pair: &KeyPair,
) -> Result<SignedAppInfraRequest> {
    let payload = encode_app_infra_provenance_payload(&manifest)
        .wrap_err("failed to encode app infra manifest payload for signing")?;
    let (deploy_services, upgrade_services) = match mode {
        MutationMode::Deploy => (services, Vec::new()),
        MutationMode::Upgrade => (Vec::new(), services),
    };
    Ok(SignedAppInfraRequest {
        deploy_services,
        upgrade_services,
        manifest,
        provenance: signed_manifest_provenance(key_pair, &payload)?,
    })
}

fn build_app_infra_manifest(
    app_manifest: &SoracloudAppManifestV1,
    static_site_publication: Option<&AppStaticSitePublishOutput>,
    bundles: &[SoraDeploymentBundleV1],
) -> Result<SoraAppInfraManifestV1> {
    let mut services = Vec::with_capacity(bundles.len());
    for bundle in bundles {
        services.push(build_app_infra_service_ref(bundle)?);
    }
    let app_version = derive_app_infra_version(app_manifest, &services);
    let manifest = SoraAppInfraManifestV1 {
        schema_version: SORA_APP_INFRA_MANIFEST_VERSION_V1,
        app_name: app_manifest
            .app_name
            .parse()
            .wrap_err("app manifest field `app_name` is not a valid Iroha name")?,
        app_version,
        public_url: app_manifest.public_url.clone(),
        static_site: build_app_infra_static_site_binding(app_manifest, static_site_publication),
        services,
    };
    manifest
        .validate()
        .wrap_err("app infra manifest failed canonical validation")?;
    Ok(manifest)
}

fn derive_app_infra_version(
    app_manifest: &SoracloudAppManifestV1,
    services: &[SoraAppInfraServiceRefV1],
) -> String {
    if let Some(app_version) = app_manifest
        .app_version
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        return app_version.to_owned();
    }
    let service_versions = services
        .iter()
        .map(|service| service.service_version.as_str())
        .collect::<BTreeSet<_>>();
    if service_versions.len() == 1
        && let Some(version) = service_versions.iter().next()
    {
        return (*version).to_owned();
    }
    format!("services-{}", Hash::new(Encode::encode(&services.to_vec())))
}

fn build_app_infra_static_site_binding(
    app_manifest: &SoracloudAppManifestV1,
    static_site_publication: Option<&AppStaticSitePublishOutput>,
) -> Option<SoraAppStaticSiteBindingV1> {
    app_manifest
        .static_site
        .as_ref()
        .map(|static_site| SoraAppStaticSiteBindingV1 {
            schema_version: SORA_APP_STATIC_SITE_BINDING_VERSION_V1,
            public_url: static_site_publication
                .map(|publication| publication.public_url.clone())
                .unwrap_or_else(|| app_manifest.public_url.clone()),
            content_cid: static_site_publication.map(|publication| publication.content_cid.clone()),
            manifest_digest_hex: static_site_publication
                .map(|publication| publication.manifest_digest_hex.clone()),
            mount_path: static_site.mount_path.clone(),
            api_base_path: static_site.api_base_path.clone(),
        })
}

fn build_app_infra_service_ref(
    bundle: &SoraDeploymentBundleV1,
) -> Result<SoraAppInfraServiceRefV1> {
    let service = &bundle.service;
    let routes = service
        .route
        .as_ref()
        .map(|route| {
            vec![SoraAppRouteProjectionV1 {
                schema_version: SORA_APP_ROUTE_PROJECTION_VERSION_V1,
                public_host: (route.visibility == SoraRouteVisibilityV1::Public)
                    .then(|| route.host.clone()),
                path_prefix: route.path_prefix.clone(),
                internal_url: Some(format!(
                    "soracloud://{}:{}{}",
                    service.service_name, route.service_port, route.path_prefix
                )),
            }]
        })
        .unwrap_or_default();
    let lease_volumes = service
        .lease_volumes
        .iter()
        .map(|volume| volume.volume_name.clone())
        .collect::<Vec<_>>();

    Ok(SoraAppInfraServiceRefV1 {
        schema_version: SORA_APP_INFRA_SERVICE_REF_VERSION_V1,
        service_name: service.service_name.clone(),
        service_version: service.service_version.clone(),
        service_manifest_hash: bundle.service_manifest_hash(),
        container_manifest_hash: bundle.container_manifest_hash(),
        execution_plane: service.execution_plane,
        runtime: bundle.container.runtime,
        routes,
        lease_volumes,
        shard: app_service_shard_label(&bundle.container),
    })
}

fn app_service_shard_label(container: &SoraContainerManifestV1) -> Option<String> {
    let mut entries = [
        "HAYAHI_CRAWLER_SHARD_ID",
        "HAYAHI_CRAWLER_SHARD_COUNT",
        "SORACLOUD_SHARD_ID",
        "SORACLOUD_SHARD_COUNT",
    ]
    .into_iter()
    .filter_map(|key| container.env.get(key).map(|value| format!("{key}={value}")))
    .collect::<Vec<_>>();
    if entries.is_empty() {
        None
    } else {
        entries.sort();
        Some(entries.join(";"))
    }
}

fn parse_service_material_name_arg(flag_name: &str, value: &str) -> Result<String> {
    let normalized = value.trim();
    if normalized.is_empty() {
        return Err(eyre!("{flag_name} must not be empty"));
    }
    if normalized.len() > 256 {
        return Err(eyre!("{flag_name} exceeds max bytes (256)"));
    }
    if normalized.starts_with('/') || normalized.contains("..") {
        return Err(eyre!(
            "{flag_name} must not contain leading `/` or parent path segments"
        ));
    }
    if normalized.chars().any(|ch| ch.is_control()) {
        return Err(eyre!("{flag_name} must not contain control characters"));
    }
    Ok(normalized.to_owned())
}

fn ensure_nonempty_arg(flag_name: &str, value: &str) -> Result<()> {
    if value.trim().is_empty() {
        Err(eyre!("{flag_name} must not be empty"))
    } else {
        Ok(())
    }
}

fn ensure_nonempty_args(args: &[(&str, &str)]) -> Result<()> {
    for &(flag_name, value) in args {
        ensure_nonempty_arg(flag_name, value)?;
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum PositiveArg {
    U16(&'static str, u16),
    U32(&'static str, u32),
    U64(&'static str, u64),
}

fn ensure_positive_args(args: &[PositiveArg]) -> Result<()> {
    for &arg in args {
        let (flag_name, is_positive) = match arg {
            PositiveArg::U16(flag_name, value) => (flag_name, value > 0),
            PositiveArg::U32(flag_name, value) => (flag_name, value > 0),
            PositiveArg::U64(flag_name, value) => (flag_name, value > 0),
        };
        if !is_positive {
            return Err(eyre!("{flag_name} must be greater than zero"));
        }
    }
    Ok(())
}

fn parse_service_name_arg(service_name: &str) -> Result<String> {
    service_name
        .trim()
        .parse::<Name>()
        .map(|name| name.to_string())
        .wrap_err("invalid --service-name")
}

fn load_initial_service_configs(path: Option<&Path>) -> Result<BTreeMap<String, Json>> {
    let Some(path) = path else {
        return Ok(BTreeMap::new());
    };
    let configs: BTreeMap<String, Json> = load_json(path)?;
    configs
        .into_iter()
        .map(|(config_name, value_json)| {
            Ok((
                parse_service_material_name_arg("--initial-configs key", &config_name)?,
                value_json,
            ))
        })
        .collect()
}

fn load_initial_service_secrets(path: Option<&Path>) -> Result<BTreeMap<String, SecretEnvelopeV1>> {
    let Some(path) = path else {
        return Ok(BTreeMap::new());
    };
    let secrets: BTreeMap<String, SecretEnvelopeV1> = load_json(path)?;
    secrets
        .into_iter()
        .map(|(secret_name, envelope)| {
            Ok((
                parse_service_material_name_arg("--initial-secrets key", &secret_name)?,
                envelope,
            ))
        })
        .collect()
}

fn load_service_config_value(
    value_json: Option<&str>,
    value_file: Option<&Path>,
) -> Result<norito::json::Value> {
    match (value_json, value_file) {
        (Some(_), Some(_)) => Err(eyre!("specify exactly one of --value-json or --value-file")),
        (None, None) => Err(eyre!("specify exactly one of --value-json or --value-file")),
        (Some(value_json), None) => {
            json::from_str(value_json).wrap_err("failed to decode --value-json")
        }
        (None, Some(path)) => {
            let bytes = fs::read(path)
                .wrap_err_with(|| format!("failed to read config value file {}", path.display()))?;
            json::from_slice(&bytes)
                .wrap_err_with(|| format!("failed to decode {}", path.display()))
        }
    }
}

fn signed_service_config_set_request(
    service_name: &str,
    config_name: &str,
    value_json: norito::json::Value,
    _authority: &AccountId,
    key_pair: &KeyPair,
) -> Result<SignedServiceConfigSetRequest> {
    let payload = ServiceConfigSetPayload {
        service_name: parse_service_name_arg(service_name)?,
        config_name: parse_service_material_name_arg("--config-name", config_name)?,
        value_json: Json::from(value_json),
    };
    let encoded = encode_set_service_config_provenance_payload(
        payload.service_name.as_str(),
        payload.config_name.as_str(),
        &payload.value_json,
    )
    .wrap_err("failed to encode service config payload for signing")?;
    SignedSoracloudRequest::new(payload, &encoded, key_pair)
}

fn signed_service_config_delete_request(
    service_name: &str,
    config_name: &str,
    _authority: &AccountId,
    key_pair: &KeyPair,
) -> Result<SignedServiceConfigDeleteRequest> {
    let payload = ServiceConfigDeletePayload {
        service_name: parse_service_name_arg(service_name)?,
        config_name: parse_service_material_name_arg("--config-name", config_name)?,
    };
    let encoded = encode_delete_service_config_provenance_payload(
        payload.service_name.as_str(),
        payload.config_name.as_str(),
    )
    .wrap_err("failed to encode service config delete payload for signing")?;
    SignedSoracloudRequest::new(payload, &encoded, key_pair)
}

fn signed_service_secret_set_request(
    service_name: &str,
    secret_name: &str,
    secret: SecretEnvelopeV1,
    _authority: &AccountId,
    key_pair: &KeyPair,
) -> Result<SignedServiceSecretSetRequest> {
    let payload = ServiceSecretSetPayload {
        service_name: parse_service_name_arg(service_name)?,
        secret_name: parse_service_material_name_arg("--secret-name", secret_name)?,
        secret,
    };
    let encoded = encode_set_service_secret_provenance_payload(
        payload.service_name.as_str(),
        payload.secret_name.as_str(),
        &payload.secret,
    )
    .wrap_err("failed to encode service secret payload for signing")?;
    SignedSoracloudRequest::new(payload, &encoded, key_pair)
}

fn signed_service_secret_delete_request(
    service_name: &str,
    secret_name: &str,
    _authority: &AccountId,
    key_pair: &KeyPair,
) -> Result<SignedServiceSecretDeleteRequest> {
    let payload = ServiceSecretDeletePayload {
        service_name: parse_service_name_arg(service_name)?,
        secret_name: parse_service_material_name_arg("--secret-name", secret_name)?,
    };
    let encoded = encode_delete_service_secret_provenance_payload(
        payload.service_name.as_str(),
        payload.secret_name.as_str(),
    )
    .wrap_err("failed to encode service secret delete payload for signing")?;
    SignedSoracloudRequest::new(payload, &encoded, key_pair)
}

fn signed_rollback_request(
    service_name: &str,
    target_version: Option<&str>,
    _authority: Option<&AccountId>,
    key_pair: &KeyPair,
) -> Result<SignedRollbackRequest> {
    ensure_nonempty_arg("--service-name", service_name)?;
    let payload = RollbackPayload {
        service_name: service_name.to_string(),
        target_version: target_version.map(ToOwned::to_owned),
    };
    let encoded = encode_rollback_provenance_payload(
        payload.service_name.as_str(),
        payload.target_version.as_deref(),
    )
    .wrap_err("failed to encode rollback payload for signing")?;
    SignedSoracloudRequest::new(payload, &encoded, key_pair)
}

fn signed_rollout_request(
    service_name: &str,
    rollout_handle: &str,
    healthy: bool,
    promote_to_percent: Option<u8>,
    governance_tx_hash: Hash,
    _authority: Option<&AccountId>,
    key_pair: &KeyPair,
) -> Result<SignedRolloutAdvanceRequest> {
    ensure_nonempty_args(&[
        ("--service-name", service_name),
        ("--rollout-handle", rollout_handle),
    ])?;
    if promote_to_percent.is_some_and(|value| value > 100) {
        return Err(eyre!("--promote-to-percent must be within 0..=100"));
    }
    let payload = RolloutAdvancePayload {
        service_name: service_name.to_string(),
        rollout_handle: rollout_handle.to_string(),
        healthy,
        promote_to_percent,
        governance_tx_hash,
    };
    let encoded = encode_rollout_provenance_payload(
        payload.service_name.as_str(),
        payload.rollout_handle.as_str(),
        payload.healthy,
        payload.promote_to_percent,
        payload.governance_tx_hash.clone(),
    )
    .wrap_err("failed to encode rollout payload for signing")?;
    SignedSoracloudRequest::new(payload, &encoded, key_pair)
}

fn signed_agent_deploy_request(
    payload: AgentDeployPayload,
    key_pair: &KeyPair,
) -> Result<SignedAgentDeployRequest> {
    let encoded = encode_agent_deploy_provenance_payload(
        payload.manifest.clone(),
        payload.lease_ticks,
        payload.autonomy_budget_units,
    )
    .wrap_err("failed to encode agent deploy payload for signing")?;
    SignedSoracloudRequest::new(payload, &encoded, key_pair)
}

fn signed_agent_lease_renew_request(
    payload: AgentLeaseRenewPayload,
    key_pair: &KeyPair,
) -> Result<SignedAgentLeaseRenewRequest> {
    ensure_nonempty_arg("--apartment-name", &payload.apartment_name)?;
    if payload.lease_ticks == 0 {
        return Err(eyre!("--lease-ticks must be greater than zero"));
    }
    let encoded = encode_agent_lease_renew_provenance_payload(
        payload.apartment_name.as_str(),
        payload.lease_ticks,
    )
    .wrap_err("failed to encode agent lease renew payload for signing")?;
    SignedSoracloudRequest::new(payload, &encoded, key_pair)
}

fn normalize_hf_token(flag_name: &str, value: &str, max_bytes: usize) -> Result<String> {
    let normalized = value.trim();
    if normalized.is_empty() {
        return Err(eyre!("{flag_name} must not be empty"));
    }
    if normalized.len() > max_bytes {
        return Err(eyre!("{flag_name} exceeds max bytes ({max_bytes})"));
    }
    if normalized.chars().any(char::is_whitespace) || normalized.chars().any(char::is_control) {
        return Err(eyre!(
            "{flag_name} must not contain whitespace or control characters"
        ));
    }
    Ok(normalized.to_owned())
}

fn parse_hf_repo_id_arg(repo_id: &str) -> Result<String> {
    normalize_hf_token("--repo-id", repo_id, HF_REPO_ID_MAX_BYTES)
}

fn parse_hf_revision_arg(revision: &str) -> Result<String> {
    normalize_hf_token("--revision", revision, HF_REVISION_MAX_BYTES)
}

fn resolve_hf_revision_arg(revision: Option<&str>) -> Result<String> {
    revision
        .map(parse_hf_revision_arg)
        .transpose()
        .map(|value| value.unwrap_or_else(|| HF_DEFAULT_RESOLVED_REVISION.to_owned()))
}

fn parse_hf_model_name_arg(model_name: &str) -> Result<String> {
    normalize_hf_token("--model-name", model_name, HF_MODEL_NAME_MAX_BYTES)
}

fn default_hf_model_name(repo_id: &str) -> Result<String> {
    let repo_id = parse_hf_repo_id_arg(repo_id)?;
    let slug = repo_id
        .rsplit('/')
        .find(|segment| !segment.is_empty())
        .unwrap_or(repo_id.as_str());
    parse_hf_model_name_arg(slug)
}

fn parse_hf_service_name_arg(service_name: &str) -> Result<String> {
    parse_service_name_arg(service_name)
}

fn parse_hf_apartment_name_arg(apartment_name: Option<&str>) -> Result<Option<String>> {
    apartment_name
        .map(|name| {
            name.trim()
                .parse::<Name>()
                .map(|name| name.to_string())
                .wrap_err("invalid --apartment-name")
        })
        .transpose()
}

fn parse_hf_account_id_arg(account_id: Option<&str>) -> Result<Option<String>> {
    account_id
        .map(|literal| {
            AccountId::parse_encoded(literal.trim())
                .map(|parsed| parsed.into_account_id().to_string())
                .wrap_err("invalid --account-id")
        })
        .transpose()
}

fn parse_asset_definition_arg(
    flag_name: &str,
    asset_definition: &str,
) -> Result<AssetDefinitionId> {
    asset_definition
        .trim()
        .parse()
        .wrap_err_with(|| format!("invalid {flag_name}"))
}

fn parse_positive_quantity(value: &str) -> std::result::Result<Quantity, String> {
    let quantity = value
        .parse::<Quantity>()
        .map_err(|error| format!("must be a canonical non-negative quantity: {error}"))?;
    if quantity.to_string() != value {
        return Err(format!("must use canonical quantity spelling `{quantity}`"));
    }
    if quantity.is_zero() {
        return Err("quantity must be greater than zero".to_owned());
    }
    Ok(quantity)
}

fn hf_source_hash(repo_id: &str, resolved_revision: &str) -> Result<Hash> {
    let payload = norito::to_bytes(&(repo_id, resolved_revision))
        .wrap_err("failed to encode hf source id payload")?;
    Ok(Hash::new(payload))
}

fn sign_generated_hf_service_provenance(
    bundle: &SoraDeploymentBundleV1,
    key_pair: &KeyPair,
) -> Result<ManifestProvenance> {
    let payload =
        encode_bundle_with_materials_provenance_payload(bundle, &BTreeMap::new(), &BTreeMap::new())
            .wrap_err("failed to encode generated HF service bundle for signing")?;
    signed_manifest_provenance(key_pair, &payload)
}

fn sign_generated_hf_apartment_provenance(
    manifest: &AgentApartmentManifestV1,
    key_pair: &KeyPair,
) -> Result<ManifestProvenance> {
    let payload = encode_agent_deploy_provenance_payload(
        manifest.clone(),
        HF_GENERATED_AGENT_LEASE_TICKS,
        Some(HF_GENERATED_AGENT_AUTONOMY_BUDGET_UNITS),
    )
    .wrap_err("failed to encode generated HF apartment manifest for signing")?;
    signed_manifest_provenance(key_pair, &payload)
}

#[allow(clippy::too_many_arguments)]
#[cfg(test)]
fn signed_hf_deploy_request(
    repo_id: &str,
    revision: Option<&str>,
    model_name: Option<&str>,
    service_name: &str,
    apartment_name: Option<&str>,
    storage_class: StorageClass,
    lease_term_ms: u64,
    lease_asset_definition: &str,
    base_fee: &Quantity,
    _authority: &AccountId,
    key_pair: &KeyPair,
) -> Result<SignedHfDeployRequest> {
    signed_hf_lease_join_request(
        HfLeaseJoinMode::Deploy,
        repo_id,
        revision,
        model_name,
        service_name,
        apartment_name,
        storage_class,
        lease_term_ms,
        lease_asset_definition,
        base_fee,
        key_pair,
    )
}

#[allow(clippy::too_many_arguments)]
fn signed_hf_lease_join_request(
    mode: HfLeaseJoinMode,
    repo_id: &str,
    revision: Option<&str>,
    model_name: Option<&str>,
    service_name: &str,
    apartment_name: Option<&str>,
    storage_class: StorageClass,
    lease_term_ms: u64,
    lease_asset_definition: &str,
    base_fee: &Quantity,
    key_pair: &KeyPair,
) -> Result<SignedHfDeployRequest> {
    if lease_term_ms == 0 {
        return Err(eyre!("--lease-term-ms must be greater than zero"));
    }
    if base_fee.is_zero() {
        return Err(eyre!("--base-fee must be greater than zero"));
    }
    let repo_id = parse_hf_repo_id_arg(repo_id)?;
    let revision = revision.map(parse_hf_revision_arg).transpose()?;
    let resolved_revision = revision
        .clone()
        .unwrap_or_else(|| HF_DEFAULT_RESOLVED_REVISION.to_owned());
    let model_name = match model_name {
        Some(model_name) => parse_hf_model_name_arg(model_name)?,
        None => default_hf_model_name(&repo_id)?,
    };
    let service_name = parse_hf_service_name_arg(service_name)?;
    let apartment_name = parse_hf_apartment_name_arg(apartment_name)?;
    let payload = HfDeployPayload {
        repo_id: repo_id.clone(),
        revision: revision.clone(),
        model_name: model_name.clone(),
        service_name: service_name.clone(),
        apartment_name: apartment_name.clone(),
        storage_class,
        lease_term_ms,
        lease_asset_definition_id: parse_asset_definition_arg(
            "--lease-asset-definition",
            lease_asset_definition,
        )?,
        base_fee: base_fee.clone(),
    };
    let encoded = match mode {
        HfLeaseJoinMode::Deploy => encode_hf_deploy_signature_payload(&payload)
            .wrap_err("failed to encode hf deploy payload for signing")?,
        HfLeaseJoinMode::Renew => encode_hf_lease_renew_signature_payload(&payload)
            .wrap_err("failed to encode hf lease renew payload for signing")?,
    };
    let service_name = service_name
        .parse::<Name>()
        .expect("validated HF service name must parse");
    let source_id = hf_source_hash(&repo_id, &resolved_revision)?;
    let generated_bundle = build_soracloud_hf_generated_service_bundle(
        service_name.clone(),
        &source_id.to_string(),
        &repo_id,
        &resolved_revision,
        &model_name,
    );
    let generated_apartment_provenance = apartment_name
        .as_deref()
        .map(|apartment_name| {
            let apartment_name = apartment_name
                .parse::<Name>()
                .expect("validated HF apartment name must parse");
            let manifest =
                build_soracloud_hf_generated_agent_manifest(apartment_name, &generated_bundle);
            sign_generated_hf_apartment_provenance(&manifest, key_pair)
        })
        .transpose()?;
    Ok(SignedHfDeployRequest {
        payload,
        provenance: signed_manifest_provenance(key_pair, &encoded)?,
        generated_service_provenance: Some(sign_generated_hf_service_provenance(
            &generated_bundle,
            key_pair,
        )?),
        generated_apartment_provenance,
    })
}

#[allow(clippy::too_many_arguments)]
fn signed_hf_lease_renew_request(
    repo_id: &str,
    revision: Option<&str>,
    model_name: Option<&str>,
    service_name: &str,
    apartment_name: Option<&str>,
    storage_class: StorageClass,
    lease_term_ms: u64,
    lease_asset_definition: &str,
    base_fee: &Quantity,
    _authority: &AccountId,
    key_pair: &KeyPair,
) -> Result<SignedHfLeaseRenewRequest> {
    if lease_term_ms == 0 {
        return Err(eyre!("--lease-term-ms must be greater than zero"));
    }
    if base_fee.is_zero() {
        return Err(eyre!("--base-fee must be greater than zero"));
    }
    let repo_id = parse_hf_repo_id_arg(repo_id)?;
    let revision = revision.map(parse_hf_revision_arg).transpose()?;
    let resolved_revision = revision
        .clone()
        .unwrap_or_else(|| HF_DEFAULT_RESOLVED_REVISION.to_owned());
    let model_name = match model_name {
        Some(model_name) => parse_hf_model_name_arg(model_name)?,
        None => default_hf_model_name(&repo_id)?,
    };
    let service_name = parse_hf_service_name_arg(service_name)?;
    let apartment_name = parse_hf_apartment_name_arg(apartment_name)?;
    let payload = HfDeployPayload {
        repo_id: repo_id.clone(),
        revision: revision.clone(),
        model_name: model_name.clone(),
        service_name: service_name.clone(),
        apartment_name: apartment_name.clone(),
        storage_class,
        lease_term_ms,
        lease_asset_definition_id: parse_asset_definition_arg(
            "--lease-asset-definition",
            lease_asset_definition,
        )?,
        base_fee: base_fee.clone(),
    };
    let encoded = encode_hf_lease_renew_signature_payload(&payload)
        .wrap_err("failed to encode hf lease renew payload for signing")?;
    let signature = sign_soracloud_payload(key_pair, &encoded)?;
    let service_name = service_name
        .parse::<Name>()
        .expect("validated HF service name must parse");
    let source_id = hf_source_hash(&repo_id, &resolved_revision)?;
    let generated_bundle = build_soracloud_hf_generated_service_bundle(
        service_name.clone(),
        &source_id.to_string(),
        &repo_id,
        &resolved_revision,
        &model_name,
    );
    let generated_apartment_provenance = apartment_name
        .as_deref()
        .map(|apartment_name| {
            let apartment_name = apartment_name
                .parse::<Name>()
                .expect("validated HF apartment name must parse");
            let manifest =
                build_soracloud_hf_generated_agent_manifest(apartment_name, &generated_bundle);
            sign_generated_hf_apartment_provenance(&manifest, key_pair)
        })
        .transpose()?;
    Ok(SignedHfLeaseRenewRequest {
        payload,
        provenance: ManifestProvenance {
            signer: key_pair.public_key().clone(),
            signature,
        },
        generated_service_provenance: Some(sign_generated_hf_service_provenance(
            &generated_bundle,
            key_pair,
        )?),
        generated_apartment_provenance,
    })
}

fn signed_hf_lease_leave_request(
    repo_id: &str,
    revision: Option<&str>,
    storage_class: StorageClass,
    lease_term_ms: u64,
    service_name: Option<&str>,
    apartment_name: Option<&str>,
    _authority: &AccountId,
    key_pair: &KeyPair,
) -> Result<SignedHfLeaseLeaveRequest> {
    if lease_term_ms == 0 {
        return Err(eyre!("--lease-term-ms must be greater than zero"));
    }
    let payload = HfLeaseLeavePayload {
        repo_id: parse_hf_repo_id_arg(repo_id)?,
        revision: revision.map(parse_hf_revision_arg).transpose()?,
        storage_class,
        lease_term_ms,
        service_name: service_name.map(parse_hf_service_name_arg).transpose()?,
        apartment_name: parse_hf_apartment_name_arg(apartment_name)?,
    };
    let encoded = encode_hf_lease_leave_signature_payload(&payload)
        .wrap_err("failed to encode hf lease leave payload for signing")?;
    SignedSoracloudRequest::new(payload, &encoded, key_pair)
}

fn signed_model_host_advertise_request(
    args: &ModelHostAdvertiseArgs,
    authority: &AccountId,
    key_pair: &KeyPair,
) -> Result<SignedModelHostAdvertiseRequest> {
    ensure_nonempty_arg("--peer-id", &args.peer_id)?;
    if args.backends.is_empty() {
        return Err(eyre!("--backends must not be empty"));
    }
    if args.formats.is_empty() {
        return Err(eyre!("--formats must not be empty"));
    }
    if args.max_model_bytes == 0
        || args.max_disk_cache_bytes == 0
        || args.max_ram_bytes == 0
        || args.max_concurrent_resident_models == 0
    {
        return Err(eyre!(
            "--max-model-bytes, --max-disk-cache-bytes, --max-ram-bytes, and --max-concurrent-resident-models must be greater than zero"
        ));
    }
    let advertised_at_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|err| eyre!("failed to determine current unix time: {err}"))?
        .as_millis()
        .min(u128::from(u64::MAX)) as u64;
    let advertised_at_ms = advertised_at_ms.max(1);
    if args.heartbeat_expires_at_ms <= advertised_at_ms {
        return Err(eyre!(
            "--heartbeat-expires-at-ms must be greater than the current unix time in milliseconds"
        ));
    }
    let capability = SoraModelHostCapabilityRecordV1 {
        schema_version: SORA_MODEL_HOST_CAPABILITY_RECORD_VERSION_V1,
        validator_account_id: authority.clone(),
        peer_id: args.peer_id.trim().to_owned(),
        supported_backends: args
            .backends
            .iter()
            .copied()
            .map(ModelHostBackendArg::to_backend_family)
            .collect(),
        supported_formats: args
            .formats
            .iter()
            .copied()
            .map(ModelHostModelFormatArg::to_model_format)
            .collect(),
        max_model_bytes: args.max_model_bytes,
        max_disk_cache_bytes: args.max_disk_cache_bytes,
        max_ram_bytes: args.max_ram_bytes,
        max_vram_bytes: args.max_vram_bytes,
        max_concurrent_resident_models: args.max_concurrent_resident_models,
        host_class: args.host_class.trim().to_owned(),
        advertised_at_ms,
        heartbeat_expires_at_ms: args.heartbeat_expires_at_ms,
    };
    let payload = ModelHostAdvertisePayload { capability };
    let encoded = encode_model_host_advertise_provenance_payload(&payload.capability)
        .wrap_err("failed to encode model host advertise payload for signing")?;
    SignedSoracloudRequest::new(payload, &encoded, key_pair)
}

fn signed_model_host_heartbeat_request(
    heartbeat_expires_at_ms: u64,
    authority: &AccountId,
    key_pair: &KeyPair,
) -> Result<SignedModelHostHeartbeatRequest> {
    if heartbeat_expires_at_ms == 0 {
        return Err(eyre!("--heartbeat-expires-at-ms must be greater than zero"));
    }
    let payload = ModelHostHeartbeatPayload {
        validator_account_id: authority.clone(),
        heartbeat_expires_at_ms,
    };
    let encoded = encode_model_host_heartbeat_provenance_payload(
        &payload.validator_account_id,
        payload.heartbeat_expires_at_ms,
    )
    .wrap_err("failed to encode model host heartbeat payload for signing")?;
    SignedSoracloudRequest::new(payload, &encoded, key_pair)
}

fn signed_model_host_withdraw_request(
    authority: &AccountId,
    key_pair: &KeyPair,
) -> Result<SignedModelHostWithdrawRequest> {
    let payload = ModelHostWithdrawPayload {
        validator_account_id: authority.clone(),
    };
    let encoded = encode_model_host_withdraw_provenance_payload(&payload.validator_account_id)
        .wrap_err("failed to encode model host withdraw payload for signing")?;
    SignedSoracloudRequest::new(payload, &encoded, key_pair)
}

fn signed_agent_restart_request(
    payload: AgentRestartPayload,
    key_pair: &KeyPair,
) -> Result<SignedAgentRestartRequest> {
    ensure_nonempty_args(&[
        ("--apartment-name", &payload.apartment_name),
        ("--reason", &payload.reason),
    ])?;
    let encoded = encode_agent_restart_provenance_payload(
        payload.apartment_name.as_str(),
        payload.reason.as_str(),
    )
    .wrap_err("failed to encode agent restart payload for signing")?;
    SignedSoracloudRequest::new(payload, &encoded, key_pair)
}

fn signed_agent_policy_revoke_request(
    payload: AgentPolicyRevokePayload,
    key_pair: &KeyPair,
) -> Result<SignedAgentPolicyRevokeRequest> {
    ensure_nonempty_args(&[
        ("--apartment-name", &payload.apartment_name),
        ("--capability", &payload.capability),
    ])?;
    let encoded = encode_agent_policy_revoke_provenance_payload(
        payload.apartment_name.as_str(),
        payload.capability.as_str(),
        payload.reason.as_deref(),
    )
    .wrap_err("failed to encode agent policy revoke payload for signing")?;
    SignedSoracloudRequest::new(payload, &encoded, key_pair)
}

fn signed_agent_wallet_spend_request(
    payload: AgentWalletSpendPayload,
    key_pair: &KeyPair,
) -> Result<SignedAgentWalletSpendRequest> {
    ensure_nonempty_args(&[
        ("--apartment-name", &payload.apartment_name),
        ("--asset-definition", &payload.asset_definition),
    ])?;
    if payload.amount.is_zero() {
        return Err(eyre!("--amount must be greater than zero"));
    }
    let encoded = encode_agent_wallet_spend_provenance_payload(
        payload.apartment_name.as_str(),
        payload.asset_definition.as_str(),
        &payload.amount,
    )
    .wrap_err("failed to encode agent wallet spend payload for signing")?;
    SignedSoracloudRequest::new(payload, &encoded, key_pair)
}

fn signed_agent_wallet_approve_request(
    payload: AgentWalletApprovePayload,
    key_pair: &KeyPair,
) -> Result<SignedAgentWalletApproveRequest> {
    ensure_nonempty_args(&[
        ("--apartment-name", &payload.apartment_name),
        ("--request-id", &payload.request_id),
    ])?;
    let encoded = encode_agent_wallet_approve_provenance_payload(
        payload.apartment_name.as_str(),
        payload.request_id.as_str(),
    )
    .wrap_err("failed to encode agent wallet approve payload for signing")?;
    SignedSoracloudRequest::new(payload, &encoded, key_pair)
}

fn signed_agent_message_send_request(
    payload: AgentMessageSendPayload,
    key_pair: &KeyPair,
) -> Result<SignedAgentMessageSendRequest> {
    ensure_nonempty_args(&[
        ("--from-apartment", &payload.from_apartment),
        ("--to-apartment", &payload.to_apartment),
        ("--channel", &payload.channel),
        ("--payload", &payload.payload),
    ])?;
    let encoded = encode_agent_message_send_provenance_payload(
        payload.from_apartment.as_str(),
        payload.to_apartment.as_str(),
        payload.channel.as_str(),
        payload.payload.as_str(),
    )
    .wrap_err("failed to encode agent message send payload for signing")?;
    SignedSoracloudRequest::new(payload, &encoded, key_pair)
}

fn signed_agent_message_ack_request(
    payload: AgentMessageAckPayload,
    key_pair: &KeyPair,
) -> Result<SignedAgentMessageAckRequest> {
    ensure_nonempty_args(&[
        ("--apartment-name", &payload.apartment_name),
        ("--message-id", &payload.message_id),
    ])?;
    let encoded = encode_agent_message_ack_provenance_payload(
        payload.apartment_name.as_str(),
        payload.message_id.as_str(),
    )
    .wrap_err("failed to encode agent message ack payload for signing")?;
    SignedSoracloudRequest::new(payload, &encoded, key_pair)
}

fn validate_hash_like_value(flag_name: &str, value: &str) -> Result<()> {
    if value.is_empty() {
        return Err(eyre!("{flag_name} must not be empty"));
    }
    if value.len() > AGENT_AUTONOMY_MAX_HASH_BYTES {
        return Err(eyre!(
            "{flag_name} exceeds max bytes ({AGENT_AUTONOMY_MAX_HASH_BYTES})"
        ));
    }
    if value.chars().any(|ch| ch.is_ascii_whitespace()) {
        return Err(eyre!("{flag_name} must not contain whitespace"));
    }
    if !value
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, ':' | '-' | '_' | '.' | '#'))
    {
        return Err(eyre!(
            "{flag_name} must use only ASCII letters, digits, or [: - _ . #]"
        ));
    }
    Ok(())
}

fn canonicalize_agent_workflow_input_json(workflow_input_json: &str) -> Result<String> {
    let normalized = workflow_input_json.trim();
    if normalized.is_empty() {
        return Err(eyre!("workflow input JSON must not be empty"));
    }
    if normalized.len() > AGENT_AUTONOMY_MAX_REQUEST_BYTES {
        return Err(eyre!(
            "workflow input JSON exceeds max bytes ({AGENT_AUTONOMY_MAX_REQUEST_BYTES})"
        ));
    }
    let parsed: norito::json::Value =
        json::from_str(normalized).wrap_err("workflow input JSON must be valid JSON")?;
    let canonical =
        json::to_json(&parsed).wrap_err("failed to canonicalize workflow input JSON")?;
    if canonical.len() > AGENT_AUTONOMY_MAX_REQUEST_BYTES {
        return Err(eyre!(
            "workflow input JSON exceeds max bytes ({AGENT_AUTONOMY_MAX_REQUEST_BYTES}) after canonicalization"
        ));
    }
    Ok(canonical)
}

fn signed_agent_artifact_allow_request(
    payload: AgentArtifactAllowPayload,
    key_pair: &KeyPair,
) -> Result<SignedAgentArtifactAllowRequest> {
    ensure_nonempty_arg("--apartment-name", &payload.apartment_name)?;
    validate_hash_like_value("--artifact-hash", payload.artifact_hash.trim())?;
    if let Some(provenance_hash) = payload.provenance_hash.as_deref() {
        validate_hash_like_value("--provenance-hash", provenance_hash.trim())?;
    }
    let encoded = encode_agent_artifact_allow_provenance_payload(
        payload.apartment_name.as_str(),
        payload.artifact_hash.as_str(),
        payload.provenance_hash.as_deref(),
    )
    .wrap_err("failed to encode agent autonomy allow payload for signing")?;
    SignedSoracloudRequest::new(payload, &encoded, key_pair)
}

fn signed_agent_autonomy_run_request(
    mut payload: AgentAutonomyRunPayload,
    key_pair: &KeyPair,
) -> Result<SignedAgentAutonomyRunRequest> {
    ensure_nonempty_arg("--apartment-name", &payload.apartment_name)?;
    validate_hash_like_value("--artifact-hash", payload.artifact_hash.trim())?;
    if let Some(provenance_hash) = payload.provenance_hash.as_deref() {
        validate_hash_like_value("--provenance-hash", provenance_hash.trim())?;
    }
    if payload.budget_units == 0 {
        return Err(eyre!("--budget-units must be greater than zero"));
    }
    let run_label = payload.run_label.trim().to_owned();
    ensure_nonempty_arg("--run-label", &run_label)?;
    payload.run_label = run_label;
    payload.workflow_input_json = payload
        .workflow_input_json
        .as_deref()
        .map(canonicalize_agent_workflow_input_json)
        .transpose()?;
    let encoded = encode_agent_autonomy_run_provenance_payload(
        payload.apartment_name.as_str(),
        payload.artifact_hash.as_str(),
        payload.provenance_hash.as_deref(),
        payload.budget_units,
        payload.run_label.as_str(),
        payload.workflow_input_json.as_deref(),
    )
    .wrap_err("failed to encode agent autonomy run payload for signing")?;
    SignedSoracloudRequest::new(payload, &encoded, key_pair)
}

fn signed_training_job_start_request(
    payload: TrainingJobStartPayload,
    key_pair: &KeyPair,
) -> Result<SignedTrainingJobStartRequest> {
    ensure_nonempty_args(&[
        ("--service-name", &payload.service_name),
        ("--model-name", &payload.model_name),
        ("--job-id", &payload.job_id),
    ])?;
    ensure_positive_args(&[
        PositiveArg::U16("--worker-group-size", payload.worker_group_size),
        PositiveArg::U32("--target-steps", payload.target_steps),
        PositiveArg::U32(
            "--checkpoint-interval-steps",
            payload.checkpoint_interval_steps,
        ),
        PositiveArg::U64("--step-compute-units", payload.step_compute_units),
        PositiveArg::U64("--compute-budget-units", payload.compute_budget_units),
        PositiveArg::U64("--storage-budget-bytes", payload.storage_budget_bytes),
    ])?;
    let encoded = encode_training_job_start_provenance_payload(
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
    )
    .wrap_err("failed to encode training job start payload for signing")?;
    SignedSoracloudRequest::new(payload, &encoded, key_pair)
}

fn signed_training_job_checkpoint_request(
    payload: TrainingJobCheckpointPayload,
    key_pair: &KeyPair,
) -> Result<SignedTrainingJobCheckpointRequest> {
    ensure_nonempty_args(&[
        ("--service-name", &payload.service_name),
        ("--job-id", &payload.job_id),
    ])?;
    ensure_positive_args(&[
        PositiveArg::U32("--completed-step", payload.completed_step),
        PositiveArg::U64("--checkpoint-size-bytes", payload.checkpoint_size_bytes),
    ])?;
    let encoded = encode_training_job_checkpoint_provenance_payload(
        payload.service_name.as_str(),
        payload.job_id.as_str(),
        payload.completed_step,
        payload.checkpoint_size_bytes,
        payload.metrics_hash,
    )
    .wrap_err("failed to encode training job checkpoint payload for signing")?;
    SignedSoracloudRequest::new(payload, &encoded, key_pair)
}

fn signed_training_job_retry_request(
    payload: TrainingJobRetryPayload,
    key_pair: &KeyPair,
) -> Result<SignedTrainingJobRetryRequest> {
    ensure_nonempty_args(&[
        ("--service-name", &payload.service_name),
        ("--job-id", &payload.job_id),
        ("--reason", &payload.reason),
    ])?;
    let encoded = encode_training_job_retry_provenance_payload(
        payload.service_name.as_str(),
        payload.job_id.as_str(),
        payload.reason.as_str(),
    )
    .wrap_err("failed to encode training job retry payload for signing")?;
    SignedSoracloudRequest::new(payload, &encoded, key_pair)
}

fn signed_model_artifact_register_request(
    payload: ModelArtifactRegisterPayload,
    key_pair: &KeyPair,
) -> Result<SignedModelArtifactRegisterRequest> {
    ensure_nonempty_args(&[
        ("--service-name", &payload.service_name),
        ("--model-name", &payload.model_name),
        ("--training-job-id", &payload.training_job_id),
        ("--dataset-ref", &payload.dataset_ref),
    ])?;
    let encoded = encode_model_artifact_register_provenance_payload(
        payload.service_name.as_str(),
        payload.model_name.as_str(),
        payload.training_job_id.as_str(),
        payload.weight_artifact_hash,
        payload.dataset_ref.as_str(),
        payload.training_config_hash,
        payload.reproducibility_hash,
        payload.provenance_attestation_hash,
    )
    .wrap_err("failed to encode model artifact register payload for signing")?;
    SignedSoracloudRequest::new(payload, &encoded, key_pair)
}

fn signed_model_weight_register_request(
    payload: ModelWeightRegisterPayload,
    key_pair: &KeyPair,
) -> Result<SignedModelWeightRegisterRequest> {
    ensure_nonempty_args(&[
        ("--service-name", &payload.service_name),
        ("--model-name", &payload.model_name),
        ("--weight-version", &payload.weight_version),
        ("--training-job-id", &payload.training_job_id),
    ])?;
    if payload
        .parent_version
        .as_deref()
        .is_some_and(|value| value.trim().is_empty())
    {
        return Err(eyre!("--parent-version must not be empty when provided"));
    }
    ensure_nonempty_arg("--dataset-ref", &payload.dataset_ref)?;
    let encoded = encode_model_weight_register_provenance_payload(
        payload.service_name.as_str(),
        payload.model_name.as_str(),
        payload.weight_version.as_str(),
        payload.training_job_id.as_str(),
        payload.parent_version.as_deref(),
        payload.weight_artifact_hash,
        payload.dataset_ref.as_str(),
        payload.training_config_hash,
        payload.reproducibility_hash,
        payload.provenance_attestation_hash,
    )
    .wrap_err("failed to encode model weight register payload for signing")?;
    SignedSoracloudRequest::new(payload, &encoded, key_pair)
}

fn signed_model_weight_promote_request(
    payload: ModelWeightPromotePayload,
    key_pair: &KeyPair,
) -> Result<SignedModelWeightPromoteRequest> {
    ensure_nonempty_args(&[
        ("--service-name", &payload.service_name),
        ("--model-name", &payload.model_name),
        ("--weight-version", &payload.weight_version),
    ])?;
    let encoded = encode_model_weight_promote_provenance_payload(
        payload.service_name.as_str(),
        payload.model_name.as_str(),
        payload.weight_version.as_str(),
        payload.gate_approved,
        payload.gate_report_hash,
    )
    .wrap_err("failed to encode model weight promote payload for signing")?;
    SignedSoracloudRequest::new(payload, &encoded, key_pair)
}

fn signed_model_weight_rollback_request(
    payload: ModelWeightRollbackPayload,
    key_pair: &KeyPair,
) -> Result<SignedModelWeightRollbackRequest> {
    ensure_nonempty_args(&[
        ("--service-name", &payload.service_name),
        ("--model-name", &payload.model_name),
        ("--target-version", &payload.target_version),
        ("--reason", &payload.reason),
    ])?;
    let encoded = encode_model_weight_rollback_provenance_payload(
        payload.service_name.as_str(),
        payload.model_name.as_str(),
        payload.target_version.as_str(),
        payload.reason.as_str(),
    )
    .wrap_err("failed to encode model weight rollback payload for signing")?;
    SignedSoracloudRequest::new(payload, &encoded, key_pair)
}

fn signed_uploaded_model_register_request(
    bundle: SoraUploadedModelBundleV1,
    finalize: UploadedModelFinalizePayload,
    _authority: &AccountId,
    key_pair: &KeyPair,
) -> Result<SignedUploadedModelRegisterRequest> {
    bundle
        .validate()
        .wrap_err("invalid uploaded model bundle")?;
    if finalize.service_name.trim() != bundle.service_name.as_ref() {
        return Err(eyre!(
            "register finalize service_name `{}` must match bundle service_name `{}`",
            finalize.service_name,
            bundle.service_name
        ));
    }
    if finalize.model_id != bundle.model_id {
        return Err(eyre!(
            "register finalize model_id `{}` must match bundle model_id `{}`",
            finalize.model_id,
            bundle.model_id
        ));
    }
    if finalize.weight_version != bundle.weight_version {
        return Err(eyre!(
            "register finalize weight_version `{}` must match bundle weight_version `{}`",
            finalize.weight_version,
            bundle.weight_version
        ));
    }
    if finalize.bundle_root != bundle.bundle_root {
        return Err(eyre!(
            "register finalize bundle_root must match bundle bundle_root"
        ));
    }
    if finalize.model_name.trim().is_empty() {
        return Err(eyre!("register model_name must not be empty"));
    }
    if finalize.artifact_id.trim().is_empty() {
        return Err(eyre!("register artifact_id must not be empty"));
    }
    if finalize.dataset_ref.trim().is_empty() {
        return Err(eyre!("register dataset_ref must not be empty"));
    }
    let payload = UploadedModelRegisterPayload {
        bundle,
        model_name: finalize.model_name,
        artifact_id: finalize.artifact_id,
        weight_artifact_hash: finalize.weight_artifact_hash,
        dataset_ref: finalize.dataset_ref,
        training_config_hash: finalize.training_config_hash,
        reproducibility_hash: finalize.reproducibility_hash,
        provenance_attestation_hash: finalize.provenance_attestation_hash,
    };

    let bundle_encoded =
        encode_uploaded_model_bundle_register_provenance_payload(payload.bundle.clone())
            .wrap_err("failed to encode uploaded model register bundle signature payload")?;
    let finalize_encoded = encode_uploaded_model_finalize_provenance_payload(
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
    )
    .wrap_err("failed to encode uploaded model register finalize signature payload")?;
    Ok(SignedUploadedModelRegisterRequest {
        payload,
        bundle_provenance: signed_manifest_provenance(key_pair, &bundle_encoded)?,
        finalize_provenance: signed_manifest_provenance(key_pair, &finalize_encoded)?,
    })
}

fn encode_rollback_signature_payload(payload: &RollbackPayload) -> Result<Vec<u8>> {
    encode_rollback_provenance_payload(
        payload.service_name.as_str(),
        payload.target_version.as_deref(),
    )
    .wrap_err("failed to encode rollback signature payload tuple")
}

fn encode_rollout_signature_payload(payload: &RolloutAdvancePayload) -> Result<Vec<u8>> {
    encode_rollout_provenance_payload(
        payload.service_name.as_str(),
        payload.rollout_handle.as_str(),
        payload.healthy,
        payload.promote_to_percent,
        payload.governance_tx_hash.clone(),
    )
    .wrap_err("failed to encode rollout signature payload tuple")
}

fn encode_agent_deploy_signature_payload(payload: &AgentDeployPayload) -> Result<Vec<u8>> {
    encode_agent_deploy_provenance_payload(
        payload.manifest.clone(),
        payload.lease_ticks,
        payload.autonomy_budget_units,
    )
    .wrap_err("failed to encode agent deploy signature payload tuple")
}

fn encode_agent_lease_renew_signature_payload(payload: &AgentLeaseRenewPayload) -> Result<Vec<u8>> {
    encode_agent_lease_renew_provenance_payload(
        payload.apartment_name.as_str(),
        payload.lease_ticks,
    )
    .wrap_err("failed to encode agent lease renew signature payload tuple")
}

fn encode_agent_restart_signature_payload(payload: &AgentRestartPayload) -> Result<Vec<u8>> {
    encode_agent_restart_provenance_payload(
        payload.apartment_name.as_str(),
        payload.reason.as_str(),
    )
    .wrap_err("failed to encode agent restart signature payload tuple")
}

fn encode_agent_policy_revoke_signature_payload(
    payload: &AgentPolicyRevokePayload,
) -> Result<Vec<u8>> {
    encode_agent_policy_revoke_provenance_payload(
        payload.apartment_name.as_str(),
        payload.capability.as_str(),
        payload.reason.as_deref(),
    )
    .wrap_err("failed to encode agent policy revoke signature payload tuple")
}

fn encode_agent_wallet_spend_signature_payload(
    payload: &AgentWalletSpendPayload,
) -> Result<Vec<u8>> {
    encode_agent_wallet_spend_provenance_payload(
        payload.apartment_name.as_str(),
        payload.asset_definition.as_str(),
        &payload.amount,
    )
    .wrap_err("failed to encode agent wallet spend signature payload tuple")
}

fn encode_agent_wallet_approve_signature_payload(
    payload: &AgentWalletApprovePayload,
) -> Result<Vec<u8>> {
    encode_agent_wallet_approve_provenance_payload(
        payload.apartment_name.as_str(),
        payload.request_id.as_str(),
    )
    .wrap_err("failed to encode agent wallet approve signature payload tuple")
}

fn encode_agent_message_send_signature_payload(
    payload: &AgentMessageSendPayload,
) -> Result<Vec<u8>> {
    encode_agent_message_send_provenance_payload(
        payload.from_apartment.as_str(),
        payload.to_apartment.as_str(),
        payload.channel.as_str(),
        payload.payload.as_str(),
    )
    .wrap_err("failed to encode agent message send signature payload tuple")
}

fn encode_agent_message_ack_signature_payload(payload: &AgentMessageAckPayload) -> Result<Vec<u8>> {
    encode_agent_message_ack_provenance_payload(
        payload.apartment_name.as_str(),
        payload.message_id.as_str(),
    )
    .wrap_err("failed to encode agent message ack signature payload tuple")
}

fn encode_agent_artifact_allow_signature_payload(
    payload: &AgentArtifactAllowPayload,
) -> Result<Vec<u8>> {
    encode_agent_artifact_allow_provenance_payload(
        payload.apartment_name.as_str(),
        payload.artifact_hash.as_str(),
        payload.provenance_hash.as_deref(),
    )
    .wrap_err("failed to encode agent artifact allow signature payload tuple")
}

fn encode_agent_autonomy_run_signature_payload(
    payload: &AgentAutonomyRunPayload,
) -> Result<Vec<u8>> {
    encode_agent_autonomy_run_provenance_payload(
        payload.apartment_name.as_str(),
        payload.artifact_hash.as_str(),
        payload.provenance_hash.as_deref(),
        payload.budget_units,
        payload.run_label.as_str(),
        payload.workflow_input_json.as_deref(),
    )
    .wrap_err("failed to encode agent autonomy run signature payload tuple")
}

fn encode_model_host_advertise_signature_payload(
    payload: &ModelHostAdvertisePayload,
) -> Result<Vec<u8>> {
    encode_model_host_advertise_provenance_payload(&payload.capability)
        .wrap_err("failed to encode model host advertise signature payload tuple")
}

fn encode_training_job_start_signature_payload(
    payload: &TrainingJobStartPayload,
) -> Result<Vec<u8>> {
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
    )
    .wrap_err("failed to encode training job start signature payload tuple")
}

fn encode_training_job_checkpoint_signature_payload(
    payload: &TrainingJobCheckpointPayload,
) -> Result<Vec<u8>> {
    encode_training_job_checkpoint_provenance_payload(
        payload.service_name.as_str(),
        payload.job_id.as_str(),
        payload.completed_step,
        payload.checkpoint_size_bytes,
        payload.metrics_hash,
    )
    .wrap_err("failed to encode training job checkpoint signature payload tuple")
}

fn encode_training_job_retry_signature_payload(
    payload: &TrainingJobRetryPayload,
) -> Result<Vec<u8>> {
    encode_training_job_retry_provenance_payload(
        payload.service_name.as_str(),
        payload.job_id.as_str(),
        payload.reason.as_str(),
    )
    .wrap_err("failed to encode training job retry signature payload tuple")
}

fn encode_model_artifact_register_signature_payload(
    payload: &ModelArtifactRegisterPayload,
) -> Result<Vec<u8>> {
    encode_model_artifact_register_provenance_payload(
        payload.service_name.as_str(),
        payload.model_name.as_str(),
        payload.training_job_id.as_str(),
        payload.weight_artifact_hash,
        payload.dataset_ref.as_str(),
        payload.training_config_hash,
        payload.reproducibility_hash,
        payload.provenance_attestation_hash,
    )
    .wrap_err("failed to encode model artifact register signature payload tuple")
}

fn encode_model_weight_register_signature_payload(
    payload: &ModelWeightRegisterPayload,
) -> Result<Vec<u8>> {
    encode_model_weight_register_provenance_payload(
        payload.service_name.as_str(),
        payload.model_name.as_str(),
        payload.weight_version.as_str(),
        payload.training_job_id.as_str(),
        payload.parent_version.as_deref(),
        payload.weight_artifact_hash,
        payload.dataset_ref.as_str(),
        payload.training_config_hash,
        payload.reproducibility_hash,
        payload.provenance_attestation_hash,
    )
    .wrap_err("failed to encode model weight register signature payload tuple")
}

fn encode_model_weight_promote_signature_payload(
    payload: &ModelWeightPromotePayload,
) -> Result<Vec<u8>> {
    encode_model_weight_promote_provenance_payload(
        payload.service_name.as_str(),
        payload.model_name.as_str(),
        payload.weight_version.as_str(),
        payload.gate_approved,
        payload.gate_report_hash,
    )
    .wrap_err("failed to encode model weight promote signature payload tuple")
}

fn encode_model_weight_rollback_signature_payload(
    payload: &ModelWeightRollbackPayload,
) -> Result<Vec<u8>> {
    encode_model_weight_rollback_provenance_payload(
        payload.service_name.as_str(),
        payload.model_name.as_str(),
        payload.target_version.as_str(),
        payload.reason.as_str(),
    )
    .wrap_err("failed to encode model weight rollback signature payload tuple")
}

fn encode_hf_deploy_signature_payload(payload: &HfDeployPayload) -> Result<Vec<u8>> {
    let resolved_revision = resolve_hf_revision_arg(payload.revision.as_deref())?;
    encode_hf_shared_lease_join_provenance_payload(
        payload.repo_id.as_str(),
        resolved_revision.as_str(),
        payload.model_name.as_str(),
        payload.service_name.as_str(),
        payload.apartment_name.as_deref(),
        payload.storage_class,
        payload.lease_term_ms,
        &payload.lease_asset_definition_id,
        &payload.base_fee,
    )
    .wrap_err("failed to encode hf deploy signature payload tuple")
}

fn encode_hf_lease_leave_signature_payload(payload: &HfLeaseLeavePayload) -> Result<Vec<u8>> {
    let resolved_revision = resolve_hf_revision_arg(payload.revision.as_deref())?;
    encode_hf_shared_lease_leave_provenance_payload(
        payload.repo_id.as_str(),
        resolved_revision.as_str(),
        payload.storage_class,
        payload.lease_term_ms,
        payload.service_name.as_deref(),
        payload.apartment_name.as_deref(),
    )
    .wrap_err("failed to encode hf lease leave signature payload tuple")
}

fn encode_hf_lease_renew_signature_payload(payload: &HfDeployPayload) -> Result<Vec<u8>> {
    let resolved_revision = resolve_hf_revision_arg(payload.revision.as_deref())?;
    encode_hf_shared_lease_renew_provenance_payload(
        payload.repo_id.as_str(),
        resolved_revision.as_str(),
        payload.model_name.as_str(),
        payload.service_name.as_str(),
        payload.apartment_name.as_deref(),
        payload.storage_class,
        payload.lease_term_ms,
        &payload.lease_asset_definition_id,
        &payload.base_fee,
    )
    .wrap_err("failed to encode hf lease renew signature payload tuple")
}

fn soracloud_submission_config() -> Result<ClientConfig> {
    SORACLOUD_SUBMISSION_CONFIG.with(|slot| {
        slot.borrow()
            .clone()
            .ok_or_else(|| eyre!("Soracloud submission config is not initialized"))
    })
}

fn soracloud_fee_payment() -> Result<FeePaymentIntent> {
    SORACLOUD_FEE_PAYMENT.with(|slot| match slot.borrow().as_ref() {
        Some(Ok(intent)) => Ok(intent.clone()),
        Some(Err(error)) => Err(eyre!(error.clone())),
        None => Err(eyre!(
            "Soracloud fee payment selection is not initialized; pass --fee-payer authority or an exact sponsor program and revision"
        )),
    })
}

fn load_soracloud_http_witness(path: &Path) -> Result<CanonicalRequestWitnessV1> {
    let mut file = fs::File::open(path)
        .wrap_err_with(|| format!("failed to open Soracloud witness file `{}`", path.display()))?;
    let file_bytes = file
        .metadata()
        .wrap_err_with(|| {
            format!(
                "failed to inspect Soracloud witness file `{}`",
                path.display()
            )
        })?
        .len();
    if file_bytes > SORACLOUD_HTTP_WITNESS_FILE_MAX_BYTES_V1 {
        return Err(eyre!(
            "Soracloud witness file `{}` exceeds the V1 limit of {SORACLOUD_HTTP_WITNESS_FILE_MAX_BYTES_V1} bytes",
            path.display()
        ));
    }
    let file_bytes = usize::try_from(file_bytes)
        .wrap_err("Soracloud witness file length exceeds platform capacity")?;
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(file_bytes)
        .wrap_err_with(|| format!("failed to reserve {file_bytes} Soracloud witness bytes"))?;
    bytes.resize(file_bytes, 0);
    file.read_exact(&mut bytes)
        .wrap_err_with(|| format!("failed to read Soracloud witness file `{}`", path.display()))?;
    let mut trailing = [0_u8; 1];
    if file.read(&mut trailing).wrap_err_with(|| {
        format!(
            "failed to finish Soracloud witness file `{}`",
            path.display()
        )
    })? != 0
    {
        return Err(eyre!(
            "Soracloud witness file `{}` changed while it was being read",
            path.display()
        ));
    }
    let witness: CanonicalRequestWitnessV1 = json::from_slice(&bytes).wrap_err_with(|| {
        format!(
            "failed to decode Soracloud witness file `{}`",
            path.display()
        )
    })?;
    if witness.schema_version != CANONICAL_REQUEST_WITNESS_VERSION_V1 {
        return Err(eyre!(
            "unsupported Soracloud witness schema_version `{}` in `{}`",
            witness.schema_version,
            path.display()
        ));
    }
    Ok(witness)
}

fn build_soracloud_mutation_auth_headers(
    submission_config: &ClientConfig,
    endpoint: &reqwest::Url,
    body: &[u8],
) -> Result<Vec<(&'static str, String)>> {
    build_soracloud_mutation_auth_headers_with_rng(submission_config, endpoint, body, &mut OsRng)
}

fn build_soracloud_mutation_auth_headers_with_rng<R: TryCryptoRng>(
    submission_config: &ClientConfig,
    endpoint: &reqwest::Url,
    body: &[u8],
    rng: &mut R,
) -> Result<Vec<(&'static str, String)>> {
    if let Some(witness_file) = submission_config.soracloud_http_witness_file.as_deref() {
        let witness = load_soracloud_http_witness(witness_file)?;
        if witness.subject_account != submission_config.account {
            return Err(eyre!(
                "Soracloud witness subject_account `{}` does not match configured account `{}`",
                witness.subject_account,
                submission_config.account
            ));
        }
        let expected_hash = canonical_network_request_hash(
            &submission_config.network_id,
            &reqwest::Method::POST,
            endpoint,
            body,
        )?;
        if witness.canonical_request_hash != expected_hash {
            return Err(eyre!(
                "Soracloud witness canonical_request_hash does not match the POST {} request",
                endpoint.path()
            ));
        }
        let witness_header = canonical_request_witness_header_value(&witness)
            .wrap_err("failed to encode Soracloud witness header")?;
        let mut headers = Vec::new();
        headers
            .try_reserve_exact(1)
            .wrap_err("failed to reserve Soracloud witness header")?;
        headers.push((HEADER_IROHA_WITNESS, witness_header));
        return Ok(headers);
    }

    build_soracloud_signature_auth_headers_with_rng(submission_config, "POST", endpoint, body, rng)
}

fn build_soracloud_read_auth_headers(
    submission_config: &ClientConfig,
    endpoint: &reqwest::Url,
) -> Result<Vec<(&'static str, String)>> {
    build_soracloud_signature_auth_headers_with_rng(
        submission_config,
        "GET",
        endpoint,
        &[],
        &mut OsRng,
    )
}

fn build_soracloud_signature_auth_headers_with_rng<R: TryCryptoRng>(
    submission_config: &ClientConfig,
    method: &str,
    endpoint: &reqwest::Url,
    body: &[u8],
    rng: &mut R,
) -> Result<Vec<(&'static str, String)>> {
    let timestamp_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX);
    let mut nonce_bytes = [0_u8; 16];
    rng.try_fill_bytes(&mut nonce_bytes)
        .map_err(|error| eyre!("Soracloud request signature nonce OS RNG failed: {error}"))?;
    let nonce_encoded_bytes = nonce_bytes
        .len()
        .checked_mul(2)
        .ok_or_else(|| eyre!("Soracloud request signature nonce length exceeds capacity"))?;
    let mut nonce_encoded = Vec::new();
    nonce_encoded
        .try_reserve_exact(nonce_encoded_bytes)
        .wrap_err("failed to reserve Soracloud request signature nonce")?;
    nonce_encoded.resize(nonce_encoded_bytes, 0);
    hex::encode_to_slice(nonce_bytes, &mut nonce_encoded)
        .wrap_err("failed to encode Soracloud request signature nonce")?;
    let nonce = String::from_utf8(nonce_encoded)
        .wrap_err("Soracloud request signature nonce is not UTF-8")?;
    let method = reqwest::Method::from_bytes(method.as_bytes())
        .wrap_err("invalid Soracloud canonical request method")?;
    let message = canonical_network_request_signature_message(
        &submission_config.network_id,
        &method,
        endpoint,
        body,
        timestamp_ms,
        &nonce,
    )?;
    let signature = sign_soracloud_payload(&submission_config.key_pair, &message)?;
    let account = canonical_request_account_header_value(&submission_config.account)?;
    let signature = canonical_request_signature_header_value(&signature)?;
    let timestamp = canonical_request_timestamp_header_value(timestamp_ms)?;
    let mut headers = Vec::new();
    headers
        .try_reserve_exact(4)
        .wrap_err("failed to reserve Soracloud canonical auth headers")?;
    headers.push((HEADER_IROHA_ACCOUNT, account));
    headers.push((HEADER_IROHA_SIGNATURE, signature));
    headers.push((HEADER_IROHA_TIMESTAMP_MS, timestamp));
    headers.push((HEADER_IROHA_NONCE, nonce));
    Ok(headers)
}

fn decode_soracloud_tx_instructions(payload: &json::Value) -> Result<Vec<InstructionBox>> {
    let instructions = payload
        .get("tx_instructions")
        .and_then(json::Value::as_array)
        .ok_or_else(|| eyre!("Soracloud mutation draft response is missing `tx_instructions`"))?;
    let mut decoded = Vec::with_capacity(instructions.len());
    for entry in instructions {
        let wire_id = entry
            .get("wire_id")
            .and_then(json::Value::as_str)
            .ok_or_else(|| eyre!("Soracloud tx instruction is missing `wire_id`"))?;
        let payload_hex = entry
            .get("payload_hex")
            .and_then(json::Value::as_str)
            .ok_or_else(|| eyre!("Soracloud tx instruction is missing `payload_hex`"))?;
        let payload_bytes = hex::decode(payload_hex)
            .wrap_err("failed to decode Soracloud tx instruction hex payload")?;
        let instruction = decode_instruction_from_pair(wire_id, &payload_bytes)
            .wrap_err("failed to decode Soracloud instruction skeleton")?;
        decoded.push(instruction);
    }
    Ok(decoded)
}

fn submit_soracloud_draft_transaction(
    torii_url: &str,
    timeout_secs: u64,
    instructions: Vec<InstructionBox>,
) -> Result<Option<Hash>> {
    if instructions.is_empty() {
        return Ok(None);
    }
    let mut config = soracloud_submission_config()?;
    config.torii_api_url = url::Url::parse(torii_url)
        .wrap_err_with(|| format!("invalid --torii-url `{torii_url}`"))?;
    config.torii_request_timeout = Duration::from_secs(timeout_secs.max(1));
    let client = Client::new(config);
    let requested_fee_payment = soracloud_fee_payment()?;
    let executable = Executable::Instructions(instructions.into());
    let mut payload = client
        .try_build_transaction_payload(
            executable,
            requested_fee_payment.clone(),
            Metadata::default(),
        )
        .wrap_err("failed to build exact unsigned Soracloud mutation payload")?;
    let quote = client
        .quote_fees(&payload)
        .wrap_err("failed to quote exact Soracloud mutation fees")?;
    if !requested_fee_payment.has_same_payer_and_gas_bound(&quote.intent) {
        return Err(eyre!(
            "fee quote changed the selected payer, sponsor revision, or gas bound"
        ));
    }
    quote
        .intent
        .validate()
        .wrap_err("fee quote returned an invalid Soracloud payment intent")?;
    payload.fee_payment = quote.intent;
    let transaction = client
        .try_sign_transaction_payload(payload)
        .wrap_err("failed to sign the exact quoted Soracloud mutation payload")?;
    client
        .submit_transaction_blocking(&transaction)
        .map(Into::into)
        .map(Some)
        .wrap_err("failed to submit Soracloud mutation transaction")
}

fn extract_json_field(payload: &json::Value, field: &str) -> Result<Option<json::Value>> {
    Ok(payload
        .as_object()
        .map(|root| root.get(field).cloned())
        .flatten())
}

#[derive(Clone, Copy)]
struct ControlPlane<'a> {
    torii_url: &'a str,
    api_token: Option<&'a str>,
    timeout_secs: u64,
}

impl<'a> ControlPlane<'a> {
    const fn new(torii_url: &'a str, api_token: Option<&'a str>, timeout_secs: u64) -> Self {
        Self {
            torii_url,
            api_token,
            timeout_secs,
        }
    }

    fn post<T: JsonSerialize + ?Sized>(
        self,
        endpoint_path: &str,
        request_payload: &T,
    ) -> Result<json::Value> {
        post_torii_soracloud_mutation(
            self.torii_url,
            endpoint_path,
            request_payload,
            self.api_token,
            self.timeout_secs,
        )
        .map(|(_, payload)| payload)
    }
}

fn post_torii_soracloud_mutation<T>(
    torii_url: &str,
    endpoint_path: &str,
    request_payload: &T,
    api_token: Option<&str>,
    timeout_secs: u64,
) -> Result<(String, norito::json::Value)>
where
    T: JsonSerialize + ?Sized,
{
    let endpoint = torii_endpoint(torii_url, endpoint_path)?;
    let body = json::to_vec(request_payload)
        .wrap_err("failed to encode soracloud mutation request payload")?;
    post_torii_soracloud_mutation_body(
        torii_url,
        endpoint_path,
        endpoint,
        body,
        api_token,
        timeout_secs,
    )
}

fn post_torii_soracloud_mutation_body(
    torii_url: &str,
    endpoint_path: &str,
    endpoint: reqwest::Url,
    body: Vec<u8>,
    api_token: Option<&str>,
    timeout_secs: u64,
) -> Result<(String, norito::json::Value)> {
    let submission_config = soracloud_submission_config()?;
    let auth_headers = build_soracloud_mutation_auth_headers(&submission_config, &endpoint, &body)?;

    let timeout = Duration::from_secs(timeout_secs.max(1));
    let client = BlockingHttpClient::builder()
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .build()
        .wrap_err("failed to build HTTP client for soracloud mutation")?;

    let mut request = client
        .post(endpoint.clone())
        .header(header::ACCEPT, HeaderValue::from_static("application/json"))
        .header(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        )
        .body(body);
    for (name, value) in auth_headers {
        request = request.header(name, value);
    }
    if let Some(token) = api_token {
        request = request.header("x-api-token", token);
    }

    let response = request
        .send()
        .wrap_err_with(|| format!("failed to call `{}`", endpoint.as_str()))?;
    let status = response.status();
    let body = response
        .bytes()
        .wrap_err("failed to read Torii mutation response body")?;
    if !status.is_success() {
        let body_text = String::from_utf8_lossy(&body);
        return Err(eyre!(
            "Torii /{endpoint_path} returned {}: {}",
            status,
            body_text
        ));
    }
    let mut payload: norito::json::Value =
        json::from_slice(&body).wrap_err("failed to decode Torii mutation JSON payload")?;
    let instructions = decode_soracloud_tx_instructions(&payload)?;
    let submitted_tx_hash =
        submit_soracloud_draft_transaction(torii_url, timeout_secs, instructions)?;
    if let Some(root) = payload.as_object_mut() {
        root.insert(
            "submitted_tx_hash".to_owned(),
            json::to_value(&submitted_tx_hash)?,
        );
        root.insert(
            "submission_mode".to_owned(),
            json::Value::String(
                if submitted_tx_hash.is_some() {
                    "client_signed"
                } else {
                    "client_signed_noop"
                }
                .to_owned(),
            ),
        );
    }
    Ok((endpoint.to_string(), payload))
}

fn action_value(label: &str) -> json::Value {
    norito::json!({ "action": label })
}

fn merge_submission_metadata(
    target: &mut json::Value,
    mutation_payload: &json::Value,
) -> Result<()> {
    let Some(root) = target.as_object_mut() else {
        return Err(eyre!(
            "expected JSON object when merging Soracloud submission metadata"
        ));
    };
    if let Some(value) = extract_json_field(mutation_payload, "submitted_tx_hash")? {
        root.insert("submitted_tx_hash".to_owned(), value);
    }
    if let Some(value) = extract_json_field(mutation_payload, "submission_mode")? {
        root.insert("submission_mode".to_owned(), value);
    }
    Ok(())
}

fn control_plane_service_from_status<'a>(
    payload: &'a json::Value,
    service_name: &str,
) -> Result<&'a json::Value> {
    payload
        .get("control_plane")
        .and_then(json::Value::as_object)
        .and_then(|control_plane| control_plane.get("services"))
        .and_then(json::Value::as_array)
        .and_then(|services| {
            services.iter().find(|service| {
                service
                    .get("service_name")
                    .and_then(json::Value::as_str)
                    .is_some_and(|name| name == service_name)
            })
        })
        .ok_or_else(|| {
            eyre!(
                "service `{service_name}` not found in authoritative Soracloud control-plane status"
            )
        })
}

fn agent_apartment_from_status<'a>(
    payload: &'a json::Value,
    apartment_name: &str,
) -> Result<&'a json::Value> {
    payload
        .get("apartments")
        .and_then(json::Value::as_array)
        .and_then(|apartments| {
            apartments.iter().find(|apartment| {
                apartment
                    .get("apartment_name")
                    .and_then(json::Value::as_str)
                    .is_some_and(|name| name == apartment_name)
            })
        })
        .ok_or_else(|| {
            eyre!("apartment `{apartment_name}` not found in authoritative Soracloud agent status")
        })
}

fn mailbox_message_from_status<'a>(
    payload: &'a json::Value,
    from_apartment: &str,
    channel: &str,
    message_payload: &str,
) -> Result<&'a json::Value> {
    payload
        .get("messages")
        .and_then(json::Value::as_array)
        .and_then(|messages| {
            messages.iter().find(|message| {
                message
                    .get("from_apartment")
                    .and_then(json::Value::as_str)
                    .is_some_and(|value| value == from_apartment)
                    && message
                        .get("channel")
                        .and_then(json::Value::as_str)
                        .is_some_and(|value| value == channel)
                    && message
                        .get("payload")
                        .and_then(json::Value::as_str)
                        .is_some_and(|value| value == message_payload)
            })
        })
        .ok_or_else(|| {
            eyre!(
                "mailbox message from `{from_apartment}` on channel `{channel}` was not found in authoritative status"
            )
        })
}

fn build_service_mutation_output(
    mutation_payload: json::Value,
    status_payload: &json::Value,
    service_name: &str,
    action_label: &str,
) -> Result<json::Value> {
    let mut output = control_plane_service_from_status(status_payload, service_name)?.clone();
    let service = output
        .as_object()
        .ok_or_else(|| eyre!("service snapshot must be a JSON object"))?
        .clone();
    let Some(root) = output.as_object_mut() else {
        return Err(eyre!("service snapshot must be a JSON object"));
    };
    root.insert("action".to_owned(), action_value(action_label));
    if let Some(rollout) = service
        .get("active_rollout")
        .or_else(|| service.get("last_rollout"))
        .and_then(json::Value::as_object)
    {
        if let Some(value) = rollout.get("rollout_handle").cloned() {
            root.insert("rollout_handle".to_owned(), value);
        }
        if let Some(value) = rollout.get("stage").cloned() {
            root.insert("rollout_stage".to_owned(), value.clone());
            root.insert("stage".to_owned(), value);
        }
        if let Some(value) = rollout.get("traffic_percent").cloned() {
            root.insert("traffic_percent".to_owned(), value);
        }
    }
    merge_submission_metadata(&mut output, &mutation_payload)?;
    Ok(output)
}

fn build_agent_mutation_output(
    mutation_payload: json::Value,
    status_payload: &json::Value,
    apartment_name: &str,
    action_label: &str,
) -> Result<json::Value> {
    let mut output = agent_apartment_from_status(status_payload, apartment_name)?.clone();
    let apartment = output
        .as_object()
        .ok_or_else(|| eyre!("agent apartment snapshot must be a JSON object"))?
        .clone();
    let Some(root) = output.as_object_mut() else {
        return Err(eyre!("agent apartment snapshot must be a JSON object"));
    };
    root.insert("action".to_owned(), action_value(action_label));
    if let Some(value) = apartment.get("pending_wallet_request_count").cloned() {
        root.insert("pending_request_count".to_owned(), value);
    }
    if let Some(value) = apartment.get("autonomy_budget_remaining_units").cloned() {
        root.insert("budget_remaining_units".to_owned(), value);
    }
    if let Some(value) = apartment.get("artifact_allowlist_count").cloned() {
        root.insert("allowlist_count".to_owned(), value);
    }
    if let Some(value) = apartment.get("autonomy_run_count").cloned() {
        root.insert("run_count".to_owned(), value);
    }
    merge_submission_metadata(&mut output, &mutation_payload)?;
    Ok(output)
}

fn fetch_and_build_agent_mutation_output(
    mutation_payload: json::Value,
    torii_url: &str,
    apartment_name: &str,
    api_token: Option<&str>,
    timeout_secs: u64,
    action_label: &str,
) -> Result<json::Value> {
    let (_, status_payload) = fetch_torii_soracloud_agent_status(
        torii_url,
        Some(apartment_name),
        api_token,
        timeout_secs,
    )?;
    build_agent_mutation_output(
        mutation_payload,
        &status_payload,
        apartment_name,
        action_label,
    )
}

fn build_hf_mutation_output(
    mutation_payload: json::Value,
    status_payload: &json::Value,
) -> Result<json::Value> {
    let mut output = status_payload.clone();
    let latest_action = status_payload
        .get("latest_audit_event")
        .and_then(json::Value::as_object)
        .and_then(|event| event.get("action"))
        .cloned();
    let Some(root) = output.as_object_mut() else {
        return Err(eyre!("hf shared-lease status must be a JSON object"));
    };
    if let Some(value) = latest_action {
        root.insert("action".to_owned(), value);
    }
    merge_submission_metadata(&mut output, &mutation_payload)?;
    Ok(output)
}

fn build_wallet_spend_output(
    mutation_payload: json::Value,
    status_payload: &json::Value,
    apartment_name: &str,
) -> Result<json::Value> {
    let mut output = build_agent_mutation_output(
        mutation_payload,
        status_payload,
        apartment_name,
        "WalletSpendRequested",
    )?;
    let last_active_sequence = output
        .get("last_active_sequence")
        .and_then(json::Value::as_u64)
        .ok_or_else(|| eyre!("agent status is missing `last_active_sequence`"))?;
    let Some(root) = output.as_object_mut() else {
        return Err(eyre!("wallet spend output must be a JSON object"));
    };
    root.insert(
        "request_id".to_owned(),
        json::Value::String(format!("{apartment_name}:wallet:{last_active_sequence}")),
    );
    Ok(output)
}

fn build_message_send_output(
    mutation_payload: json::Value,
    mailbox_status_payload: &json::Value,
    from_apartment: &str,
    channel: &str,
    message_payload: &str,
) -> Result<json::Value> {
    let mut output = mailbox_status_payload.clone();
    let message_id = mailbox_message_from_status(
        mailbox_status_payload,
        from_apartment,
        channel,
        message_payload,
    )?
    .get("message_id")
    .and_then(json::Value::as_str)
    .ok_or_else(|| eyre!("mailbox status entry is missing `message_id`"))?
    .to_owned();
    let Some(root) = output.as_object_mut() else {
        return Err(eyre!("mailbox status must be a JSON object"));
    };
    root.insert("action".to_owned(), action_value("MessageEnqueued"));
    root.insert("message_id".to_owned(), json::Value::String(message_id));
    merge_submission_metadata(&mut output, &mutation_payload)?;
    Ok(output)
}

fn build_message_ack_output(
    mutation_payload: json::Value,
    mailbox_status_payload: &json::Value,
    message_id: &str,
) -> Result<json::Value> {
    let mut output = mailbox_status_payload.clone();
    let Some(root) = output.as_object_mut() else {
        return Err(eyre!("mailbox status must be a JSON object"));
    };
    root.insert("action".to_owned(), action_value("MessageAcknowledged"));
    root.insert(
        "message_id".to_owned(),
        json::Value::String(message_id.to_owned()),
    );
    merge_submission_metadata(&mut output, &mutation_payload)?;
    Ok(output)
}

fn find_agent_autonomy_run_id(
    status_payload: &json::Value,
    artifact_hash: &str,
    provenance_hash: Option<&str>,
    run_label: &str,
) -> Result<String> {
    let runs = status_payload
        .get("recent_runs")
        .and_then(json::Value::as_array)
        .ok_or_else(|| eyre!("agent autonomy status response is missing `recent_runs`"))?;
    let matched = runs
        .iter()
        .filter(|entry| {
            entry.get("artifact_hash").and_then(json::Value::as_str) == Some(artifact_hash)
                && entry.get("run_label").and_then(json::Value::as_str) == Some(run_label)
                && entry.get("provenance_hash").and_then(json::Value::as_str) == provenance_hash
        })
        .max_by_key(|entry| {
            entry.get("approved_sequence")
                .and_then(json::Value::as_u64)
                .unwrap_or(0)
        })
        .ok_or_else(|| {
            eyre!(
                "failed to resolve approved autonomy run for artifact `{artifact_hash}` and label `{run_label}`"
            )
        })?;
    matched
        .get("run_id")
        .and_then(json::Value::as_str)
        .map(ToOwned::to_owned)
        .ok_or_else(|| eyre!("agent autonomy status entry is missing `run_id`"))
}

fn send_torii_soracloud_authenticated_get(
    endpoint: reqwest::Url,
    api_token: Option<&str>,
    timeout_secs: u64,
    client_error: &'static str,
    body_error: &'static str,
) -> Result<(reqwest::Url, reqwest::StatusCode, Vec<u8>)> {
    let submission_config = soracloud_submission_config()
        .wrap_err("Soracloud protected GET requires an initialized local account signer")?;
    let auth_headers = build_soracloud_read_auth_headers(&submission_config, &endpoint)?;
    let client = BlockingHttpClient::builder()
        .timeout(Duration::from_secs(timeout_secs.max(1)))
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .build()
        .wrap_err(client_error)?;
    let mut request = client
        .get(endpoint.clone())
        .header(header::ACCEPT, HeaderValue::from_static("application/json"));
    for (name, value) in auth_headers {
        request = request.header(name, value);
    }
    if let Some(token) = api_token {
        request = request.header("x-api-token", token);
    }
    let response = request
        .send()
        .wrap_err_with(|| format!("failed to fetch `{}`", endpoint.as_str()))?;
    let status = response.status();
    let body = response.bytes().wrap_err(body_error)?.to_vec();
    Ok((endpoint, status, body))
}

fn fetch_torii_soracloud_json(
    endpoint: reqwest::Url,
    api_token: Option<&str>,
    timeout_secs: u64,
    client_error: &'static str,
    body_error: &'static str,
    route_label: &str,
    decode_error: &'static str,
) -> Result<(String, norito::json::Value)> {
    let (endpoint, status, body) = send_torii_soracloud_authenticated_get(
        endpoint,
        api_token,
        timeout_secs,
        client_error,
        body_error,
    )?;
    if !status.is_success() {
        return Err(eyre!(
            "Torii {route_label} returned {}: {}",
            status,
            String::from_utf8_lossy(&body)
        ));
    }
    let payload = json::from_slice(&body).wrap_err(decode_error)?;
    Ok((endpoint.to_string(), payload))
}

fn fetch_torii_soracloud_status(
    torii_url: &str,
    service_name: Option<&str>,
    api_token: Option<&str>,
    timeout_secs: u64,
) -> Result<(String, norito::json::Value)> {
    let endpoint = torii_endpoint(torii_url, "v1/soracloud/status")?;

    let (_, mut payload) = fetch_torii_soracloud_json(
        endpoint.clone(),
        api_token,
        timeout_secs,
        "failed to build HTTP client for soracloud status",
        "failed to read Torii status response body",
        "/v1/soracloud/status",
        "failed to decode Torii soracloud status JSON payload",
    )?;
    filter_soracloud_status_payload(&mut payload, service_name);
    Ok((endpoint.to_string(), payload))
}

fn fetch_torii_soracloud_app_infra_status(
    torii_url: &str,
    app_name: Option<&str>,
    api_token: Option<&str>,
    timeout_secs: u64,
) -> Result<(String, norito::json::Value)> {
    let mut endpoint = reqwest::Url::parse(torii_url)
        .wrap_err_with(|| format!("invalid --torii-url `{torii_url}`"))?;
    if let Some(app_name) = app_name.map(str::trim).filter(|value| !value.is_empty()) {
        let app_name = app_name
            .parse::<Name>()
            .map(|name| name.to_string())
            .wrap_err("invalid app name for /v1/soracloud/apps/{app_name}/status")?;
        endpoint = endpoint
            .join(&format!("v1/soracloud/apps/{app_name}/status"))
            .wrap_err(
                "failed to derive /v1/soracloud/apps/{app_name}/status URL from --torii-url",
            )?;
    } else {
        endpoint = endpoint
            .join("v1/soracloud/apps/status")
            .wrap_err("failed to derive /v1/soracloud/apps/status URL from --torii-url")?;
    }

    fetch_torii_soracloud_json(
        endpoint,
        api_token,
        timeout_secs,
        "failed to build HTTP client for soracloud app infra status",
        "failed to read Torii app infra status response body",
        "/v1/soracloud/apps/status",
        "failed to decode Torii soracloud app infra status JSON payload",
    )
}

fn filter_soracloud_status_payload(payload: &mut norito::json::Value, service_name: Option<&str>) {
    let Some(service_name) = service_name
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return;
    };
    let Some(root) = payload.as_object_mut() else {
        return;
    };
    let Some(control_plane) = root.get_mut("control_plane") else {
        return;
    };
    let Some(control_plane_map) = control_plane.as_object_mut() else {
        return;
    };
    let filtered_service_count = {
        let Some(services) = control_plane_map
            .get_mut("services")
            .and_then(norito::json::Value::as_array_mut)
        else {
            return;
        };

        services.retain(|entry| {
            entry
                .as_object()
                .and_then(|service| service.get("service_name"))
                .and_then(norito::json::Value::as_str)
                == Some(service_name)
        });
        u64::try_from(services.len()).unwrap_or(u64::MAX)
    };

    if let Some(service_count) = control_plane_map.get_mut("service_count") {
        *service_count = norito::json::Value::from(filtered_service_count);
    }
    if let Some(audit_events) = control_plane_map
        .get_mut("recent_audit_events")
        .and_then(norito::json::Value::as_array_mut)
    {
        audit_events.retain(|entry| {
            entry
                .as_object()
                .and_then(|event| event.get("service_name"))
                .and_then(norito::json::Value::as_str)
                == Some(service_name)
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn fetch_torii_soracloud_service_material_status(
    torii_url: &str,
    service_name: &str,
    material_name: Option<&str>,
    material_flag: &str,
    query_key: &str,
    endpoint_path: &str,
    api_token: Option<&str>,
    timeout_secs: u64,
    client_error: &'static str,
    body_error: &'static str,
    decode_error: &'static str,
) -> Result<(String, norito::json::Value)> {
    let service_name = service_name
        .trim()
        .parse::<Name>()
        .map(|name| name.to_string())
        .wrap_err("invalid --service-name")?;
    let material_name = material_name
        .map(|value| parse_service_material_name_arg(material_flag, value))
        .transpose()?;
    let mut endpoint = torii_endpoint(torii_url, endpoint_path)?;
    {
        let mut query = endpoint.query_pairs_mut();
        query.append_pair("service_name", service_name.as_str());
        if let Some(material_name) = material_name.as_deref() {
            query.append_pair(query_key, material_name);
        }
    }
    let route_label = format!("/{endpoint_path}");
    fetch_torii_soracloud_json(
        endpoint,
        api_token,
        timeout_secs,
        client_error,
        body_error,
        &route_label,
        decode_error,
    )
}

fn fetch_torii_soracloud_service_config_status(
    torii_url: &str,
    service_name: &str,
    config_name: Option<&str>,
    api_token: Option<&str>,
    timeout_secs: u64,
) -> Result<(String, norito::json::Value)> {
    fetch_torii_soracloud_service_material_status(
        torii_url,
        service_name,
        config_name,
        "--config-name",
        "config_name",
        "v1/soracloud/service/config/status",
        api_token,
        timeout_secs,
        "failed to build HTTP client for soracloud service config status",
        "failed to read Torii service config status response body",
        "failed to decode Torii service config status JSON payload",
    )
}

fn fetch_torii_soracloud_service_secret_status(
    torii_url: &str,
    service_name: &str,
    secret_name: Option<&str>,
    api_token: Option<&str>,
    timeout_secs: u64,
) -> Result<(String, norito::json::Value)> {
    fetch_torii_soracloud_service_material_status(
        torii_url,
        service_name,
        secret_name,
        "--secret-name",
        "secret_name",
        "v1/soracloud/service/secret/status",
        api_token,
        timeout_secs,
        "failed to build HTTP client for soracloud service secret status",
        "failed to read Torii service secret status response body",
        "failed to decode Torii service secret status JSON payload",
    )
}

fn fetch_torii_soracloud_agent_status(
    torii_url: &str,
    apartment_name: Option<&str>,
    api_token: Option<&str>,
    timeout_secs: u64,
) -> Result<(String, norito::json::Value)> {
    let mut endpoint = torii_endpoint(torii_url, "v1/soracloud/agent/status")?;
    if let Some(apartment_name) = apartment_name
        && !apartment_name.trim().is_empty()
    {
        endpoint
            .query_pairs_mut()
            .append_pair("apartment_name", apartment_name.trim());
    }

    fetch_torii_soracloud_json(
        endpoint,
        api_token,
        timeout_secs,
        "failed to build HTTP client for soracloud agent status",
        "failed to read Torii agent status response body",
        "/v1/soracloud/agent/status",
        "failed to decode Torii soracloud agent status JSON payload",
    )
}

type StatusFetchErrors = (&'static str, &'static str, &'static str);

fn fetch_torii_soracloud_required_status(
    torii_url: &str,
    endpoint_path: &str,
    query_args: &[(&str, &str, &str)],
    api_token: Option<&str>,
    timeout_secs: u64,
    (client_error, body_error, decode_error): StatusFetchErrors,
) -> Result<(String, norito::json::Value)> {
    for &(flag, _, value) in query_args {
        ensure_nonempty_arg(flag, value.trim())?;
    }
    let mut endpoint = torii_endpoint(torii_url, endpoint_path)?;
    {
        let mut query = endpoint.query_pairs_mut();
        for &(_, key, value) in query_args {
            query.append_pair(key, value.trim());
        }
    }
    let route_label = format!("/{endpoint_path}");
    fetch_torii_soracloud_json(
        endpoint,
        api_token,
        timeout_secs,
        client_error,
        body_error,
        &route_label,
        decode_error,
    )
}

fn fetch_torii_soracloud_agent_mailbox_status(
    torii_url: &str,
    apartment_name: &str,
    api_token: Option<&str>,
    timeout_secs: u64,
) -> Result<(String, norito::json::Value)> {
    fetch_torii_soracloud_required_status(
        torii_url,
        "v1/soracloud/agent/mailbox/status",
        &[("--apartment-name", "apartment_name", apartment_name)],
        api_token,
        timeout_secs,
        (
            "failed to build HTTP client for soracloud agent mailbox status",
            "failed to read Torii agent mailbox status response body",
            "failed to decode Torii soracloud agent mailbox status JSON payload",
        ),
    )
}

fn fetch_torii_soracloud_agent_autonomy_status(
    torii_url: &str,
    apartment_name: &str,
    api_token: Option<&str>,
    timeout_secs: u64,
) -> Result<(String, norito::json::Value)> {
    fetch_torii_soracloud_required_status(
        torii_url,
        "v1/soracloud/agent/autonomy/status",
        &[("--apartment-name", "apartment_name", apartment_name)],
        api_token,
        timeout_secs,
        (
            "failed to build HTTP client for soracloud agent autonomy status",
            "failed to read Torii agent autonomy status response body",
            "failed to decode Torii soracloud agent autonomy status JSON payload",
        ),
    )
}

fn fetch_torii_soracloud_training_job_status(
    torii_url: &str,
    service_name: &str,
    job_id: &str,
    api_token: Option<&str>,
    timeout_secs: u64,
) -> Result<(String, norito::json::Value)> {
    fetch_torii_soracloud_required_status(
        torii_url,
        "v1/soracloud/training/job/status",
        &[
            ("--service-name", "service_name", service_name),
            ("--job-id", "job_id", job_id),
        ],
        api_token,
        timeout_secs,
        (
            "failed to build HTTP client for soracloud training job status",
            "failed to read Torii training job status response body",
            "failed to decode Torii training job status JSON payload",
        ),
    )
}

fn fetch_torii_soracloud_model_artifact_status(
    torii_url: &str,
    service_name: &str,
    training_job_id: &str,
    api_token: Option<&str>,
    timeout_secs: u64,
) -> Result<(String, norito::json::Value)> {
    fetch_torii_soracloud_required_status(
        torii_url,
        "v1/soracloud/model/artifact/status",
        &[
            ("--service-name", "service_name", service_name),
            ("--training-job-id", "training_job_id", training_job_id),
        ],
        api_token,
        timeout_secs,
        (
            "failed to build HTTP client for soracloud model artifact status",
            "failed to read Torii model artifact status response body",
            "failed to decode Torii model artifact status JSON payload",
        ),
    )
}

fn fetch_torii_soracloud_model_weight_status(
    torii_url: &str,
    service_name: &str,
    model_name: &str,
    api_token: Option<&str>,
    timeout_secs: u64,
) -> Result<(String, norito::json::Value)> {
    fetch_torii_soracloud_required_status(
        torii_url,
        "v1/soracloud/model/weight/status",
        &[
            ("--service-name", "service_name", service_name),
            ("--model-name", "model_name", model_name),
        ],
        api_token,
        timeout_secs,
        (
            "failed to build HTTP client for soracloud model weight status",
            "failed to read Torii model weight status response body",
            "failed to decode Torii model weight status JSON payload",
        ),
    )
}

fn fetch_torii_soracloud_uploaded_model_encryption_recipient(
    torii_url: &str,
    api_token: Option<&str>,
    timeout_secs: u64,
) -> Result<(String, norito::json::Value)> {
    let endpoint = torii_endpoint(torii_url, "v1/soracloud/model/upload/encryption-recipient")?;
    fetch_torii_soracloud_json(
        endpoint,
        api_token,
        timeout_secs,
        "failed to build HTTP client for uploaded-model encryption recipient",
        "failed to read Torii uploaded-model encryption recipient response body",
        "/v1/soracloud/model/upload/encryption-recipient",
        "failed to decode Torii uploaded-model encryption recipient JSON payload",
    )
}

#[allow(clippy::too_many_arguments)]
fn fetch_torii_soracloud_uploaded_model_status(
    torii_url: &str,
    endpoint_path: &str,
    service_name: &str,
    weight_version: &str,
    model_id: Option<&str>,
    model_name: Option<&str>,
    bundle_root: Option<Hash>,
    api_token: Option<&str>,
    timeout_secs: u64,
) -> Result<(String, norito::json::Value)> {
    let service_name = service_name.trim();
    let weight_version = weight_version.trim();
    ensure_nonempty_arg("--service-name", service_name)?;
    ensure_nonempty_arg("--weight-version", weight_version)?;
    let model_id = model_id.map(str::trim).filter(|value| !value.is_empty());
    let model_name = model_name.map(str::trim).filter(|value| !value.is_empty());
    if model_id.is_none() && model_name.is_none() {
        return Err(eyre!("--model-id or --model-name is required"));
    }

    let mut endpoint = torii_endpoint(torii_url, endpoint_path)?;
    {
        let mut query = endpoint.query_pairs_mut();
        query.append_pair("service_name", service_name);
        query.append_pair("weight_version", weight_version);
        if let Some(model_id) = model_id {
            query.append_pair("model_id", model_id);
        }
        if let Some(model_name) = model_name {
            query.append_pair("model_name", model_name);
        }
        if let Some(bundle_root) = bundle_root {
            query.append_pair("bundle_root", &json::to_json(&bundle_root)?);
        }
    }
    fetch_torii_soracloud_json(
        endpoint,
        api_token,
        timeout_secs,
        "failed to build HTTP client for uploaded-model status",
        "failed to read Torii uploaded-model status response body",
        &format!("/{endpoint_path}"),
        "failed to decode Torii uploaded-model status JSON payload",
    )
}

const fn storage_class_query_label(storage_class: StorageClass) -> &'static str {
    match storage_class {
        StorageClass::Hot => "Hot",
        StorageClass::Warm => "Warm",
        StorageClass::Cold => "Cold",
    }
}

fn fetch_torii_soracloud_hf_status(
    torii_url: &str,
    repo_id: &str,
    revision: Option<&str>,
    storage_class: StorageClass,
    lease_term_ms: u64,
    account_id: Option<&str>,
    api_token: Option<&str>,
    timeout_secs: u64,
) -> Result<(String, norito::json::Value)> {
    if lease_term_ms == 0 {
        return Err(eyre!("--lease-term-ms must be greater than zero"));
    }
    let repo_id = parse_hf_repo_id_arg(repo_id)?;
    let revision = revision.map(parse_hf_revision_arg).transpose()?;
    let account_id = parse_hf_account_id_arg(account_id)?;
    let storage_class = storage_class_query_label(storage_class);

    let mut endpoint = torii_endpoint(torii_url, "v1/soracloud/hf/status")?;
    {
        let mut query = endpoint.query_pairs_mut();
        query
            .append_pair("repo_id", repo_id.as_str())
            .append_pair("storage_class", storage_class)
            .append_pair("lease_term_ms", &lease_term_ms.to_string());
        if let Some(revision) = revision.as_deref() {
            query.append_pair("revision", revision);
        }
        if let Some(account_id) = account_id.as_deref() {
            query.append_pair("account_id", account_id);
        }
    }

    fetch_torii_soracloud_json(
        endpoint,
        api_token,
        timeout_secs,
        "failed to build HTTP client for soracloud hf status",
        "failed to read Torii hf status response body",
        "/v1/soracloud/hf/status",
        "failed to decode Torii hf status JSON payload",
    )
}

fn fetch_torii_soracloud_model_host_status(
    torii_url: &str,
    validator_account_id: Option<&str>,
    api_token: Option<&str>,
    timeout_secs: u64,
) -> Result<(String, norito::json::Value)> {
    let validator_account_id = parse_hf_account_id_arg(validator_account_id)?;
    let mut endpoint = torii_endpoint(torii_url, "v1/soracloud/model-host/status")?;
    if let Some(validator_account_id) = validator_account_id.as_deref() {
        endpoint
            .query_pairs_mut()
            .append_pair("account_id", validator_account_id);
    }

    fetch_torii_soracloud_json(
        endpoint,
        api_token,
        timeout_secs,
        "failed to build HTTP client for soracloud model host status",
        "failed to read Torii model host status response body",
        "/v1/soracloud/model-host/status",
        "failed to decode Torii model host status JSON payload",
    )
}

fn require_torii_url<'a>(torii_url: Option<&'a str>) -> Result<&'a str> {
    torii_url
        .ok_or_else(|| eyre!("--torii-url is required for Soracloud live control-plane access"))
}

fn torii_endpoint(torii_url: &str, endpoint_path: &str) -> Result<reqwest::Url> {
    reqwest::Url::parse(torii_url)
        .wrap_err_with(|| format!("invalid --torii-url `{torii_url}`"))?
        .join(endpoint_path)
        .wrap_err_with(|| format!("failed to derive /{endpoint_path} URL from --torii-url"))
}

fn resolve_manifest_path(base_dir: &Path, path: &str) -> PathBuf {
    let candidate = PathBuf::from(path);
    if candidate.is_absolute() {
        candidate
    } else {
        base_dir.join(candidate)
    }
}

fn relative_path_string(from_file: &Path, to_path: &Path) -> String {
    let base_dir = from_file.parent().unwrap_or_else(|| Path::new("."));
    pathdiff::diff_paths(to_path, base_dir)
        .unwrap_or_else(|| to_path.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

fn ensure_app_service_ref_matches_manifest_name(
    expected_service_name: &str,
    service_path: &Path,
    service_manifest: &SoraServiceManifestV1,
) -> Result<()> {
    let manifest_service_name = service_manifest.service_name.to_string();
    if expected_service_name != manifest_service_name {
        return Err(eyre!(
            "app service `{}` points to `{}` but the referenced service manifest declares `{}`",
            expected_service_name,
            service_path.display(),
            manifest_service_name
        ));
    }
    Ok(())
}

fn is_app_service_name_mismatch_error(error: &Report) -> bool {
    format!("{error:#}").contains("referenced service manifest declares")
}

fn sync_manifest_pair(
    container_path: &Path,
    service_path: &Path,
    bundle_file: Option<&Path>,
    service_name_override: Option<&str>,
) -> Result<SyncManifestEntryOutput> {
    let (entry, bundle) = project_sync_manifest_pair(
        container_path,
        service_path,
        bundle_file,
        service_name_override,
    )?;
    write_json(container_path, &bundle.container)?;
    write_json(service_path, &bundle.service)?;
    Ok(entry)
}

fn project_sync_manifest_pair(
    container_path: &Path,
    service_path: &Path,
    bundle_file: Option<&Path>,
    service_name_override: Option<&str>,
) -> Result<(SyncManifestEntryOutput, SoraDeploymentBundleV1)> {
    let mut container: SoraContainerManifestV1 = load_json(container_path)?;
    let mut service: SoraServiceManifestV1 = load_json(service_path)?;
    if let Some(expected_service_name) = service_name_override {
        ensure_app_service_ref_matches_manifest_name(
            expected_service_name,
            service_path,
            &service,
        )?;
    }
    if let Some(bundle_file) = bundle_file {
        let bundle_bytes = fs::read(bundle_file).wrap_err_with(|| {
            format!(
                "failed to read Soracloud bundle file {}",
                bundle_file.display()
            )
        })?;
        container.bundle_hash = Hash::new(&bundle_bytes);
    }
    service.container.manifest_hash = Hash::new(Encode::encode(&container));
    service.container.expected_schema_version = container.schema_version;

    let bundle = SoraDeploymentBundleV1 {
        schema_version: SORA_DEPLOYMENT_BUNDLE_VERSION_V1,
        container: container.clone(),
        service: service.clone(),
    };
    bundle.validate_for_admission()?;

    let entry = SyncManifestEntryOutput {
        service_name: service_name_override
            .map(str::to_owned)
            .unwrap_or_else(|| service.service_name.to_string()),
        container_manifest_path: container_path.to_string_lossy().into_owned(),
        service_manifest_path: service_path.to_string_lossy().into_owned(),
        container_manifest_hash: bundle.container_manifest_hash(),
        service_manifest_hash: bundle.service_manifest_hash(),
        bundle_file: bundle_file.map(|path| path.to_string_lossy().into_owned()),
        bundle_hash: container.bundle_hash,
    };
    Ok((entry, bundle))
}

fn project_app_manifest_service_refs(
    manifest: &SoracloudAppManifestV1,
    manifest_dir: &Path,
) -> Result<(Vec<SyncManifestEntryOutput>, Vec<SoraDeploymentBundleV1>)> {
    let mut outputs = Vec::with_capacity(manifest.services.len());
    let mut bundles = Vec::with_capacity(manifest.services.len());
    for service in &manifest.services {
        let container_path = resolve_manifest_path(manifest_dir, &service.container_manifest);
        let service_path = resolve_manifest_path(manifest_dir, &service.service_manifest);
        let bundle_file = service
            .bundle_file
            .as_deref()
            .map(|path| resolve_manifest_path(manifest_dir, path));
        let (entry, bundle) = project_sync_manifest_pair(
            &container_path,
            &service_path,
            bundle_file.as_deref(),
            Some(&service.service_name),
        )?;
        outputs.push(entry);
        bundles.push(bundle);
    }
    Ok((outputs, bundles))
}

fn sync_app_manifest_service_refs(
    manifest: &SoracloudAppManifestV1,
    manifest_dir: &Path,
) -> Result<Vec<SyncManifestEntryOutput>> {
    let mut outputs = Vec::with_capacity(manifest.services.len());
    for service in &manifest.services {
        let container_path = resolve_manifest_path(manifest_dir, &service.container_manifest);
        let service_path = resolve_manifest_path(manifest_dir, &service.service_manifest);
        let bundle_file = service
            .bundle_file
            .as_deref()
            .map(|path| resolve_manifest_path(manifest_dir, path));
        outputs.push(sync_manifest_pair(
            &container_path,
            &service_path,
            bundle_file.as_deref(),
            Some(&service.service_name),
        )?);
    }
    Ok(outputs)
}

fn load_json<T>(path: &Path) -> Result<T>
where
    T: JsonDeserialize,
{
    let bytes =
        fs::read(path).wrap_err_with(|| format!("failed to read JSON file {}", path.display()))?;
    let text = String::from_utf8(bytes)
        .wrap_err_with(|| format!("failed to decode {} as UTF-8", path.display()))?;
    json::from_str(&text).wrap_err_with(|| format!("failed to decode {}", path.display()))
}

fn write_json<T>(path: &Path, value: &T) -> Result<()>
where
    T: JsonSerialize + ?Sized,
{
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .wrap_err_with(|| format!("failed to create directory {}", parent.display()))?;
    }
    let bytes = json::to_vec_pretty(value).wrap_err("failed to encode JSON")?;
    fs::write(path, bytes).wrap_err_with(|| format!("failed to write {}", path.display()))
}

#[cfg(unix)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BundlePackFileSnapshot {
    device: u64,
    inode: u64,
    links: u64,
    size: u64,
    is_file: bool,
    is_directory: bool,
    modified_seconds: i64,
    modified_nanoseconds: i64,
    changed_seconds: i64,
    changed_nanoseconds: i64,
}

#[cfg(unix)]
impl BundlePackFileSnapshot {
    fn from_metadata(metadata: &fs::Metadata) -> Self {
        use std::os::unix::fs::MetadataExt as _;

        Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            links: metadata.nlink(),
            size: metadata.len(),
            is_file: metadata.is_file(),
            is_directory: metadata.is_dir(),
            modified_seconds: metadata.mtime(),
            modified_nanoseconds: metadata.mtime_nsec(),
            changed_seconds: metadata.ctime(),
            changed_nanoseconds: metadata.ctime_nsec(),
        }
    }

    fn same_identity(self, other: Self) -> bool {
        self.device == other.device && self.inode == other.inode
    }

    fn unchanged(self, other: Self) -> bool {
        self == other
    }

    fn is_regular_single_file(self) -> bool {
        self.is_file && self.links == 1
    }

    fn is_direct_directory(self) -> bool {
        self.is_directory
    }

    const fn is_reparse_point(self) -> bool {
        false
    }

    const fn size(self) -> u64 {
        self.size
    }
}

#[cfg(windows)]
const WINDOWS_FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0000_0010;
#[cfg(windows)]
const WINDOWS_FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
#[cfg(windows)]
const WINDOWS_FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
#[cfg(windows)]
const WINDOWS_FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
#[cfg(windows)]
const WINDOWS_FILE_SHARE_READ_WRITE_DELETE: u32 = 0x0000_0001 | 0x0000_0002 | 0x0000_0004;

#[cfg(windows)]
#[repr(C)]
#[derive(Clone, Copy)]
struct BundlePackWindowsFileTime {
    low: u32,
    high: u32,
}

#[cfg(windows)]
#[repr(C)]
struct BundlePackWindowsByHandleFileInformation {
    file_attributes: u32,
    creation_time: BundlePackWindowsFileTime,
    _last_access_time: BundlePackWindowsFileTime,
    last_write_time: BundlePackWindowsFileTime,
    volume_serial_number: u32,
    file_size_high: u32,
    file_size_low: u32,
    number_of_links: u32,
    file_index_high: u32,
    file_index_low: u32,
}

#[cfg(windows)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BundlePackFileSnapshot {
    volume_serial_number: u32,
    file_index: u64,
    links: u32,
    size: u64,
    file_attributes: u32,
    creation_time: u64,
    last_write_time: u64,
}

#[cfg(windows)]
impl BundlePackFileSnapshot {
    fn same_identity(self, other: Self) -> bool {
        self.volume_serial_number == other.volume_serial_number
            && self.file_index == other.file_index
    }

    fn unchanged(self, other: Self) -> bool {
        self == other
    }

    fn is_regular_single_file(self) -> bool {
        self.links == 1
            && self.file_attributes
                & (WINDOWS_FILE_ATTRIBUTE_DIRECTORY | WINDOWS_FILE_ATTRIBUTE_REPARSE_POINT)
                == 0
    }

    fn is_direct_directory(self) -> bool {
        self.file_attributes & WINDOWS_FILE_ATTRIBUTE_DIRECTORY != 0
            && self.file_attributes & WINDOWS_FILE_ATTRIBUTE_REPARSE_POINT == 0
    }

    fn is_reparse_point(self) -> bool {
        self.file_attributes & WINDOWS_FILE_ATTRIBUTE_REPARSE_POINT != 0
    }

    const fn size(self) -> u64 {
        self.size
    }
}

#[cfg(not(any(unix, windows)))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BundlePackFileSnapshot;

#[cfg(not(any(unix, windows)))]
impl BundlePackFileSnapshot {
    const fn same_identity(self, _other: Self) -> bool {
        false
    }

    const fn unchanged(self, _other: Self) -> bool {
        false
    }

    const fn is_regular_single_file(self) -> bool {
        false
    }

    const fn is_direct_directory(self) -> bool {
        false
    }

    const fn is_reparse_point(self) -> bool {
        false
    }

    const fn size(self) -> u64 {
        0
    }
}

#[cfg(windows)]
#[link(name = "kernel32")]
#[allow(unsafe_code)]
unsafe extern "system" {
    #[link_name = "GetFileInformationByHandle"]
    fn bundle_pack_get_file_information_by_handle(
        file: *mut std::ffi::c_void,
        information: *mut BundlePackWindowsByHandleFileInformation,
    ) -> i32;
    #[link_name = "MoveFileExW"]
    fn bundle_pack_move_file_ex(
        existing_path: *const u16,
        replacement_path: *const u16,
        flags: u32,
    ) -> i32;
}

#[cfg(unix)]
fn snapshot_bundle_pack_handle(file: &fs::File) -> Result<BundlePackFileSnapshot> {
    file.metadata()
        .map(|metadata| BundlePackFileSnapshot::from_metadata(&metadata))
        .wrap_err("failed to snapshot Inrou bundle file handle")
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn snapshot_bundle_pack_handle(file: &fs::File) -> Result<BundlePackFileSnapshot> {
    use std::{mem::MaybeUninit, os::windows::io::AsRawHandle as _};

    let mut information = MaybeUninit::<BundlePackWindowsByHandleFileInformation>::uninit();
    // SAFETY: `file` owns a valid kernel handle for the duration of the call,
    // and `information` points to writable storage with the exact Win32 ABI
    // layout required by `GetFileInformationByHandle`.
    let succeeded = unsafe {
        bundle_pack_get_file_information_by_handle(file.as_raw_handle(), information.as_mut_ptr())
    };
    if succeeded == 0 {
        return Err(io::Error::last_os_error())
            .wrap_err("GetFileInformationByHandle failed for Inrou bundle path");
    }
    // SAFETY: a nonzero return initializes every field of
    // BY_HANDLE_FILE_INFORMATION.
    let information = unsafe { information.assume_init() };
    let combine = |high: u32, low: u32| u64::from(high) << 32 | u64::from(low);
    Ok(BundlePackFileSnapshot {
        volume_serial_number: information.volume_serial_number,
        file_index: combine(information.file_index_high, information.file_index_low),
        links: information.number_of_links,
        size: combine(information.file_size_high, information.file_size_low),
        file_attributes: information.file_attributes,
        creation_time: combine(
            information.creation_time.high,
            information.creation_time.low,
        ),
        last_write_time: combine(
            information.last_write_time.high,
            information.last_write_time.low,
        ),
    })
}

#[cfg(not(any(unix, windows)))]
fn snapshot_bundle_pack_handle(_file: &fs::File) -> Result<BundlePackFileSnapshot> {
    Err(eyre!(
        "this platform does not expose a stable direct-file identity for Inrou bundle packing"
    ))
}

#[cfg(unix)]
fn open_direct_bundle_pack_file(path: &Path) -> Result<fs::File> {
    let descriptor = rustix::fs::open(
        path,
        rustix::fs::OFlags::RDONLY | rustix::fs::OFlags::CLOEXEC | rustix::fs::OFlags::NOFOLLOW,
        rustix::fs::Mode::empty(),
    )
    .wrap_err_with(|| {
        format!(
            "failed to securely open Inrou bundle path `{}`",
            path.display()
        )
    })?;
    Ok(fs::File::from(descriptor))
}

#[cfg(windows)]
fn open_direct_bundle_pack_file(path: &Path) -> Result<fs::File> {
    use std::os::windows::fs::OpenOptionsExt as _;

    let mut options = fs::OpenOptions::new();
    options
        .read(true)
        .share_mode(WINDOWS_FILE_SHARE_READ_WRITE_DELETE)
        .custom_flags(WINDOWS_FILE_FLAG_OPEN_REPARSE_POINT);
    options.open(path).wrap_err_with(|| {
        format!(
            "failed to securely open Inrou bundle path `{}`",
            path.display()
        )
    })
}

#[cfg(not(any(unix, windows)))]
fn open_direct_bundle_pack_file(path: &Path) -> Result<fs::File> {
    Err(eyre!(
        "Inrou bundle path `{}` cannot be opened because this platform does not expose a stable direct-file identity",
        path.display()
    ))
}

#[cfg(unix)]
fn open_direct_bundle_pack_directory(path: &Path) -> Result<fs::File> {
    let descriptor = rustix::fs::open(
        path,
        rustix::fs::OFlags::RDONLY
            | rustix::fs::OFlags::CLOEXEC
            | rustix::fs::OFlags::NOFOLLOW
            | rustix::fs::OFlags::DIRECTORY,
        rustix::fs::Mode::empty(),
    )
    .wrap_err_with(|| {
        format!(
            "failed to securely open Inrou bundle output directory `{}`",
            path.display()
        )
    })?;
    Ok(fs::File::from(descriptor))
}

#[cfg(windows)]
fn open_direct_bundle_pack_directory(path: &Path) -> Result<fs::File> {
    use std::os::windows::fs::OpenOptionsExt as _;

    let mut options = fs::OpenOptions::new();
    options
        .access_mode(0)
        .share_mode(WINDOWS_FILE_SHARE_READ_WRITE_DELETE)
        .custom_flags(WINDOWS_FILE_FLAG_BACKUP_SEMANTICS | WINDOWS_FILE_FLAG_OPEN_REPARSE_POINT);
    options.open(path).wrap_err_with(|| {
        format!(
            "failed to securely open Inrou bundle output directory `{}`",
            path.display()
        )
    })
}

#[cfg(not(any(unix, windows)))]
fn open_direct_bundle_pack_directory(path: &Path) -> Result<fs::File> {
    Err(eyre!(
        "Inrou bundle output directory `{}` cannot be opened because this platform does not expose a stable direct-file identity",
        path.display()
    ))
}

struct BundlePackSource {
    file: fs::File,
    snapshot: BundlePackFileSnapshot,
    payload: Vec<u8>,
}

impl BundlePackSource {
    fn revalidate(&self, path: &Path) -> Result<()> {
        let handle_snapshot = snapshot_bundle_pack_handle(&self.file)?;
        if !self.snapshot.unchanged(handle_snapshot) {
            return Err(eyre!(
                "Inrou bundle source `{}` changed while it was retained",
                path.display()
            ));
        }
        let path_file = open_direct_bundle_pack_file(path)?;
        let path_snapshot = snapshot_bundle_pack_handle(&path_file)?;
        if !self.snapshot.unchanged(path_snapshot) {
            return Err(eyre!(
                "Inrou bundle source `{}` was substituted after it was read",
                path.display()
            ));
        }
        Ok(())
    }
}

fn read_stable_bundle_pack_source(path: &Path) -> Result<BundlePackSource> {
    let path_metadata = fs::symlink_metadata(path)
        .wrap_err_with(|| format!("failed to inspect Inrou bundle source `{}`", path.display()))?;
    if path_metadata.file_type().is_symlink() || !path_metadata.is_file() {
        return Err(eyre!(
            "Inrou bundle source `{}` must be a regular non-reparse file with a stable single-link identity",
            path.display()
        ));
    }
    let mut file = open_direct_bundle_pack_file(path)?;
    let snapshot = snapshot_bundle_pack_handle(&file)?;
    if !snapshot.is_regular_single_file() {
        return Err(eyre!(
            "Inrou bundle source `{}` must be a regular non-reparse file with a stable single-link identity",
            path.display()
        ));
    }
    let source_size_bytes = snapshot.size();
    if source_size_bytes > INROU_BUNDLE_PACK_MAX_SOURCE_BYTES {
        return Err(eyre!(
            "Inrou bundle source `{}` exceeds the {} byte packing limit",
            path.display(),
            INROU_BUNDLE_PACK_MAX_SOURCE_BYTES
        ));
    }
    let expected_len = usize::try_from(source_size_bytes).map_err(|_| {
        eyre!(
            "Inrou bundle source `{}` size cannot be represented on this host",
            path.display()
        )
    })?;
    let mut payload = Vec::new();
    payload.try_reserve_exact(expected_len).map_err(|error| {
        eyre!(
            "failed to reserve {} bytes for Inrou bundle source `{}`: {error}",
            source_size_bytes,
            path.display()
        )
    })?;
    (&mut file)
        .take(source_size_bytes.saturating_add(1))
        .read_to_end(&mut payload)
        .wrap_err_with(|| format!("failed to read Inrou bundle source `{}`", path.display()))?;
    if payload.len() != expected_len {
        return Err(eyre!(
            "Inrou bundle source `{}` changed length while it was read",
            path.display()
        ));
    }

    let source = BundlePackSource {
        file,
        snapshot,
        payload,
    };
    source.revalidate(path)?;
    Ok(source)
}

fn bundle_pack_paths_lexically_equal(left: &Path, right: &Path) -> bool {
    left.components().eq(right.components())
}

fn reject_bundle_pack_source_output_alias(
    source_path: &Path,
    output: &Path,
    source: &BundlePackSource,
) -> Result<()> {
    if bundle_pack_paths_lexically_equal(source_path, output) {
        return Err(eyre!(
            "Inrou bundle output `{}` must not replace its source file",
            output.display()
        ));
    }
    source.revalidate(source_path)?;
    let output_metadata = match fs::symlink_metadata(output) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(error).wrap_err_with(|| {
                format!(
                    "failed to inspect Inrou bundle output `{}`",
                    output.display()
                )
            });
        }
    };
    if output_metadata.file_type().is_symlink() {
        return Ok(());
    }
    if output_metadata.is_dir() {
        return Err(eyre!(
            "Inrou bundle output `{}` must not be an existing directory",
            output.display()
        ));
    }
    if !output_metadata.is_file() {
        return Err(eyre!(
            "Inrou bundle output `{}` must be a regular file or replaceable reparse path",
            output.display()
        ));
    }

    let output_file = open_direct_bundle_pack_file(output)?;
    let output_snapshot = snapshot_bundle_pack_handle(&output_file)?;
    if output_snapshot.is_reparse_point() {
        return Ok(());
    }
    if !output_snapshot.is_regular_single_file() {
        return Err(eyre!(
            "Inrou bundle output `{}` must be a regular single-link file or replaceable reparse path",
            output.display()
        ));
    }
    if source.snapshot.same_identity(output_snapshot) {
        return Err(eyre!(
            "Inrou bundle output `{}` aliases its source file",
            output.display()
        ));
    }
    Ok(())
}

struct BundlePackParentGuard {
    path: PathBuf,
    file: fs::File,
    snapshot: BundlePackFileSnapshot,
}

impl BundlePackParentGuard {
    fn open(output: &Path) -> Result<Self> {
        let path = output
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        fs::create_dir_all(&path).wrap_err_with(|| {
            format!(
                "failed to create Inrou bundle output directory `{}`",
                path.display()
            )
        })?;
        let path_metadata = fs::symlink_metadata(&path).wrap_err_with(|| {
            format!(
                "failed to inspect Inrou bundle output directory `{}`",
                path.display()
            )
        })?;
        if path_metadata.file_type().is_symlink() || !path_metadata.is_dir() {
            return Err(eyre!(
                "Inrou bundle output parent `{}` must be a direct directory",
                path.display()
            ));
        }
        let file = open_direct_bundle_pack_directory(&path)?;
        let snapshot = snapshot_bundle_pack_handle(&file)?;
        if !snapshot.is_direct_directory() {
            return Err(eyre!(
                "Inrou bundle output parent `{}` must be a direct non-reparse directory",
                path.display()
            ));
        }
        Ok(Self {
            path,
            file,
            snapshot,
        })
    }

    fn revalidate(&self) -> Result<()> {
        let handle_snapshot = snapshot_bundle_pack_handle(&self.file)?;
        if !self.snapshot.same_identity(handle_snapshot) || !handle_snapshot.is_direct_directory() {
            return Err(eyre!(
                "retained Inrou bundle output directory `{}` changed identity",
                self.path.display()
            ));
        }
        let path_file = open_direct_bundle_pack_directory(&self.path)?;
        let path_snapshot = snapshot_bundle_pack_handle(&path_file)?;
        if !self.snapshot.same_identity(path_snapshot) || !path_snapshot.is_direct_directory() {
            return Err(eyre!(
                "Inrou bundle output directory `{}` was substituted",
                self.path.display()
            ));
        }
        Ok(())
    }

    #[cfg(unix)]
    fn sync(&self) -> Result<()> {
        self.file.sync_all().wrap_err_with(|| {
            format!(
                "failed to synchronize Inrou bundle output directory `{}`",
                self.path.display()
            )
        })
    }

    #[cfg(not(unix))]
    fn sync(&self) -> Result<()> {
        let snapshot = snapshot_bundle_pack_handle(&self.file)?;
        if !self.snapshot.same_identity(snapshot) || !snapshot.is_direct_directory() {
            return Err(eyre!(
                "Inrou bundle output directory `{}` changed before durability confirmation",
                self.path.display()
            ));
        }
        Ok(())
    }
}

struct BundlePackArchiveWriter<'a> {
    inner: &'a mut fs::File,
    written_bytes: u64,
    max_bytes: u64,
}

impl<'a> BundlePackArchiveWriter<'a> {
    const fn new(inner: &'a mut fs::File, max_bytes: u64) -> Self {
        Self {
            inner,
            written_bytes: 0,
            max_bytes,
        }
    }

    const fn written_bytes(&self) -> u64 {
        self.written_bytes
    }
}

impl io::Write for BundlePackArchiveWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let requested = u64::try_from(bytes.len()).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "Inrou bundle archive write size does not fit u64",
            )
        })?;
        let requested_total = self.written_bytes.checked_add(requested).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "Inrou bundle archive byte counter overflow",
            )
        })?;
        if requested_total > self.max_bytes {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "canonical Inrou bundle archive exceeds the {} byte limit",
                    self.max_bytes
                ),
            ));
        }
        let written = self.inner.write(bytes)?;
        let written_u64 = u64::try_from(written).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "Inrou bundle archive write length does not fit u64",
            )
        })?;
        self.written_bytes = self.written_bytes.checked_add(written_u64).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "Inrou bundle archive byte counter overflow",
            )
        })?;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

fn ensure_bundle_pack_archive_size_within_limit(size: u64) -> Result<()> {
    if size > INROU_BUNDLE_PACK_MAX_ARCHIVE_BYTES {
        return Err(eyre!(
            "canonical Inrou bundle archive size {size} exceeds the {} byte limit",
            INROU_BUNDLE_PACK_MAX_ARCHIVE_BYTES
        ));
    }
    Ok(())
}

fn remove_bundle_pack_file_if_owned(path: &Path, identity: BundlePackFileSnapshot) {
    let Ok(file) = open_direct_bundle_pack_file(path) else {
        return;
    };
    let Ok(snapshot) = snapshot_bundle_pack_handle(&file) else {
        return;
    };
    if snapshot.is_regular_single_file() && identity.same_identity(snapshot) {
        drop(file);
        let _ = fs::remove_file(path);
    }
}

struct BundlePackAtomicOutput {
    path: PathBuf,
    snapshot: BundlePackFileSnapshot,
    file: Option<fs::File>,
    parent: BundlePackParentGuard,
    installed: bool,
}

struct BundlePackStagingCreationGuard {
    path: PathBuf,
    file: Option<fs::File>,
}

impl BundlePackStagingCreationGuard {
    fn file(&self) -> Result<&fs::File> {
        self.file
            .as_ref()
            .ok_or_else(|| eyre!("staged Inrou bundle file is already closed"))
    }

    fn take_file(&mut self) -> Result<fs::File> {
        self.file
            .take()
            .ok_or_else(|| eyre!("staged Inrou bundle file is already closed"))
    }
}

impl Drop for BundlePackStagingCreationGuard {
    fn drop(&mut self) {
        let Some(file) = self.file.take() else {
            return;
        };
        let Ok(snapshot) = snapshot_bundle_pack_handle(&file) else {
            return;
        };
        drop(file);
        remove_bundle_pack_file_if_owned(&self.path, snapshot);
    }
}

impl BundlePackAtomicOutput {
    fn create(output: &Path) -> Result<Self> {
        if output.file_name().is_none() {
            return Err(eyre!(
                "Inrou bundle output `{}` must name a file",
                output.display()
            ));
        }
        let parent = BundlePackParentGuard::open(output)?;
        let mut rng = OsRng;
        for _ in 0..INROU_BUNDLE_PACK_TEMP_ATTEMPTS {
            let mut suffix = [0_u8; 16];
            rng.try_fill_bytes(&mut suffix)
                .map_err(|error| eyre!("Inrou bundle staging-name OS RNG failed: {error}"))?;
            let path = parent
                .path
                .join(format!(".inrou-bundle-pack-{}.tmp", hex::encode(suffix)));
            let mut options = fs::OpenOptions::new();
            options.read(true).write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt as _;

                options.mode(0o600);
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt as _;

                options.share_mode(WINDOWS_FILE_SHARE_READ_WRITE_DELETE);
            }
            match options.open(&path) {
                Ok(file) => {
                    let mut staging = BundlePackStagingCreationGuard {
                        path: path.clone(),
                        file: Some(file),
                    };
                    let snapshot = snapshot_bundle_pack_handle(staging.file()?)?;
                    if !snapshot.is_regular_single_file() {
                        return Err(eyre!(
                            "staged Inrou bundle `{}` lacks a stable single-file identity",
                            path.display()
                        ));
                    }
                    let path_file = open_direct_bundle_pack_file(&path)?;
                    let path_snapshot = snapshot_bundle_pack_handle(&path_file)?;
                    if !snapshot.same_identity(path_snapshot) {
                        return Err(eyre!(
                            "staged Inrou bundle `{}` was substituted after creation",
                            path.display()
                        ));
                    }
                    let file = staging.take_file()?;
                    return Ok(Self {
                        path,
                        snapshot,
                        file: Some(file),
                        parent,
                        installed: false,
                    });
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => {
                    return Err(error).wrap_err_with(|| {
                        format!(
                            "failed to create staged Inrou bundle in `{}`",
                            parent.path.display()
                        )
                    });
                }
            }
        }
        Err(eyre!(
            "failed to allocate an exclusive staged Inrou bundle in `{}`",
            parent.path.display()
        ))
    }

    fn file_mut(&mut self) -> Result<&mut fs::File> {
        self.file
            .as_mut()
            .ok_or_else(|| eyre!("staged Inrou bundle file is already closed"))
    }

    fn finish_and_install(
        mut self,
        output: &Path,
        source_path: &Path,
        source: &BundlePackSource,
        expected_archive_bytes: u64,
    ) -> Result<(Hash, u64)> {
        let staged_file = self
            .file
            .as_mut()
            .ok_or_else(|| eyre!("staged Inrou bundle file is already closed"))?;
        staged_file
            .flush()
            .wrap_err("failed to flush staged Inrou bundle")?;
        staged_file
            .sync_all()
            .wrap_err("failed to synchronize staged Inrou bundle")?;
        let written_snapshot = snapshot_bundle_pack_handle(staged_file)?;
        if !written_snapshot.is_regular_single_file()
            || !self.snapshot.same_identity(written_snapshot)
            || written_snapshot.size() != expected_archive_bytes
        {
            return Err(eyre!(
                "staged Inrou bundle `{}` was substituted or changed size while it was encoded",
                self.path.display()
            ));
        }
        ensure_bundle_pack_archive_size_within_limit(written_snapshot.size())?;

        let staged_path_file = open_direct_bundle_pack_file(&self.path)?;
        let staged_path_snapshot = snapshot_bundle_pack_handle(&staged_path_file)?;
        if !written_snapshot.unchanged(staged_path_snapshot) {
            return Err(eyre!(
                "staged Inrou bundle `{}` path no longer matches its retained handle",
                self.path.display()
            ));
        }

        staged_file
            .seek(SeekFrom::Start(0))
            .wrap_err("failed to rewind staged Inrou bundle")?;
        let (bundle_hash, bundle_size_bytes) =
            Hash::new_from_reader_bounded(&mut *staged_file, INROU_BUNDLE_PACK_MAX_ARCHIVE_BYTES)
                .wrap_err("failed to hash staged Inrou bundle")?;
        if bundle_size_bytes != written_snapshot.size() {
            return Err(eyre!(
                "staged Inrou bundle size changed while it was hashed"
            ));
        }
        let hashed_snapshot = snapshot_bundle_pack_handle(staged_file)?;
        let hashed_path_file = open_direct_bundle_pack_file(&self.path)?;
        let hashed_path_snapshot = snapshot_bundle_pack_handle(&hashed_path_file)?;
        if !written_snapshot.unchanged(hashed_snapshot)
            || !written_snapshot.unchanged(hashed_path_snapshot)
        {
            return Err(eyre!(
                "staged Inrou bundle `{}` changed while it was hashed",
                self.path.display()
            ));
        }
        source.revalidate(source_path)?;
        self.parent.revalidate()?;

        atomic_replace_bundle_pack_file(&self.path, output).wrap_err_with(|| {
            format!(
                "failed to atomically install Inrou bundle `{}`",
                output.display()
            )
        })?;
        self.installed = true;

        let post_commit = (|| -> Result<()> {
            let retained_snapshot = snapshot_bundle_pack_handle(
                self.file
                    .as_ref()
                    .ok_or_else(|| eyre!("staged Inrou bundle handle was closed early"))?,
            )?;
            if !self.snapshot.same_identity(retained_snapshot)
                || !retained_snapshot.is_regular_single_file()
                || retained_snapshot.size() != bundle_size_bytes
            {
                return Err(eyre!(
                    "retained staging handle no longer identifies the installed archive"
                ));
            }

            let mut installed_file = open_direct_bundle_pack_file(output)?;
            let installed_snapshot = snapshot_bundle_pack_handle(&installed_file)?;
            if !retained_snapshot.same_identity(installed_snapshot)
                || !installed_snapshot.is_regular_single_file()
                || installed_snapshot.size() != bundle_size_bytes
            {
                return Err(eyre!(
                    "installed path does not identify the promoted staging file"
                ));
            }
            installed_file
                .seek(SeekFrom::Start(0))
                .wrap_err("failed to rewind installed Inrou bundle")?;
            let (installed_hash, installed_size) = Hash::new_from_reader_bounded(
                &mut installed_file,
                INROU_BUNDLE_PACK_MAX_ARCHIVE_BYTES,
            )
            .wrap_err("failed to hash installed Inrou bundle")?;
            if installed_size != bundle_size_bytes || installed_hash != bundle_hash {
                return Err(eyre!(
                    "installed Inrou bundle bytes do not match the staged hash and size"
                ));
            }
            let installed_after_hash = snapshot_bundle_pack_handle(&installed_file)?;
            let installed_path_file = open_direct_bundle_pack_file(output)?;
            let installed_path_snapshot = snapshot_bundle_pack_handle(&installed_path_file)?;
            if !installed_snapshot.unchanged(installed_after_hash)
                || !installed_snapshot.unchanged(installed_path_snapshot)
            {
                return Err(eyre!(
                    "installed Inrou bundle changed during post-commit verification"
                ));
            }
            self.parent.revalidate()?;
            self.parent.sync()?;
            Ok(())
        })();
        if let Err(error) = post_commit {
            return Err(error).wrap_err_with(|| {
                format!(
                    "Inrou bundle archive was installed at `{}`, but post-commit verification or durability failed",
                    output.display()
                )
            });
        }
        Ok((bundle_hash, bundle_size_bytes))
    }
}

impl Drop for BundlePackAtomicOutput {
    fn drop(&mut self) {
        if self.installed {
            return;
        }
        drop(self.file.take());
        remove_bundle_pack_file_if_owned(&self.path, self.snapshot);
    }
}

#[cfg(unix)]
fn atomic_replace_bundle_pack_file(staged: &Path, output: &Path) -> Result<()> {
    fs::rename(staged, output).wrap_err_with(|| {
        format!(
            "failed to replace `{}` with staged file `{}`",
            output.display(),
            staged.display()
        )
    })
}

#[cfg(windows)]
fn windows_bundle_pack_wide_path(path: &Path) -> Result<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt as _;

    let mut wide = path.as_os_str().encode_wide().collect::<Vec<_>>();
    if wide.contains(&0) {
        return Err(eyre!(
            "Windows Inrou bundle path `{}` contains an interior NUL",
            path.display()
        ));
    }
    wide.push(0);
    Ok(wide)
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn atomic_replace_bundle_pack_file(staged: &Path, output: &Path) -> Result<()> {
    const MOVEFILE_REPLACE_EXISTING: u32 = 0x0000_0001;
    const MOVEFILE_WRITE_THROUGH: u32 = 0x0000_0008;

    let staged_wide = windows_bundle_pack_wide_path(staged)?;
    let output_wide = windows_bundle_pack_wide_path(output)?;
    // SAFETY: both path buffers are NUL-terminated and remain alive for the
    // duration of the call. The flags request an atomic same-volume replace
    // and synchronous metadata flush.
    let succeeded = unsafe {
        bundle_pack_move_file_ex(
            staged_wide.as_ptr(),
            output_wide.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if succeeded == 0 {
        return Err(io::Error::last_os_error()).wrap_err_with(|| {
            format!(
                "MoveFileExW failed to replace `{}` with `{}`",
                output.display(),
                staged.display()
            )
        });
    }
    Ok(())
}

#[cfg(not(any(unix, windows)))]
fn atomic_replace_bundle_pack_file(_staged: &Path, _output: &Path) -> Result<()> {
    Err(eyre!(
        "atomic Inrou bundle replacement is unsupported on this platform"
    ))
}

fn ensure_can_write(path: &Path, overwrite: bool) -> Result<()> {
    if !overwrite && path.exists() {
        return Err(eyre!(
            "file {} already exists (use --overwrite to replace it)",
            path.display()
        ));
    }
    Ok(())
}

fn workspace_fixture(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join(path)
}

type StateBindingProfile = (
    SoraStateScopeV1,
    SoraStateMutabilityV1,
    SoraStateEncryptionV1,
);
const SERVICE_RW: StateBindingProfile = (
    SoraStateScopeV1::ServiceState,
    SoraStateMutabilityV1::ReadWrite,
    SoraStateEncryptionV1::ClientCiphertext,
);
const SERVICE_APPEND: StateBindingProfile = (
    SoraStateScopeV1::ServiceState,
    SoraStateMutabilityV1::AppendOnly,
    SoraStateEncryptionV1::ClientCiphertext,
);
const CONFIDENTIAL_RW: StateBindingProfile = (
    SoraStateScopeV1::ConfidentialState,
    SoraStateMutabilityV1::ReadWrite,
    SoraStateEncryptionV1::FheCiphertext,
);
const CONFIDENTIAL_APPEND: StateBindingProfile = (
    SoraStateScopeV1::ConfidentialState,
    SoraStateMutabilityV1::AppendOnly,
    SoraStateEncryptionV1::FheCiphertext,
);

fn state_binding(
    (scope, mutability, encryption): StateBindingProfile,
    binding_name: &str,
    key_prefix: &str,
    max_item_bytes: u64,
    max_total_bytes: u64,
) -> SoraStateBindingV1 {
    SoraStateBindingV1 {
        schema_version: SORA_STATE_BINDING_VERSION_V1,
        binding_name: binding_name.parse().expect("literal binding name is valid"),
        scope,
        mutability,
        encryption,
        key_prefix: key_prefix.to_owned(),
        max_item_bytes: NonZeroU64::new(max_item_bytes).expect("nonzero literal"),
        max_total_bytes: NonZeroU64::new(max_total_bytes).expect("nonzero literal"),
    }
}

fn public_route(host: String, path_prefix: &str, service_port: u16) -> SoraRouteTargetV1 {
    SoraRouteTargetV1 {
        host,
        path_prefix: path_prefix.to_owned(),
        service_port: NonZeroU16::new(service_port).expect("nonzero literal"),
        visibility: SoraRouteVisibilityV1::Public,
        tls_mode: SoraTlsModeV1::Required,
    }
}

fn configure_strict_auth(container: &mut SoraContainerManifestV1, template: &str, host: &str) {
    for (key, value) in [
        ("SORACLOUD_TEMPLATE", template),
        ("AUTH_MODE", "strict"),
        ("AUTH_SESSION_TTL_SECS", "900"),
        ("AUTH_CHALLENGE_TTL_SECS", "120"),
        ("AUTH_CAPABILITY_MAP_JSON", "{}"),
    ] {
        container.env.insert(key.to_owned(), value.to_owned());
    }
    container
        .env
        .insert("PUBLIC_BASE_URL".to_owned(), format!("https://{host}"));
}

fn service_handler(
    handler_name: &str,
    class: SoraServiceHandlerClassV1,
    entrypoint: &str,
    route_path: Option<&str>,
    certified_response: SoraCertifiedResponsePolicyV1,
    mailbox: Option<(&str, u32, u64, u32)>,
) -> SoraServiceHandlerV1 {
    SoraServiceHandlerV1 {
        handler_name: handler_name.parse().expect("literal handler name is valid"),
        class,
        entrypoint: entrypoint.to_owned(),
        route_path: route_path.map(ToOwned::to_owned),
        certified_response,
        mailbox: mailbox.map(
            |(queue_name, max_pending_messages, max_message_bytes, retention_blocks)| {
                SoraMailboxContractV1 {
                    queue_name: queue_name.parse().expect("literal queue name is valid"),
                    max_pending_messages: NonZeroU32::new(max_pending_messages)
                        .expect("nonzero literal"),
                    max_message_bytes: NonZeroU64::new(max_message_bytes).expect("nonzero literal"),
                    retention_blocks: NonZeroU32::new(retention_blocks).expect("nonzero literal"),
                }
            },
        ),
    }
}

fn query_handler(name: &str, entrypoint: &str, route: &str) -> SoraServiceHandlerV1 {
    service_handler(
        name,
        SoraServiceHandlerClassV1::Query,
        entrypoint,
        Some(route),
        SoraCertifiedResponsePolicyV1::AuditReceipt,
        None,
    )
}

fn asset_handler(name: &str, entrypoint: &str, route: &str) -> SoraServiceHandlerV1 {
    service_handler(
        name,
        SoraServiceHandlerClassV1::Asset,
        entrypoint,
        Some(route),
        SoraCertifiedResponsePolicyV1::StateCommitment,
        None,
    )
}

fn update_handler(
    name: &str,
    entrypoint: &str,
    route: &str,
    mailbox: (&str, u32, u64, u32),
) -> SoraServiceHandlerV1 {
    service_handler(
        name,
        SoraServiceHandlerClassV1::Update,
        entrypoint,
        Some(route),
        SoraCertifiedResponsePolicyV1::None,
        Some(mailbox),
    )
}

fn private_update_handler(
    name: &str,
    entrypoint: &str,
    route: &str,
    mailbox: (&str, u32, u64, u32),
) -> SoraServiceHandlerV1 {
    service_handler(
        name,
        SoraServiceHandlerClassV1::PrivateUpdate,
        entrypoint,
        Some(route),
        SoraCertifiedResponsePolicyV1::None,
        Some(mailbox),
    )
}

fn service_artifact(
    kind: SoraArtifactKindV1,
    artifact_path: &str,
    handler_name: Option<&str>,
) -> SoraArtifactRefV1 {
    SoraArtifactRefV1 {
        kind,
        artifact_hash: Hash::new(artifact_path.as_bytes()),
        artifact_path: artifact_path.to_owned(),
        handler_name: handler_name.map(|name| name.parse().expect("literal handler name is valid")),
    }
}

fn default_inrou_manifest() -> SoraInrouManifestV1 {
    SoraInrouManifestV1 {
        schema_version: SORA_INROU_MANIFEST_VERSION_V1,
        guest_os: SoraInrouGuestOsV1::DebianSlim,
        guest_images: std::collections::BTreeMap::from([
            (
                iroha_data_model::soracloud::SoraInrouGuestIsaV1::X8664,
                iroha_data_model::soracloud::SoraInrouGuestImageV1 {
                    kernel_image_path: "/inrou/x86_64/vmlinux".to_owned(),
                    rootfs_image_path: "/inrou/x86_64/rootfs.ext4".to_owned(),
                    initrd_image_path: None,
                    distribution:
                        iroha_data_model::soracloud::SoraArtifactDistributionPolicyV1::default(),
                    published_artifact: None,
                },
            ),
            (
                iroha_data_model::soracloud::SoraInrouGuestIsaV1::Aarch64,
                iroha_data_model::soracloud::SoraInrouGuestImageV1 {
                    kernel_image_path: "/inrou/aarch64/vmlinux".to_owned(),
                    rootfs_image_path: "/inrou/aarch64/rootfs.ext4".to_owned(),
                    initrd_image_path: None,
                    distribution:
                        iroha_data_model::soracloud::SoraArtifactDistributionPolicyV1::default(),
                    published_artifact: None,
                },
            ),
        ]),
        bootstrap_user_data_path: None,
        ssh_authorized_keys: vec!["ssh-ed25519 CHANGE_ME soracloud-inrou-template".to_owned()],
    }
}

fn default_generic_http_service_lease_volumes() -> Vec<SoraLeaseVolumeBindingV1> {
    vec![
        SoraLeaseVolumeBindingV1 {
            volume_name: "root_disk".parse().expect("literal volume name is valid"),
            kind: SoraLeaseVolumeKindV1::PersistentRootLeaseVolume,
            storage_class: StorageClass::Warm,
            mount_path: "/".to_owned(),
            max_total_bytes: NonZeroU64::new(8 * 1024 * 1024 * 1024).expect("nonzero literal"),
        },
        SoraLeaseVolumeBindingV1 {
            volume_name: "app_data".parse().expect("literal volume name is valid"),
            kind: SoraLeaseVolumeKindV1::ServiceLeaseVolume,
            storage_class: StorageClass::Warm,
            mount_path: "/lease/app-data".to_owned(),
            max_total_bytes: NonZeroU64::new(536_870_912).expect("nonzero literal"),
        },
    ]
}

fn default_split_app_live_lease_volumes() -> Vec<SoraLeaseVolumeBindingV1> {
    vec![
        SoraLeaseVolumeBindingV1 {
            volume_name: "root_disk".parse().expect("literal volume name is valid"),
            kind: SoraLeaseVolumeKindV1::PersistentRootLeaseVolume,
            storage_class: StorageClass::Warm,
            mount_path: "/".to_owned(),
            max_total_bytes: NonZeroU64::new(8 * 1024 * 1024 * 1024).expect("nonzero literal"),
        },
        SoraLeaseVolumeBindingV1 {
            volume_name: "shared_cache"
                .parse()
                .expect("literal volume name is valid"),
            kind: SoraLeaseVolumeKindV1::ServiceLeaseVolume,
            storage_class: StorageClass::Hot,
            mount_path: "/lease/shared-cache".to_owned(),
            max_total_bytes: NonZeroU64::new(536_870_912).expect("nonzero literal"),
        },
        SoraLeaseVolumeBindingV1 {
            volume_name: "search_sessions"
                .parse()
                .expect("literal volume name is valid"),
            kind: SoraLeaseVolumeKindV1::ServiceLeaseVolume,
            storage_class: StorageClass::Warm,
            mount_path: "/lease/search-sessions".to_owned(),
            max_total_bytes: NonZeroU64::new(268_435_456).expect("nonzero literal"),
        },
        SoraLeaseVolumeBindingV1 {
            volume_name: "collector_state"
                .parse()
                .expect("literal volume name is valid"),
            kind: SoraLeaseVolumeKindV1::ServiceLeaseVolume,
            storage_class: StorageClass::Warm,
            mount_path: "/lease/collector-state".to_owned(),
            max_total_bytes: NonZeroU64::new(268_435_456).expect("nonzero literal"),
        },
        SoraLeaseVolumeBindingV1 {
            volume_name: "runtime_cache"
                .parse()
                .expect("literal volume name is valid"),
            kind: SoraLeaseVolumeKindV1::ServiceLeaseVolume,
            storage_class: StorageClass::Warm,
            mount_path: "/lease/runtime-cache".to_owned(),
            max_total_bytes: NonZeroU64::new(268_435_456).expect("nonzero literal"),
        },
    ]
}

fn build_split_app_live_service_bundle(
    app_name: &str,
    host: &str,
    app_version: &str,
) -> Result<SoraDeploymentBundleV1> {
    let mut container =
        load_json::<SoraContainerManifestV1>(&workspace_fixture(DEFAULT_CONTAINER_MANIFEST))?;
    let mut service =
        load_json::<SoraServiceManifestV1>(&workspace_fixture(DEFAULT_SERVICE_MANIFEST))?;
    let service_name: Name = format!("{app_name}_live")
        .parse()
        .wrap_err("invalid split-app live service name")?;

    container.runtime = SoraContainerRuntimeV1::Inrou;
    container.bundle_path = "/app/server.mjs".to_owned();
    container.entrypoint = "/app/server.mjs".to_owned();
    container.args.clear();
    container.inrou = Some(default_inrou_manifest());
    container
        .env
        .insert("SORACLOUD_TEMPLATE".to_owned(), "split-app-live".to_owned());
    container
        .env
        .insert("SORACLOUD_HTTP_PORT".to_owned(), "8787".to_owned());
    container.capabilities.network = SoraNetworkPolicyV1::Open;
    container.capabilities.allow_wallet_signing = false;
    container.capabilities.allow_state_writes = false;
    container.capabilities.allow_model_inference = false;
    container.capabilities.allow_model_training = false;
    container.lifecycle.healthcheck_path = Some("/health".to_owned());

    service.service_name = service_name;
    service.service_version = app_version.to_owned();
    service.execution_plane = SoraServiceExecutionPlaneV1::HttpService;
    service.route = Some(public_route(host.to_owned(), "/api/v1", 8787));
    service.replicas = NonZeroU16::new(1).expect("nonzero literal");
    service.state_bindings.clear();
    service.lease_volumes = default_split_app_live_lease_volumes();
    service.handlers.clear();
    service.artifacts.clear();
    service.container.manifest_hash = Hash::new(Encode::encode(&container));
    service.container.expected_schema_version = container.schema_version;

    let bundle = SoraDeploymentBundleV1 {
        schema_version: SORA_DEPLOYMENT_BUNDLE_VERSION_V1,
        container,
        service,
    };
    bundle.validate_for_admission()?;
    Ok(bundle)
}

fn build_split_app_vault_service_bundle(
    app_name: &str,
    host: &str,
    app_version: &str,
) -> Result<SoraDeploymentBundleV1> {
    let mut container =
        load_json::<SoraContainerManifestV1>(&workspace_fixture(DEFAULT_CONTAINER_MANIFEST))?;
    let mut service =
        load_json::<SoraServiceManifestV1>(&workspace_fixture(DEFAULT_SERVICE_MANIFEST))?;
    let service_name: Name = format!("{app_name}_vault")
        .parse()
        .wrap_err("invalid split-app vault service name")?;

    container.runtime = SoraContainerRuntimeV1::Ivm;
    container.bundle_path = "/bundles/vault-api.to".to_owned();
    container.entrypoint = "main".to_owned();
    container.args = vec!["--http".to_owned(), "--port=8788".to_owned()];
    configure_strict_auth(&mut container, "split-app-vault", host);
    container.capabilities.network = SoraNetworkPolicyV1::Allowlist(vec![
        SoraNetworkAllowlistEntryV1::new("torii.sora.internal", [443]),
        SoraNetworkAllowlistEntryV1::new("wallet.sora.internal", [443]),
    ]);
    container.capabilities.allow_wallet_signing = true;
    container.capabilities.allow_state_writes = true;
    container.capabilities.allow_model_inference = false;
    container.capabilities.allow_model_training = false;
    container.lifecycle.healthcheck_path = Some("/api/auth/me".to_owned());

    service.service_name = service_name;
    service.service_version = app_version.to_owned();
    service.execution_plane = SoraServiceExecutionPlaneV1::DeterministicService;
    service.route = Some(public_route(host.to_owned(), "/api", 8788));
    service.replicas = NonZeroU16::new(2).expect("nonzero literal");
    service.state_bindings = vec![
        state_binding(
            SERVICE_RW,
            "auth_challenges",
            "/state/auth/challenges",
            8_192,
            4_194_304,
        ),
        state_binding(
            SERVICE_RW,
            "auth_sessions",
            "/state/auth/sessions",
            8_192,
            4_194_304,
        ),
        state_binding(
            CONFIDENTIAL_RW,
            "user_preferences",
            "/state/users/preferences",
            8_192,
            4_194_304,
        ),
        state_binding(
            CONFIDENTIAL_RW,
            "user_saved_searches",
            "/state/users/saved_searches",
            32_768,
            8_388_608,
        ),
    ];
    service.lease_volumes.clear();
    service.handlers = vec![
        query_handler("auth_me", "serve_auth_me", "/auth/me"),
        query_handler(
            "user_preferences_get",
            "serve_user_preferences",
            "/v1/user/preferences",
        ),
        query_handler(
            "saved_searches_list",
            "serve_saved_searches",
            "/v1/user/saved-searches",
        ),
        update_handler(
            "auth_challenge",
            "issue_auth_challenge",
            "/auth/challenge",
            ("auth_updates", 512, 32_768, 1_440),
        ),
        private_update_handler(
            "auth_login",
            "complete_auth_login",
            "/auth/login",
            ("private_updates", 256, 131_072, 2_880),
        ),
        private_update_handler(
            "auth_logout",
            "close_auth_session",
            "/auth/logout",
            ("private_updates", 256, 131_072, 2_880),
        ),
        private_update_handler(
            "user_preferences_put",
            "store_user_preferences",
            "/v1/user/preferences",
            ("private_updates", 256, 131_072, 2_880),
        ),
        private_update_handler(
            "saved_searches_post",
            "store_saved_search",
            "/v1/user/saved-searches",
            ("private_updates", 256, 131_072, 2_880),
        ),
    ];
    service.artifacts = vec![
        service_artifact(
            SoraArtifactKindV1::Journal,
            "/journals/vault-api.journal",
            Some("auth_challenge"),
        ),
        service_artifact(
            SoraArtifactKindV1::Checkpoint,
            "/checkpoints/vault-api.chk",
            Some("user_preferences_put"),
        ),
    ];
    service.container.manifest_hash = Hash::new(Encode::encode(&container));
    service.container.expected_schema_version = container.schema_version;

    let bundle = SoraDeploymentBundleV1 {
        schema_version: SORA_DEPLOYMENT_BUNDLE_VERSION_V1,
        container,
        service,
    };
    bundle.validate_for_admission()?;
    Ok(bundle)
}

fn apply_init_template_defaults(
    template: InitTemplate,
    service_name: &Name,
    service: &mut SoraServiceManifestV1,
    container: &mut SoraContainerManifestV1,
) -> Result<()> {
    let dns_label = normalized_service_label(service_name.as_ref());
    let host = format!("{dns_label}.sora");
    match template {
        InitTemplate::Baseline => Ok(()),
        InitTemplate::HttpService => {
            container.runtime = SoraContainerRuntimeV1::Inrou;
            container.bundle_path = "/app/server.mjs".to_owned();
            container.entrypoint = "/app/server.mjs".to_owned();
            container.args.clear();
            container.inrou = Some(default_inrou_manifest());
            container
                .env
                .insert("SORACLOUD_TEMPLATE".to_owned(), "http-service".to_owned());
            container.env.insert(
                "SORACLOUD_HTTP_SERVICE_NAME".to_owned(),
                service_name.to_string(),
            );
            container
                .env
                .insert("SORACLOUD_HTTP_PORT".to_owned(), "8787".to_owned());
            container.capabilities.network = SoraNetworkPolicyV1::Open;
            container.capabilities.allow_wallet_signing = false;
            container.capabilities.allow_state_writes = false;
            container.capabilities.allow_model_inference = false;
            container.capabilities.allow_model_training = false;
            container.lifecycle.healthcheck_path = Some("/health".to_owned());

            service.execution_plane = SoraServiceExecutionPlaneV1::HttpService;
            service.route = Some(public_route(host, "/api/v1", 8787));
            service.replicas = NonZeroU16::new(1).expect("nonzero literal");
            service.state_bindings.clear();
            service.lease_volumes = default_generic_http_service_lease_volumes();
            service.handlers.clear();
            service.artifacts.clear();
            Ok(())
        }
        InitTemplate::Site => {
            container.runtime = SoraContainerRuntimeV1::Ivm;
            container.bundle_path = "/bundles/site-static.to".to_owned();
            container.entrypoint = "main".to_owned();
            container.args = vec!["--http".to_owned(), "--port=8080".to_owned()];
            container
                .env
                .insert("SORACLOUD_TEMPLATE".to_owned(), "site".to_owned());
            container.capabilities.network =
                SoraNetworkPolicyV1::Allowlist(vec![SoraNetworkAllowlistEntryV1::new(
                    "torii.sora.internal",
                    [443],
                )]);
            container.capabilities.allow_wallet_signing = false;
            container.capabilities.allow_state_writes = false;
            container.capabilities.allow_model_training = false;
            container.lifecycle.healthcheck_path = Some("/healthz".to_owned());

            service.route = Some(public_route(host, "/", 8080));
            service.replicas = NonZeroU16::new(2).expect("nonzero literal");
            service.state_bindings.clear();
            service.handlers = vec![asset_handler("assets", "serve_assets", "/")];
            service.artifacts = vec![service_artifact(
                SoraArtifactKindV1::StaticAsset,
                "/app/dist/index.html",
                Some("assets"),
            )];
            Ok(())
        }
        InitTemplate::Webapp => {
            container.runtime = SoraContainerRuntimeV1::Ivm;
            container.bundle_path = "/bundles/webapp-api.to".to_owned();
            container.entrypoint = "main".to_owned();
            container.args = vec!["--http".to_owned(), "--port=8787".to_owned()];
            configure_strict_auth(container, "webapp", &host);
            container.capabilities.network = SoraNetworkPolicyV1::Allowlist(vec![
                SoraNetworkAllowlistEntryV1::new("torii.sora.internal", [443]),
                SoraNetworkAllowlistEntryV1::new("wallet.sora.internal", [443]),
            ]);
            container.capabilities.allow_wallet_signing = true;
            container.capabilities.allow_state_writes = true;
            container.capabilities.allow_model_inference = false;
            container.capabilities.allow_model_training = false;
            container.lifecycle.healthcheck_path = Some("/api/v1/health".to_owned());

            service.route = Some(public_route(host, "/api", 8787));
            service.state_bindings = vec![
                state_binding(
                    SERVICE_RW,
                    "auth_challenges",
                    "/state/auth/challenges",
                    8_192,
                    4_194_304,
                ),
                state_binding(
                    SERVICE_RW,
                    "auth_sessions",
                    "/state/auth/sessions",
                    8_192,
                    4_194_304,
                ),
            ];
            service.handlers = vec![
                query_handler("query", "serve_query", "/query"),
                update_handler(
                    "update",
                    "apply_update",
                    "/update",
                    ("updates", 1024, 65_536, 1_440),
                ),
            ];
            service.artifacts = vec![service_artifact(
                SoraArtifactKindV1::Journal,
                "/journals/webapp.journal",
                Some("update"),
            )];
            Ok(())
        }
        InitTemplate::PiiApp => {
            container.runtime = SoraContainerRuntimeV1::Ivm;
            container.bundle_path = "/bundles/pii-app-api.to".to_owned();
            container.entrypoint = "main".to_owned();
            container.args = vec!["--http".to_owned(), "--port=8788".to_owned()];
            configure_strict_auth(container, "pii-app", &host);
            container
                .env
                .insert("PII_DATA_CATEGORY_EXAMPLE".to_owned(), "health".to_owned());
            container.env.insert(
                "CONSENT_POLICY_NAMESPACE".to_owned(),
                "pii.consent.v1".to_owned(),
            );
            container.capabilities.network =
                SoraNetworkPolicyV1::Allowlist(vec![SoraNetworkAllowlistEntryV1::new(
                    "torii.sora.internal",
                    [443],
                )]);
            container.capabilities.allow_wallet_signing = false;
            container.capabilities.allow_state_writes = true;
            container.capabilities.allow_model_training = false;
            container.lifecycle.healthcheck_path = Some("/pii/api/healthz".to_owned());

            service.route = Some(public_route(host, "/pii/api", 8788));
            service.replicas = NonZeroU16::new(3).expect("nonzero literal");
            service.state_bindings = vec![
                state_binding(
                    CONFIDENTIAL_APPEND,
                    "pii_records",
                    "/state/pii/records",
                    65_536,
                    33_554_432,
                ),
                state_binding(
                    SERVICE_APPEND,
                    "pii_consent_events",
                    "/state/pii/consent",
                    8_192,
                    8_388_608,
                ),
                state_binding(
                    SERVICE_RW,
                    "pii_retention_jobs",
                    "/state/pii/retention",
                    4_096,
                    2_097_152,
                ),
                state_binding(
                    SERVICE_RW,
                    "auth_challenges",
                    "/state/auth/challenges",
                    8_192,
                    4_194_304,
                ),
                state_binding(
                    SERVICE_RW,
                    "auth_sessions",
                    "/state/auth/sessions",
                    8_192,
                    4_194_304,
                ),
            ];
            service.handlers = vec![
                query_handler("query", "serve_query", "/query"),
                update_handler(
                    "update",
                    "apply_update",
                    "/update",
                    ("updates", 512, 65_536, 1_440),
                ),
                private_update_handler(
                    "private_update",
                    "apply_private_update",
                    "/private/update",
                    ("private_updates", 256, 131_072, 2_880),
                ),
            ];
            service.artifacts = vec![
                service_artifact(
                    SoraArtifactKindV1::Journal,
                    "/journals/pii.journal",
                    Some("update"),
                ),
                service_artifact(
                    SoraArtifactKindV1::Checkpoint,
                    "/checkpoints/pii.chk",
                    Some("private_update"),
                ),
            ];
            Ok(())
        }
        InitTemplate::HayahiApp => {
            container.runtime = SoraContainerRuntimeV1::Ivm;
            container.bundle_path = "/bundles/hayahi-app-api.to".to_owned();
            container.entrypoint = "main".to_owned();
            container.args = vec!["--http".to_owned(), "--port=8787".to_owned()];
            configure_strict_auth(container, "hayahi-app", &host);
            container.env.insert(
                "HAYAHI_SHARED_STATE_NAMESPACE".to_owned(),
                "hayahi.v1".to_owned(),
            );
            container.env.insert(
                "HAYAHI_COLLECTOR_MODE".to_owned(),
                "soracloud_workers".to_owned(),
            );
            container.capabilities.network = SoraNetworkPolicyV1::Allowlist(vec![
                SoraNetworkAllowlistEntryV1::new("torii.sora.internal", [443]),
                SoraNetworkAllowlistEntryV1::new("wallet.sora.internal", [443]),
            ]);
            container.capabilities.allow_wallet_signing = true;
            container.capabilities.allow_state_writes = true;
            container.capabilities.allow_model_training = false;
            container.lifecycle.healthcheck_path = Some("/api/healthz".to_owned());

            service.route = Some(public_route(host, "/api", 8787));
            service.replicas = NonZeroU16::new(3).expect("nonzero literal");
            service.state_bindings = vec![
                state_binding(
                    SERVICE_RW,
                    "search_sessions",
                    "/state/hayahi/search/sessions",
                    131_072,
                    67_108_864,
                ),
                state_binding(
                    SERVICE_RW,
                    "search_cache",
                    "/state/hayahi/search/cache",
                    524_288,
                    134_217_728,
                ),
                state_binding(
                    SERVICE_APPEND,
                    "collector_jobs",
                    "/state/hayahi/collectors/jobs",
                    65_536,
                    33_554_432,
                ),
                state_binding(
                    SERVICE_APPEND,
                    "collector_results",
                    "/state/hayahi/collectors/results",
                    262_144,
                    134_217_728,
                ),
                state_binding(
                    SERVICE_RW,
                    "auth_challenges",
                    "/state/auth/challenges",
                    8_192,
                    4_194_304,
                ),
                state_binding(
                    SERVICE_RW,
                    "auth_sessions",
                    "/state/auth/sessions",
                    8_192,
                    4_194_304,
                ),
                state_binding(
                    CONFIDENTIAL_RW,
                    "user_saved_searches",
                    "/state/hayahi/users/saved_searches",
                    32_768,
                    8_388_608,
                ),
                state_binding(
                    CONFIDENTIAL_RW,
                    "user_preferences",
                    "/state/hayahi/users/preferences",
                    8_192,
                    4_194_304,
                ),
            ];
            service.handlers = vec![
                query_handler("health", "serve_health", "/v1/health"),
                query_handler(
                    "state_overview",
                    "serve_state_overview",
                    "/v1/state/overview",
                ),
                query_handler(
                    "collector_status",
                    "serve_collector_status",
                    "/v1/collector/status",
                ),
                query_handler("auth_me", "serve_auth_me", "/auth/me"),
                query_handler(
                    "user_preferences_get",
                    "serve_user_preferences",
                    "/v1/user/preferences",
                ),
                query_handler(
                    "saved_searches_list",
                    "serve_saved_searches",
                    "/v1/user/saved-searches",
                ),
                update_handler(
                    "auth_challenge",
                    "issue_auth_challenge",
                    "/auth/challenge",
                    ("auth_updates", 512, 32_768, 1_440),
                ),
                update_handler(
                    "search_create",
                    "enqueue_search_request",
                    "/v1/search",
                    ("search_updates", 1024, 131_072, 1_440),
                ),
                private_update_handler(
                    "auth_login",
                    "complete_auth_login",
                    "/auth/login",
                    ("private_updates", 256, 131_072, 2_880),
                ),
                private_update_handler(
                    "auth_logout",
                    "close_auth_session",
                    "/auth/logout",
                    ("private_updates", 256, 131_072, 2_880),
                ),
                private_update_handler(
                    "user_preferences_put",
                    "store_user_preferences",
                    "/v1/user/preferences",
                    ("private_updates", 256, 131_072, 2_880),
                ),
                private_update_handler(
                    "saved_searches_create",
                    "store_saved_search",
                    "/v1/user/saved-searches",
                    ("private_updates", 256, 131_072, 2_880),
                ),
            ];
            service.artifacts = vec![
                service_artifact(
                    SoraArtifactKindV1::Journal,
                    "/journals/hayahi.journal",
                    Some("search_create"),
                ),
                service_artifact(
                    SoraArtifactKindV1::Checkpoint,
                    "/checkpoints/hayahi.chk",
                    Some("user_preferences_put"),
                ),
            ];
            Ok(())
        }
    }
}

fn scaffold_init_template(
    template: InitTemplate,
    output_dir: &Path,
    service_name: &str,
    overwrite: bool,
) -> Result<Vec<String>> {
    match template {
        InitTemplate::Baseline => Ok(Vec::new()),
        InitTemplate::HttpService => {
            scaffold_http_service_template(output_dir, service_name, overwrite)
        }
        InitTemplate::Site => scaffold_site_template(output_dir, service_name, overwrite),
        InitTemplate::Webapp => scaffold_webapp_template(output_dir, service_name, overwrite),
        InitTemplate::PiiApp => scaffold_pii_app_template(output_dir, service_name, overwrite),
        InitTemplate::HayahiApp => {
            scaffold_hayahi_app_template(output_dir, service_name, overwrite)
        }
    }
}

fn scaffold_site_template(
    output_dir: &Path,
    service_name: &str,
    overwrite: bool,
) -> Result<Vec<String>> {
    let project_dir = output_dir.join("site");
    let package_name = normalized_service_label(service_name);
    let dns_host = format!("{package_name}.sora");
    let files = rooted_template_files(
        &project_dir,
        vec![
            ("package.json", site_package_json(&package_name)),
            ("tsconfig.json", SITE_TSCONFIG_JSON.to_owned()),
            ("vite.config.ts", SITE_VITE_CONFIG.to_owned()),
            ("index.html", SITE_INDEX_HTML.to_owned()),
            ("src/main.ts", SITE_MAIN_TS.to_owned()),
            ("src/App.vue", site_app_vue(service_name)),
            (".gitignore", "node_modules/\ndist/\n".to_owned()),
            ("README.md", site_readme(service_name, &dns_host)),
        ],
    );
    write_template_files(files, overwrite)
}

fn scaffold_single_api_app_template(
    output_dir: &Path,
    app_name: &str,
    overwrite: bool,
) -> Result<Vec<String>> {
    let package_name = normalized_service_label(app_name);
    let files = rooted_template_files(
        output_dir,
        vec![
            ("web/package.json", site_package_json(&package_name)),
            ("web/tsconfig.json", SITE_TSCONFIG_JSON.to_owned()),
            (
                "web/vite.config.ts",
                SINGLE_API_FRONTEND_VITE_CONFIG.to_owned(),
            ),
            ("web/index.html", SITE_INDEX_HTML.to_owned()),
            ("web/src/main.ts", SITE_MAIN_TS.to_owned()),
            ("web/src/App.vue", single_api_frontend_app_vue(app_name)),
            ("web/.gitignore", "node_modules/\ndist/\n".to_owned()),
            (
                "services/api/contract/api_service.ko",
                single_api_contract_ko(app_name),
            ),
            (
                "services/api/dev-server.mjs",
                single_api_api_dev_server_mjs(app_name),
            ),
            ("services/api/dev.sh", SINGLE_API_API_DEV_SH.to_owned()),
            ("services/api/build.sh", single_api_api_build_sh()),
            (
                "services/api/verify-build.sh",
                single_api_api_verify_build_sh(),
            ),
            ("services/api/.gitignore", "build/\ntmp/\n".to_owned()),
            ("services/api/README.md", single_api_api_readme(app_name)),
            ("dev.sh", SINGLE_API_LOCAL_DEV_SH.to_owned()),
            ("build-and-sync.sh", single_api_build_and_sync_sh()),
            ("doctor.sh", single_api_doctor_sh()),
            ("release.sh", single_api_release_sh()),
            ("deploy.sh", single_api_deploy_sh()),
            ("upgrade.sh", single_api_upgrade_sh()),
            (
                ".gitignore",
                "web/node_modules/\nweb/dist/\nservices/api/build/\nservices/api/tmp/\n".to_owned(),
            ),
            ("README.md", single_api_app_readme(app_name, &package_name)),
        ],
    );
    write_template_files(files, overwrite)
}

fn scaffold_http_service_template(
    output_dir: &Path,
    service_name: &str,
    overwrite: bool,
) -> Result<Vec<String>> {
    let package_name = normalized_service_label(service_name);
    let files = rooted_template_files(
        output_dir,
        vec![
            (
                "http-service/app/server.mjs",
                http_service_server_mjs(service_name),
            ),
            (
                "http-service/inrou/README.md",
                http_service_inrou_assets_readme(),
            ),
            ("http-service/dev.sh", HTTP_SERVICE_DEV_SH.to_owned()),
            (
                "http-service/build.sh",
                http_service_build_sh("http-service.tgz"),
            ),
            ("http-service/.gitignore", "build/\ntmp/\n".to_owned()),
            (
                "http-service/README.md",
                http_service_readme(service_name, &package_name),
            ),
            ("dev.sh", HTTP_SERVICE_LOCAL_DEV_SH.to_owned()),
            (
                "build-and-sync.sh",
                http_service_build_and_sync_sh("http-service.tgz"),
            ),
            ("doctor.sh", http_service_doctor_sh()),
            ("release.sh", http_service_release_sh()),
            ("deploy.sh", http_service_deploy_sh()),
            ("upgrade.sh", http_service_upgrade_sh()),
        ],
    );
    write_template_files(files, overwrite)
}

fn scaffold_webapp_template(
    output_dir: &Path,
    service_name: &str,
    overwrite: bool,
) -> Result<Vec<String>> {
    let project_dir = output_dir.join("webapp");
    let package_name = normalized_service_label(service_name);
    let files = rooted_template_files(
        &project_dir,
        vec![
            ("package.json", webapp_root_package_json(&package_name)),
            (
                "frontend/package.json",
                webapp_frontend_package_json(&package_name),
            ),
            ("frontend/tsconfig.json", SITE_TSCONFIG_JSON.to_owned()),
            (
                "frontend/vite.config.ts",
                WEBAPP_FRONTEND_VITE_CONFIG.to_owned(),
            ),
            ("frontend/index.html", SITE_INDEX_HTML.to_owned()),
            ("frontend/src/main.ts", SITE_MAIN_TS.to_owned()),
            (
                "frontend/src/App.vue",
                webapp_frontend_app_vue(service_name),
            ),
            ("api/server.mjs", webapp_api_server_mjs()),
            ("README.md", webapp_readme(service_name)),
            (
                ".gitignore",
                "node_modules/\nfrontend/node_modules/\nfrontend/dist/\n".to_owned(),
            ),
        ],
    );
    write_template_files(files, overwrite)
}

fn scaffold_pii_app_template(
    output_dir: &Path,
    service_name: &str,
    overwrite: bool,
) -> Result<Vec<String>> {
    let project_dir = output_dir.join("pii-app");
    let package_name = normalized_service_label(service_name);
    let files = rooted_template_files(
        &project_dir,
        vec![
            ("package.json", pii_app_root_package_json(&package_name)),
            (
                "frontend/package.json",
                pii_app_frontend_package_json(&package_name),
            ),
            ("frontend/tsconfig.json", SITE_TSCONFIG_JSON.to_owned()),
            (
                "frontend/vite.config.ts",
                PII_APP_FRONTEND_VITE_CONFIG.to_owned(),
            ),
            ("frontend/index.html", SITE_INDEX_HTML.to_owned()),
            ("frontend/src/main.ts", SITE_MAIN_TS.to_owned()),
            (
                "frontend/src/App.vue",
                pii_app_frontend_app_vue(service_name),
            ),
            ("api/server.mjs", pii_app_api_server_mjs()),
            (
                "policy/consent_policy_template.json",
                pii_app_consent_policy_template(),
            ),
            (
                "policy/retention_policy_template.json",
                pii_app_retention_policy_template(),
            ),
            (
                "policy/deletion_workflow_template.json",
                pii_app_deletion_workflow_template(),
            ),
            (
                ".gitignore",
                "node_modules/\nfrontend/node_modules/\nfrontend/dist/\n".to_owned(),
            ),
            ("README.md", pii_app_readme(service_name)),
        ],
    );
    write_template_files(files, overwrite)
}

fn scaffold_hayahi_app_template(
    output_dir: &Path,
    service_name: &str,
    overwrite: bool,
) -> Result<Vec<String>> {
    let project_dir = output_dir.join("hayahi-app");
    let package_name = normalized_service_label(service_name);
    let files = rooted_template_files(
        &project_dir,
        vec![
            ("package.json", hayahi_app_root_package_json(&package_name)),
            (
                "contract/hayahi_api.ko",
                hayahi_app_contract_ko(service_name),
            ),
            ("build.sh", hayahi_app_build_sh()),
            (".gitignore", "build/\n".to_owned()),
            ("README.md", hayahi_app_readme(service_name)),
        ],
    );
    write_template_files(files, overwrite)
}

fn scaffold_split_app_template(
    output_dir: &Path,
    app_name: &str,
    overwrite: bool,
    existing_repo: bool,
) -> Result<Vec<String>> {
    if existing_repo {
        return scaffold_split_app_existing_repo_template(output_dir, app_name, overwrite);
    }

    let package_name = normalized_service_label(app_name);
    let files = rooted_template_files(
        output_dir,
        vec![
            (
                "frontend/package.json",
                split_app_frontend_package_json(&package_name),
            ),
            ("frontend/tsconfig.json", SITE_TSCONFIG_JSON.to_owned()),
            (
                "frontend/vite.config.ts",
                SPLIT_APP_FRONTEND_VITE_CONFIG.to_owned(),
            ),
            (
                "frontend/scripts/validate-production-env.mjs",
                SPLIT_APP_FRONTEND_VALIDATE_PRODUCTION_ENV_MJS.to_owned(),
            ),
            ("frontend/index.html", SITE_INDEX_HTML.to_owned()),
            ("frontend/src/main.ts", SITE_MAIN_TS.to_owned()),
            (
                "frontend/src/App.vue",
                split_app_frontend_app_vue(app_name),
            ),
            (
                "services/live/app/server.mjs",
                split_app_live_server_mjs(&format!("{app_name} live")),
            ),
            (
                "services/live/inrou/README.md",
                http_service_inrou_assets_readme(),
            ),
            ("services/live/inrou/x86_64/.gitkeep", String::new()),
            ("services/live/inrou/aarch64/.gitkeep", String::new()),
            ("services/live/dev.sh", HTTP_SERVICE_DEV_SH.to_owned()),
            (
                "services/live/build.sh",
                http_service_build_sh("live-api.tgz"),
            ),
            ("services/live/.gitignore", "build/\ntmp/\n".to_owned()),
            ("services/live/README.md", split_app_live_readme(app_name)),
            (
                "services/vault/contract/vault_api.ko",
                split_app_vault_contract_ko(app_name),
            ),
            (
                "services/vault/dev-server.mjs",
                split_app_vault_dev_server_mjs(app_name),
            ),
            (
                "services/vault/dev.sh",
                SPLIT_APP_VAULT_DEV_SH.to_owned(),
            ),
            ("services/vault/build.sh", split_app_vault_build_sh()),
            (
                "services/vault/verify-build.sh",
                split_app_vault_verify_build_sh(),
            ),
            ("services/vault/.gitignore", "build/\ntmp/\n".to_owned()),
            (
                "services/vault/README.md",
                split_app_vault_readme(app_name),
            ),
            ("dev.sh", SPLIT_APP_LOCAL_DEV_SH.to_owned()),
            ("build-and-sync.sh", split_app_build_and_sync_sh()),
            ("doctor.sh", split_app_doctor_sh()),
            ("release.sh", split_app_release_sh()),
            ("deploy.sh", split_app_deploy_sh()),
            ("upgrade.sh", split_app_upgrade_sh()),
            (
                ".gitignore",
                "frontend/node_modules/\nfrontend/dist/\nservices/live/build/\nservices/live/tmp/\nservices/vault/build/\nservices/vault/tmp/\n"
                    .to_owned(),
            ),
            ("README.md", split_app_readme(app_name, &package_name)),
        ],
    );
    write_template_files(files, overwrite)
}

fn scaffold_split_app_existing_repo_template(
    output_dir: &Path,
    app_name: &str,
    overwrite: bool,
) -> Result<Vec<String>> {
    let files = rooted_template_files(
        output_dir,
        vec![
            (
                "build-and-sync.sh",
                split_app_existing_repo_build_and_sync_sh(),
            ),
            ("doctor.sh", split_app_doctor_sh()),
            ("release.sh", split_app_release_sh()),
            ("deploy.sh", split_app_deploy_sh()),
            ("upgrade.sh", split_app_upgrade_sh()),
            (
                ".gitignore",
                "services/live/build/\nservices/live/tmp/\nservices/vault/build/\nservices/vault/tmp/\n"
                    .to_owned(),
            ),
            ("README.md", split_app_existing_repo_readme(app_name)),
        ],
    );
    write_template_files(files, overwrite)
}

fn rooted_template_files(root: &Path, files: Vec<(&str, String)>) -> Vec<(PathBuf, String)> {
    files
        .into_iter()
        .map(|(path, body)| (root.join(path), body))
        .collect()
}

fn write_template_files(files: Vec<(PathBuf, String)>, overwrite: bool) -> Result<Vec<String>> {
    let mut written = Vec::with_capacity(files.len());
    for (path, body) in files {
        write_template_file(&path, &body, overwrite)?;
        written.push(path.to_string_lossy().into_owned());
    }
    Ok(written)
}

fn write_template_file(path: &Path, body: &str, overwrite: bool) -> Result<()> {
    ensure_can_write(path, overwrite)?;
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).wrap_err_with(|| {
            format!("failed to create template directory {}", parent.display())
        })?;
    }
    let body = normalize_template_shell_vars(body);
    fs::write(path, body)
        .wrap_err_with(|| format!("failed to write template file {}", path.display()))?;
    mark_template_file_executable(path)?;
    Ok(())
}

fn normalize_template_shell_vars(body: &str) -> String {
    body.replace("${{BASH_SOURCE[0]}}", "${BASH_SOURCE[0]}")
}

fn mark_template_file_executable(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;

        let extension = path.extension().and_then(|value| value.to_str());
        if extension == Some("sh") {
            let mut permissions = fs::metadata(path)
                .wrap_err_with(|| format!("failed to stat template file {}", path.display()))?
                .permissions();
            permissions.set_mode(0o755);
            fs::set_permissions(path, permissions).wrap_err_with(|| {
                format!("failed to mark template file executable {}", path.display())
            })?;
        }
    }
    Ok(())
}

fn normalized_service_label(service_name: &str) -> String {
    let mut out = String::new();
    for ch in service_name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if (ch == '-' || ch == '_') && !out.ends_with('-') {
            out.push('-');
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        "sora-app".to_owned()
    } else {
        out
    }
}

fn normalized_contract_identifier(name: &str) -> String {
    let mut out = String::new();
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    while out.starts_with('_') {
        out.remove(0);
    }
    while out.ends_with('_') {
        out.pop();
    }
    if out.is_empty() {
        "sora_contract".to_owned()
    } else if out
        .chars()
        .next()
        .expect("nonempty contract identifier")
        .is_ascii_digit()
    {
        format!("sora_{out}")
    } else {
        out
    }
}

const SORACLOUD_TEMPLATE_MARKER_PREFIX: &str = "__SORACLOUD_TEMPLATE_";

fn render_soracloud_template(template: &str, replacements: &[(&str, &str)]) -> String {
    let mut rendered = String::with_capacity(template.len());
    let mut remainder = template;
    while let Some(offset) = remainder.find(SORACLOUD_TEMPLATE_MARKER_PREFIX) {
        rendered.push_str(&remainder[..offset]);
        let marker_and_tail = &remainder[offset..];
        let (marker, value) = replacements
            .iter()
            .find(|(marker, _)| marker_and_tail.starts_with(marker))
            .unwrap_or_else(|| panic!("unknown Soracloud scaffold marker in `{marker_and_tail}`"));
        rendered.push_str(value);
        remainder = &marker_and_tail[marker.len()..];
    }
    rendered.push_str(remainder);
    rendered
}

fn site_package_json(package_name: &str) -> String {
    render_soracloud_template(
        include_str!("soracloud/templates/site_package_json.json"),
        &[("__SORACLOUD_TEMPLATE_PACKAGE_NAME_DISPLAY__", package_name)],
    )
}

fn webapp_root_package_json(package_name: &str) -> String {
    render_soracloud_template(
        include_str!("soracloud/templates/webapp_root_package_json.json"),
        &[("__SORACLOUD_TEMPLATE_PACKAGE_NAME_DISPLAY__", package_name)],
    )
}

fn webapp_frontend_package_json(package_name: &str) -> String {
    render_soracloud_template(
        include_str!("soracloud/templates/webapp_frontend_package_json.json"),
        &[("__SORACLOUD_TEMPLATE_PACKAGE_NAME_DISPLAY__", package_name)],
    )
}

fn pii_app_root_package_json(package_name: &str) -> String {
    render_soracloud_template(
        include_str!("soracloud/templates/pii_app_root_package_json.json"),
        &[("__SORACLOUD_TEMPLATE_PACKAGE_NAME_DISPLAY__", package_name)],
    )
}

fn pii_app_frontend_package_json(package_name: &str) -> String {
    render_soracloud_template(
        include_str!("soracloud/templates/pii_app_frontend_package_json.json"),
        &[("__SORACLOUD_TEMPLATE_PACKAGE_NAME_DISPLAY__", package_name)],
    )
}

fn hayahi_app_root_package_json(package_name: &str) -> String {
    render_soracloud_template(
        include_str!("soracloud/templates/hayahi_app_root_package_json.json"),
        &[("__SORACLOUD_TEMPLATE_PACKAGE_NAME_DISPLAY__", package_name)],
    )
}

fn site_tsconfig_json() -> &'static str {
    include_str!("soracloud/templates/v1/site_tsconfig.json")
}

fn site_vite_config() -> &'static str {
    include_str!("soracloud/templates/v1/site_vite.config.ts")
}

fn single_api_frontend_vite_config() -> &'static str {
    include_str!("soracloud/templates/v1/single_api_frontend_vite.config.ts")
}

fn webapp_frontend_vite_config() -> &'static str {
    include_str!("soracloud/templates/v1/webapp_frontend_vite.config.ts")
}

fn pii_app_frontend_vite_config() -> &'static str {
    include_str!("soracloud/templates/v1/pii_app_frontend_vite.config.ts")
}

fn site_index_html() -> &'static str {
    include_str!("soracloud/templates/v1/site_index.html")
}

fn site_main_ts() -> &'static str {
    include_str!("soracloud/templates/v1/site_main.ts")
}

fn site_app_vue(service_name: &str) -> String {
    render_soracloud_template(
        include_str!("soracloud/templates/site_app_vue.vue"),
        &[("__SORACLOUD_TEMPLATE_SERVICE_NAME_DISPLAY__", service_name)],
    )
}

fn single_api_frontend_app_vue(app_name: &str) -> String {
    include_str!("soracloud/templates/v1/static/single_api_frontend_app.vue")
        .replace("__APP_NAME__", app_name)
}

fn webapp_frontend_app_vue(service_name: &str) -> String {
    include_str!("soracloud/templates/v1/static/webapp_frontend_app.vue")
        .replace("__SERVICE_NAME__", service_name)
}

fn single_api_contract_ko(app_name: &str) -> String {
    let seiyaku_name = format!("{}_api_service", normalized_contract_identifier(app_name));
    include_str!("soracloud/templates/v1/static/single_api_contract.ko")
        .replace("__CONTRACT_NAME__", &seiyaku_name)
        .replace("__APP_NAME__", app_name)
}

fn pii_app_frontend_app_vue(service_name: &str) -> String {
    include_str!("soracloud/templates/v1/static/pii_app_frontend_app.vue")
        .replace("__SERVICE_NAME__", service_name)
}

fn hayahi_app_contract_ko(service_name: &str) -> String {
    include_str!("soracloud/templates/v1/static/hayahi_app_contract.ko")
        .replace("__CONTRACT_NAME__", "HayahiSoracloudCore")
        .replace("__SERVICE_NAME__", service_name)
}

fn soracloud_auth_core_mjs() -> &'static str {
    include_str!("soracloud/templates/v1/soracloud_auth_core.mjs")
}

const WEBAPP_API_TAIL_V1: &str = include_str!("soracloud/assets/v1/webapp_api_tail.mjs");
const PII_API_TAIL_V1: &str = include_str!("soracloud/assets/v1/pii_api_tail.mjs");

fn webapp_api_server_mjs() -> String {
    let mut script = String::from(soracloud_auth_core_mjs());
    script.push_str(WEBAPP_API_TAIL_V1);
    script
}

fn pii_app_api_server_mjs() -> String {
    let mut script = String::from(soracloud_auth_core_mjs());
    script.push_str(PII_API_TAIL_V1);
    script
}

fn single_api_api_build_sh() -> String {
    include_str!("soracloud/templates/v1/single_api_api_build.sh").to_owned()
}

fn single_api_api_dev_sh() -> &'static str {
    include_str!("soracloud/templates/v1/single_api_api_dev.sh")
}

fn single_api_api_dev_server_mjs(app_name: &str) -> String {
    let app_name_template_debug = format!("{app_name:?}");
    render_soracloud_template(
        include_str!("soracloud/templates/single_api_api_dev_server_mjs.mjs"),
        &[(
            "__SORACLOUD_TEMPLATE_APP_NAME_DEBUG__",
            app_name_template_debug.as_str(),
        )],
    )
}

fn single_api_api_verify_build_sh() -> String {
    include_str!("soracloud/templates/v1/single_api_api_verify_build.sh").to_owned()
}

fn hayahi_app_build_sh() -> String {
    include_str!("soracloud/templates/v1/hayahi_app_build.sh").to_owned()
}

fn http_service_build_sh(bundle_name: &str) -> String {
    let prelude = iroha_shell_command_prelude();
    render_soracloud_template(
        include_str!("soracloud/templates/http_service_build_sh.sh"),
        &[
            ("__SORACLOUD_TEMPLATE_BUNDLE_NAME_DISPLAY__", bundle_name),
            ("__SORACLOUD_TEMPLATE_PRELUDE_DISPLAY__", prelude),
        ],
    )
}

fn http_service_dev_sh() -> &'static str {
    include_str!("soracloud/templates/v1/http_service_dev.sh")
}

fn http_service_local_dev_sh() -> &'static str {
    include_str!("soracloud/templates/v1/http_service_local_dev.sh")
}

fn iroha_shell_command_prelude() -> &'static str {
    include_str!("soracloud/templates/v1/iroha_shell_command_prelude.sh")
}

fn http_service_build_and_sync_sh(bundle_name: &str) -> String {
    let prelude = iroha_shell_command_prelude();
    render_soracloud_template(
        include_str!("soracloud/templates/http_service_build_and_sync_sh.sh"),
        &[
            ("__SORACLOUD_TEMPLATE_BUNDLE_NAME_DISPLAY__", bundle_name),
            ("__SORACLOUD_TEMPLATE_PRELUDE_DISPLAY__", prelude),
        ],
    )
}

fn http_service_doctor_sh() -> String {
    let prelude = iroha_shell_command_prelude();
    include_str!("soracloud/templates/v1/static/http_service_doctor.sh")
        .replace("{prelude}", prelude)
}

fn http_service_release_sh() -> String {
    let prelude = iroha_shell_command_prelude();
    include_str!("soracloud/templates/v1/static/http_service_release.sh")
        .replace("{prelude}", prelude)
}

fn http_service_deploy_sh() -> String {
    let prelude = iroha_shell_command_prelude();
    include_str!("soracloud/templates/v1/static/http_service_deploy.sh")
        .replace("{prelude}", prelude)
}

fn http_service_upgrade_sh() -> String {
    let prelude = iroha_shell_command_prelude();
    include_str!("soracloud/templates/v1/static/http_service_upgrade.sh")
        .replace("{prelude}", prelude)
}

fn http_service_server_mjs(service_name: &str) -> String {
    let service_name_template_debug = format!("{service_name:?}");
    render_soracloud_template(
        include_str!("soracloud/templates/http_service_server_mjs.mjs"),
        &[(
            "__SORACLOUD_TEMPLATE_SERVICE_NAME_DEBUG__",
            service_name_template_debug.as_str(),
        )],
    )
}

fn split_app_live_server_mjs(service_name: &str) -> String {
    let service_name_template_debug = format!("{service_name:?}");
    render_soracloud_template(
        include_str!("soracloud/templates/split_app_live_server_mjs.mjs"),
        &[(
            "__SORACLOUD_TEMPLATE_SERVICE_NAME_DEBUG__",
            service_name_template_debug.as_str(),
        )],
    )
}

fn http_service_readme(service_name: &str, package_name: &str) -> String {
    render_soracloud_template(
        include_str!("soracloud/templates/http_service_readme.md"),
        &[
            ("__SORACLOUD_TEMPLATE_SERVICE_NAME_DISPLAY__", service_name),
            ("__SORACLOUD_TEMPLATE_PACKAGE_NAME_DISPLAY__", package_name),
        ],
    )
}

fn split_app_frontend_package_json(package_name: &str) -> String {
    render_soracloud_template(
        include_str!("soracloud/templates/split_app_frontend_package_json.json"),
        &[("__SORACLOUD_TEMPLATE_PACKAGE_NAME_DISPLAY__", package_name)],
    )
}

fn split_app_frontend_app_vue(app_name: &str) -> String {
    render_soracloud_template(
        include_str!("soracloud/templates/split_app_frontend_app_vue.vue"),
        &[("__SORACLOUD_TEMPLATE_APP_NAME_DISPLAY__", app_name)],
    )
}

fn split_app_vault_dev_server_mjs(app_name: &str) -> String {
    let app_name_template_debug = format!("{app_name:?}");
    render_soracloud_template(
        include_str!("soracloud/templates/split_app_vault_dev_server_mjs.mjs"),
        &[(
            "__SORACLOUD_TEMPLATE_APP_NAME_DEBUG__",
            app_name_template_debug.as_str(),
        )],
    )
}

fn split_app_vault_contract_ko(app_name: &str) -> String {
    let seiyaku_name = format!("{}_vault_api", normalized_contract_identifier(app_name));
    render_soracloud_template(
        include_str!("soracloud/templates/split_app_vault_contract_ko.ko"),
        &[(
            "__SORACLOUD_TEMPLATE_SEIYAKU_NAME_DISPLAY__",
            seiyaku_name.as_str(),
        )],
    )
}

fn split_app_live_readme(app_name: &str) -> String {
    render_soracloud_template(
        include_str!("soracloud/templates/split_app_live_readme.md"),
        &[("__SORACLOUD_TEMPLATE_APP_NAME_DISPLAY__", app_name)],
    )
}

fn split_app_vault_readme(app_name: &str) -> String {
    render_soracloud_template(
        include_str!("soracloud/templates/split_app_vault_readme.md"),
        &[("__SORACLOUD_TEMPLATE_APP_NAME_DISPLAY__", app_name)],
    )
}

fn http_service_inrou_assets_readme() -> String {
    include_str!("soracloud/templates/v1/http_service_inrou_assets_readme.md").to_owned()
}

fn split_app_frontend_validate_production_env_mjs() -> &'static str {
    include_str!("soracloud/templates/v1/split_app_frontend_validate_production_env.mjs")
}

fn split_app_frontend_vite_config() -> &'static str {
    include_str!("soracloud/templates/v1/split_app_frontend_vite.config.ts")
}

fn split_app_vault_build_sh() -> String {
    include_str!("soracloud/templates/v1/split_app_vault_build.sh").to_owned()
}

fn split_app_vault_dev_sh() -> &'static str {
    include_str!("soracloud/templates/v1/split_app_vault_dev.sh")
}

fn split_app_vault_verify_build_sh() -> String {
    include_str!("soracloud/templates/v1/split_app_vault_verify_build.sh").to_owned()
}

fn single_api_app_readme(app_name: &str, package_name: &str) -> String {
    render_soracloud_template(
        include_str!("soracloud/templates/single_api_app_readme.md"),
        &[
            ("__SORACLOUD_TEMPLATE_APP_NAME_DISPLAY__", app_name),
            ("__SORACLOUD_TEMPLATE_PACKAGE_NAME_DISPLAY__", package_name),
        ],
    )
}

fn webapp_readme(service_name: &str) -> String {
    render_soracloud_template(
        include_str!("soracloud/templates/webapp_readme.md"),
        &[("__SORACLOUD_TEMPLATE_SERVICE_NAME_DISPLAY__", service_name)],
    )
}

fn split_app_local_dev_sh() -> &'static str {
    include_str!("soracloud/templates/v1/split_app_local_dev.sh")
}

fn split_app_build_and_sync_sh() -> String {
    let prelude = iroha_shell_command_prelude();
    include_str!("soracloud/templates/v1/static/split_app_build_and_sync.sh")
        .replace("{prelude}", prelude)
}

fn split_app_existing_repo_build_and_sync_sh() -> String {
    let prelude = iroha_shell_command_prelude();
    include_str!("soracloud/templates/v1/static/split_app_existing_repo_build_and_sync.sh")
        .replace("{prelude}", prelude)
}

fn split_app_doctor_sh() -> String {
    let prelude = iroha_shell_command_prelude();
    include_str!("soracloud/templates/v1/static/split_app_doctor.sh").replace("{prelude}", prelude)
}

fn split_app_release_sh() -> String {
    let prelude = iroha_shell_command_prelude();
    include_str!("soracloud/templates/v1/static/split_app_release.sh").replace("{prelude}", prelude)
}

fn split_app_deploy_sh() -> String {
    include_str!("soracloud/templates/v1/split_app_deploy.sh").to_owned()
}

fn split_app_upgrade_sh() -> String {
    let prelude = iroha_shell_command_prelude();
    include_str!("soracloud/templates/v1/static/split_app_upgrade.sh").replace("{prelude}", prelude)
}

fn split_app_readme(app_name: &str, package_name: &str) -> String {
    render_soracloud_template(
        include_str!("soracloud/templates/split_app_readme.md"),
        &[
            ("__SORACLOUD_TEMPLATE_APP_NAME_DISPLAY__", app_name),
            ("__SORACLOUD_TEMPLATE_PACKAGE_NAME_DISPLAY__", package_name),
        ],
    )
}

fn split_app_existing_repo_readme(app_name: &str) -> String {
    render_soracloud_template(
        include_str!("soracloud/templates/split_app_existing_repo_readme.md"),
        &[("__SORACLOUD_TEMPLATE_APP_NAME_DISPLAY__", app_name)],
    )
}

fn pii_app_consent_policy_template() -> String {
    include_str!("soracloud/templates/v1/pii_app_consent_policy.json").to_owned()
}

fn pii_app_retention_policy_template() -> String {
    include_str!("soracloud/templates/v1/pii_app_retention_policy.json").to_owned()
}

fn pii_app_deletion_workflow_template() -> String {
    include_str!("soracloud/templates/v1/pii_app_deletion_workflow.json").to_owned()
}

fn site_readme(service_name: &str, dns_host: &str) -> String {
    render_soracloud_template(
        include_str!("soracloud/templates/site_readme.md"),
        &[
            ("__SORACLOUD_TEMPLATE_SERVICE_NAME_DISPLAY__", service_name),
            ("__SORACLOUD_TEMPLATE_DNS_HOST_DISPLAY__", dns_host),
        ],
    )
}

fn single_api_api_readme(app_name: &str) -> String {
    render_soracloud_template(
        include_str!("soracloud/templates/single_api_api_readme.md"),
        &[("__SORACLOUD_TEMPLATE_APP_NAME_DISPLAY__", app_name)],
    )
}

fn single_api_local_dev_sh() -> &'static str {
    include_str!("soracloud/templates/v1/single_api_local_dev.sh")
}

fn single_api_build_and_sync_sh() -> String {
    let prelude = iroha_shell_command_prelude();
    include_str!("soracloud/templates/v1/static/single_api_build_and_sync.sh")
        .replace("{prelude}", prelude)
}

fn single_api_doctor_sh() -> String {
    let prelude = iroha_shell_command_prelude();
    include_str!("soracloud/templates/v1/static/single_api_doctor.sh").replace("{prelude}", prelude)
}

fn single_api_release_sh() -> String {
    let prelude = iroha_shell_command_prelude();
    include_str!("soracloud/templates/v1/static/single_api_release.sh")
        .replace("{prelude}", prelude)
}

fn single_api_deploy_sh() -> String {
    let prelude = iroha_shell_command_prelude();
    include_str!("soracloud/templates/v1/static/single_api_deploy.sh").replace("{prelude}", prelude)
}

fn single_api_upgrade_sh() -> String {
    let prelude = iroha_shell_command_prelude();
    include_str!("soracloud/templates/v1/static/single_api_upgrade.sh")
        .replace("{prelude}", prelude)
}

fn pii_app_readme(service_name: &str) -> String {
    render_soracloud_template(
        include_str!("soracloud/templates/pii_app_readme.md"),
        &[("__SORACLOUD_TEMPLATE_SERVICE_NAME_DISPLAY__", service_name)],
    )
}

fn hayahi_app_readme(service_name: &str) -> String {
    render_soracloud_template(
        include_str!("soracloud/templates/hayahi_app_readme.md"),
        &[("__SORACLOUD_TEMPLATE_SERVICE_NAME_DISPLAY__", service_name)],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha::data_model::soracloud::{
        SECRET_ENVELOPE_VERSION_V1, SecretEnvelopeEncryptionV1, SoraInrouGuestImageV1,
        SoraInrouGuestIsaV1, SoraServiceExecutionPlaneV1,
    };
    use iroha_crypto::Algorithm;
    use iroha_version::codec::{DecodeVersioned as _, EncodeVersioned as _};
    use norito::json::Value;
    use rand::rand_core::{TryCryptoRng, TryRngCore};
    use std::{
        collections::{BTreeMap, BTreeSet},
        fmt,
        net::{TcpListener, TcpStream},
        path::Path,
        process::Command,
        sync::{
            Arc, Mutex,
            atomic::{AtomicBool, Ordering},
        },
        thread,
        time::Duration,
        time::{Instant, SystemTime, UNIX_EPOCH},
    };

    const STATIC_ASSETS_V1: [&str; 22] = [
        include_str!("soracloud/assets/v1/tests/http_local.sh"),
        include_str!("soracloud/assets/v1/tests/exit_130.sh"),
        include_str!("soracloud/assets/v1/tests/http_build_sync.sh"),
        include_str!("soracloud/assets/v1/tests/http_deploy.sh"),
        include_str!("soracloud/assets/v1/tests/http_upgrade.sh"),
        include_str!("soracloud/assets/v1/tests/app_local.sh"),
        include_str!("soracloud/assets/v1/tests/exit_130.sh"),
        include_str!("soracloud/assets/v1/tests/app_build_sync.sh"),
        include_str!("soracloud/assets/v1/tests/app_release.sh"),
        include_str!("soracloud/assets/v1/tests/app_upgrade.sh"),
        include_str!("soracloud/assets/v1/tests/split_release_build.sh"),
        include_str!("soracloud/assets/v1/tests/inrou_reuse_build.sh"),
        concat!(
            include_str!("soracloud/assets/v1/tests/legacy_static_site.prefix.json"),
            "            }"
        ),
        concat!(
            include_str!("soracloud/assets/v1/tests/auth_success_values.prefix.mjs"),
            "            "
        ),
        include_str!("soracloud/assets/v1/tests/auth_file_state.mjs"),
        include_str!("soracloud/assets/v1/tests/auth_shared_setup.mjs"),
        include_str!("soracloud/assets/v1/tests/auth_shared_body.mjs"),
        include_str!("soracloud/assets/v1/tests/auth_session_cookie.mjs"),
        include_str!("soracloud/assets/v1/tests/auth_cleanup_locks.mjs"),
        include_str!("soracloud/assets/v1/tests/auth_login_failures.mjs"),
        include_str!("soracloud/assets/v1/tests/auth_handlers_success.mjs"),
        include_str!("soracloud/assets/v1/tests/auth_bad_requests.mjs"),
    ];

    const TEST_HARNESSES_V1: [&str; 25] = [
        include_str!("soracloud/assets/v1/tests/pii_startup_import.mjs"),
        include_str!("soracloud/assets/v1/tests/pii_auth_core_import.mjs"),
        include_str!("soracloud/assets/v1/tests/http_service_smoke.mjs"),
        include_str!("soracloud/assets/v1/tests/single_api_dev_smoke.mjs"),
        include_str!("soracloud/assets/v1/tests/split_app_live_smoke.mjs"),
        include_str!("soracloud/assets/v1/tests/split_app_vault_dev_smoke.mjs"),
        include_str!("soracloud/assets/v1/tests/webapp_strict_key_fail.mjs"),
        include_str!("soracloud/assets/v1/tests/webapp_invalid_mode_fail.mjs"),
        include_str!("soracloud/assets/v1/tests/webapp_external_state_required_fail.mjs"),
        include_str!("soracloud/assets/v1/tests/webapp_external_state_default_required_fail.mjs"),
        include_str!("soracloud/assets/v1/tests/webapp_external_state_production_disable_fail.mjs"),
        include_str!("soracloud/assets/v1/tests/webapp_invalid_external_adapter_shape_fail.mjs"),
        include_str!("soracloud/assets/v1/tests/webapp_external_adapter_smoke.mjs"),
        include_str!("soracloud/assets/v1/tests/pii_external_state_required_fail.mjs"),
        include_str!("soracloud/assets/v1/tests/pii_external_state_default_required_fail.mjs"),
        include_str!("soracloud/assets/v1/tests/pii_external_state_production_disable_fail.mjs"),
        include_str!("soracloud/assets/v1/tests/pii_invalid_external_adapter_shape_fail.mjs"),
        include_str!("soracloud/assets/v1/tests/pii_external_adapter_smoke.mjs"),
        include_str!("soracloud/assets/v1/tests/webapp_capability_map_required.mjs"),
        include_str!("soracloud/assets/v1/tests/webapp_shared_sessions_smoke.mjs"),
        include_str!("soracloud/assets/v1/tests/webapp_replay_lock_contention.mjs"),
        include_str!("soracloud/assets/v1/tests/pii_replay_lock_contention.mjs"),
        include_str!("soracloud/assets/v1/tests/webapp_origin_mismatch.mjs"),
        include_str!("soracloud/assets/v1/tests/pii_origin_mismatch.mjs"),
        include_str!("soracloud/assets/v1/tests/pii_capability_authorization.mjs"),
    ];

    struct FailingSoracloudSignatureNonceRng;

    #[derive(Debug)]
    struct FailingSoracloudSignatureNonceRngError;

    impl fmt::Display for FailingSoracloudSignatureNonceRngError {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("failing Soracloud signature nonce RNG")
        }
    }

    impl TryRngCore for FailingSoracloudSignatureNonceRng {
        type Error = FailingSoracloudSignatureNonceRngError;

        fn try_next_u32(&mut self) -> std::result::Result<u32, Self::Error> {
            Err(FailingSoracloudSignatureNonceRngError)
        }

        fn try_next_u64(&mut self) -> std::result::Result<u64, Self::Error> {
            Err(FailingSoracloudSignatureNonceRngError)
        }

        fn try_fill_bytes(&mut self, _dst: &mut [u8]) -> std::result::Result<(), Self::Error> {
            Err(FailingSoracloudSignatureNonceRngError)
        }
    }

    impl TryCryptoRng for FailingSoracloudSignatureNonceRng {}

    fn temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos();
        let path = std::env::temp_dir().join(format!("iroha_soracloud_cli_{name}_{nanos}"));
        fs::create_dir_all(&path).expect("create temp dir");
        path
    }

    fn assert_request_has_no_inline_signing_fields(request: &impl JsonSerialize) {
        let Value::Object(body) =
            norito::json::to_value(request).expect("serialize Soracloud request")
        else {
            panic!("Soracloud request must serialize as a JSON object");
        };
        for field in ["authority", "private_key"] {
            assert!(
                !body.contains_key(field),
                "Soracloud request serialized retired field `{field}`"
            );
        }
    }

    #[test]
    fn bundle_pack_writes_deterministic_canonical_archive_and_reports_exact_bytes() {
        let dir = temp_dir("bundle_pack_canonical");
        let source = dir.join("server.mjs");
        let output = dir.join("build/service.tgz");
        let source_payload = b"#!/usr/bin/env node\nconsole.log('ready');\n";
        fs::write(&source, source_payload).expect("write bundle source");
        fs::create_dir_all(output.parent().expect("output parent")).expect("create output parent");
        fs::write(&output, b"stale archive").expect("write stale output");

        let first = BundlePackArgs {
            source: source.clone(),
            archive_path: "app/server.mjs".to_owned(),
            output: output.clone(),
            executable: true,
        }
        .run()
        .expect("pack canonical Inrou bundle");
        let expected = write_gzip_ustar(
            Vec::new(),
            &[BundleArchiveFile::new(
                "app/server.mjs",
                0o755,
                source_payload,
            )],
        )
        .expect("encode expected canonical archive");
        let installed = fs::read(&output).expect("read installed bundle");

        assert_eq!(installed, expected);
        assert_eq!(first.source_file, source.to_string_lossy().into_owned());
        assert_eq!(
            first.source_size_bytes,
            u64::try_from(source_payload.len()).expect("source length")
        );
        assert_eq!(first.archive_member_path, "app/server.mjs");
        assert_eq!(first.archive_member_mode, 0o755);
        assert_eq!(first.bundle_file, output.to_string_lossy().into_owned());
        assert_eq!(
            first.bundle_size_bytes,
            u64::try_from(expected.len()).expect("archive length")
        );
        assert_eq!(first.bundle_hash, Hash::new(&expected));

        let second = BundlePackArgs {
            source,
            archive_path: "app/server.mjs".to_owned(),
            output: output.clone(),
            executable: true,
        }
        .run()
        .expect("replace bundle with identical canonical bytes");
        assert_eq!(second.bundle_hash, first.bundle_hash);
        assert_eq!(fs::read(&output).expect("read replaced bundle"), expected);
        assert!(
            fs::read_dir(output.parent().expect("output parent"))
                .expect("list output parent")
                .all(|entry| {
                    !entry
                        .expect("directory entry")
                        .file_name()
                        .to_string_lossy()
                        .starts_with(".inrou-bundle-pack-")
                }),
            "successful packing must not leave staging files"
        );
    }

    #[test]
    fn bundle_pack_preserves_existing_output_when_archive_member_is_invalid() {
        let dir = temp_dir("bundle_pack_invalid_member");
        let source = dir.join("server.mjs");
        let output = dir.join("service.tgz");
        fs::write(&source, b"source").expect("write source");
        fs::write(&output, b"previous").expect("write previous output");

        let error = BundlePackArgs {
            source,
            archive_path: "../escape".to_owned(),
            output: output.clone(),
            executable: false,
        }
        .run()
        .expect_err("parent-traversing archive path must fail");

        assert!(format!("{error:?}").contains("failed to encode canonical Inrou bundle member"));
        assert_eq!(
            fs::read(&output).expect("read preserved output"),
            b"previous"
        );
        assert!(
            fs::read_dir(&dir)
                .expect("list test directory")
                .all(|entry| {
                    !entry
                        .expect("directory entry")
                        .file_name()
                        .to_string_lossy()
                        .starts_with(".inrou-bundle-pack-")
                }),
            "failed packing must clean only its owned staging file"
        );
    }

    #[test]
    fn bundle_pack_rejects_source_as_output_without_changing_it() {
        let dir = temp_dir("bundle_pack_source_output_alias");
        let source = dir.join("server.mjs");
        fs::write(&source, b"source must survive").expect("write source");

        let error = BundlePackArgs {
            source: source.clone(),
            archive_path: "app/server.mjs".to_owned(),
            output: source.clone(),
            executable: true,
        }
        .run()
        .expect_err("source and output must not be the same path");

        assert!(format!("{error:?}").contains("must not replace its source file"));
        assert_eq!(
            fs::read(&source).expect("read preserved source"),
            b"source must survive"
        );
    }

    #[test]
    fn bundle_pack_non_executable_member_uses_canonical_0644_mode() {
        let dir = temp_dir("bundle_pack_non_executable");
        let source = dir.join("config.txt");
        let output = dir.join("config.tgz");
        fs::write(&source, b"configuration\n").expect("write source");

        let report = BundlePackArgs {
            source,
            archive_path: "app/config.txt".to_owned(),
            output: output.clone(),
            executable: false,
        }
        .run()
        .expect("pack non-executable member");
        let expected = write_gzip_ustar(
            Vec::new(),
            &[BundleArchiveFile::new(
                "app/config.txt",
                0o644,
                b"configuration\n",
            )],
        )
        .expect("encode expected non-executable archive");

        assert_eq!(report.archive_member_mode, 0o644);
        assert_eq!(fs::read(output).expect("read archive"), expected);
    }

    #[cfg(unix)]
    #[test]
    fn bundle_pack_rejects_symbolic_and_hard_link_sources() {
        use std::os::unix::fs::symlink;

        let dir = temp_dir("bundle_pack_indirect_source");
        let source = dir.join("server.mjs");
        let symbolic = dir.join("symbolic.mjs");
        let hard = dir.join("hard.mjs");
        fs::write(&source, b"source").expect("write source");
        symlink(&source, &symbolic).expect("create symbolic link");

        let symbolic_error = BundlePackArgs {
            source: symbolic,
            archive_path: "app/server.mjs".to_owned(),
            output: dir.join("symbolic.tgz"),
            executable: true,
        }
        .run()
        .expect_err("symbolic-link source must fail");
        assert!(format!("{symbolic_error:?}").contains("stable single-link identity"));

        fs::hard_link(&source, &hard).expect("create hard link");
        let hard_error = BundlePackArgs {
            source,
            archive_path: "app/server.mjs".to_owned(),
            output: dir.join("hard.tgz"),
            executable: true,
        }
        .run()
        .expect_err("hard-linked source must fail");
        assert!(format!("{hard_error:?}").contains("stable single-link identity"));
    }

    #[cfg(unix)]
    #[test]
    fn bundle_pack_replaces_output_symlink_without_touching_its_target() {
        use std::os::unix::fs::symlink;

        let dir = temp_dir("bundle_pack_output_symlink");
        let source = dir.join("server.mjs");
        let target = dir.join("target.tgz");
        let output = dir.join("service.tgz");
        fs::write(&source, b"service").expect("write source");
        fs::write(&target, b"target must survive").expect("write symlink target");
        symlink(&target, &output).expect("create output symlink");

        let report = BundlePackArgs {
            source,
            archive_path: "app/server.mjs".to_owned(),
            output: output.clone(),
            executable: true,
        }
        .run()
        .expect("replace output symlink");

        assert_eq!(
            fs::read(&target).expect("read untouched target"),
            b"target must survive"
        );
        assert!(
            fs::symlink_metadata(&output)
                .expect("inspect replaced output")
                .is_file()
        );
        let output_bytes = fs::read(&output).expect("read installed archive");
        assert_eq!(report.bundle_hash, Hash::new(&output_bytes));
    }

    #[test]
    fn bundle_pack_archive_size_limit_accepts_boundary_and_rejects_overflow() {
        ensure_bundle_pack_archive_size_within_limit(INROU_BUNDLE_PACK_MAX_ARCHIVE_BYTES)
            .expect("archive size at limit");
        let error =
            ensure_bundle_pack_archive_size_within_limit(INROU_BUNDLE_PACK_MAX_ARCHIVE_BYTES + 1)
                .expect_err("archive size above limit must fail");
        assert!(format!("{error:?}").contains("exceeds the"));
    }

    #[test]
    fn bundle_pack_archive_writer_stops_before_emitting_bytes_over_its_limit() {
        let dir = temp_dir("bundle_pack_archive_writer_limit");
        let path = dir.join("staged.tgz");
        let mut file = fs::File::create(&path).expect("create staged archive");
        {
            let mut writer = BundlePackArchiveWriter::new(&mut file, 4);
            writer.write_all(b"four").expect("write exact boundary");
            let error = writer
                .write_all(b"overflow")
                .expect_err("write beyond archive boundary must fail");
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
            assert_eq!(writer.written_bytes(), 4);
        }
        assert_eq!(fs::metadata(path).expect("inspect staged archive").len(), 4);
    }

    #[cfg(windows)]
    #[test]
    fn windows_bundle_pack_snapshots_handles_and_atomically_replaces_existing_output() {
        let dir = temp_dir("bundle_pack_windows_replace");
        let staged = dir.join("staged.tgz");
        let output = dir.join("output.tgz");
        fs::write(&staged, b"new archive").expect("write staged archive");
        fs::write(&output, b"old archive").expect("write old archive");

        let staged_handle = open_direct_bundle_pack_file(&staged).expect("open staged archive");
        let staged_snapshot =
            snapshot_bundle_pack_handle(&staged_handle).expect("snapshot staged archive");
        assert!(staged_snapshot.is_regular_single_file());
        assert_eq!(
            staged_snapshot.size(),
            u64::try_from(b"new archive".len()).expect("test payload length")
        );

        atomic_replace_bundle_pack_file(&staged, &output)
            .expect("atomically replace existing output");
        let output_handle = open_direct_bundle_pack_file(&output).expect("open replaced output");
        let output_snapshot =
            snapshot_bundle_pack_handle(&output_handle).expect("snapshot replaced output");
        assert!(staged_snapshot.same_identity(output_snapshot));
        assert_eq!(
            fs::read(output).expect("read replaced output"),
            b"new archive"
        );
    }

    #[test]
    fn generated_http_service_build_uses_offline_canonical_bundle_packer() {
        let script = http_service_build_sh("service.tgz");

        assert!(script.contains("IROHA_CARGO=(cargo)"));
        assert!(script.contains("IROHA_BIN"));
        assert!(script.contains("IROHA_MANIFEST_PATH"));
        assert!(script.contains("\"${IROHA_CMD[@]}\" soracloud service bundle-pack"));
        assert!(script.contains("--source \"$SCRIPT_DIR/app/server.mjs\""));
        assert!(script.contains("--archive-path \"app/server.mjs\""));
        assert!(script.contains("--output \"$BUNDLE_PATH\""));
        assert!(script.contains("--executable"));
        assert!(!script.contains("tar -czf"));
        assert!(!script.contains("STAGING_DIR"));
        assert!(!script.contains("rm -rf"));
    }

    #[test]
    fn bundle_pack_parses_as_offline_service_command() {
        use clap::Parser as _;

        #[derive(clap::Parser)]
        struct ServiceParser {
            #[command(subcommand)]
            command: ServiceCommand,
        }

        let parsed = ServiceParser::try_parse_from([
            "service",
            "bundle-pack",
            "--source",
            "server.mjs",
            "--archive-path",
            "app/server.mjs",
            "--output",
            "service.tgz",
            "--executable",
        ])
        .expect("parse bundle-pack command");
        let ServiceCommand::BundlePack(args) = &parsed.command else {
            panic!("expected bundle-pack service command");
        };
        assert_eq!(args.source, PathBuf::from("server.mjs"));
        assert_eq!(args.archive_path, "app/server.mjs");
        assert_eq!(args.output, PathBuf::from("service.tgz"));
        assert!(args.executable);
        assert!(parsed.command.allows_fallback_config());
    }

    #[test]
    fn positive_quantity_parser_accepts_exact_sub_nano_and_wide_values() {
        for canonical in [
            "0.0000000000000000000000000001",
            "340282366920938463463374607431768211456.0000000001",
        ] {
            let quantity = parse_positive_quantity(canonical).expect("canonical quantity");
            assert_eq!(quantity.to_string(), canonical);
        }
    }

    #[test]
    fn positive_quantity_parser_rejects_zero_and_noncanonical_values() {
        for invalid in [
            "",
            " 1",
            "1 ",
            "+1",
            "01",
            "1.0",
            ".5",
            "1.",
            "-1",
            "0",
            "0.00000000000000000000000000001",
        ] {
            assert!(
                parse_positive_quantity(invalid).is_err(),
                "invalid quantity must be rejected: {invalid:?}"
            );
        }
    }

    #[test]
    fn generated_kotodama_contract_fixtures_compile_with_canonical_v1_surface() {
        for (name, source) in [
            ("single-api", single_api_contract_ko("travel_ops")),
            ("hayahi-app", hayahi_app_contract_ko("hayahi_api")),
            ("split-app-vault", split_app_vault_contract_ko("travel_ops")),
        ] {
            ivm::KotodamaCompiler::new()
                .compile_source_with_manifest(&source)
                .unwrap_or_else(|error| panic!("{name} Kotodama fixture must compile: {error:?}"));
        }
    }

    #[test]
    fn soracloud_temp_dir_reports_suffix_rng_failure() {
        let mut rng = FailingSoracloudSignatureNonceRng;

        let error = match SoracloudTempDir::new_with_rng("iroha-soracloud-temp", &mut rng) {
            Ok(tempdir) => panic!(
                "temporary directory suffix RNG unexpectedly succeeded at `{}`",
                tempdir.path().display()
            ),
            Err(error) => error,
        };
        let message = format!("{error:?}");

        assert!(message.contains("Soracloud temporary directory suffix OS RNG failed"));
        assert!(message.contains("failing Soracloud signature nonce RNG"));
    }

    fn assert_manifest_pair_service_plan(output: &norito::json::Value) {
        assert_eq!(
            output
                .get("service_plan")
                .and_then(norito::json::Value::as_object)
                .and_then(|plan| plan.get("route_path_prefix"))
                .and_then(norito::json::Value::as_str),
            Some("/api/v1")
        );
        assert!(
            output
                .get("service_plan")
                .and_then(norito::json::Value::as_object)
                .and_then(|plan| plan.get("workspace_scripts"))
                .and_then(norito::json::Value::as_object)
                .and_then(|scripts| scripts.get("local_dev"))
                .and_then(norito::json::Value::as_str)
                .is_some_and(|path| path.ends_with("dev.sh"))
        );
    }

    fn fixture_container() -> SoraContainerManifestV1 {
        load_json(&workspace_fixture(DEFAULT_CONTAINER_MANIFEST)).expect("container fixture")
    }

    fn fixture_service() -> SoraServiceManifestV1 {
        load_json(&workspace_fixture(DEFAULT_SERVICE_MANIFEST)).expect("service fixture")
    }

    fn fixture_agent_apartment() -> AgentApartmentManifestV1 {
        load_json(&workspace_fixture(DEFAULT_AGENT_APARTMENT_MANIFEST))
            .expect("agent apartment fixture")
    }

    fn soracloud_fixture_key_pair(seed: u8) -> KeyPair {
        KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
            .expect("fixture seed must derive a valid Soracloud keypair")
    }

    fn assert_signed_mutation_omits_inline_signing_material<T: JsonSerialize + ?Sized>(
        request: &T,
    ) {
        let value = json::to_value(request).expect("serialize signed Soracloud mutation request");
        let object = value
            .as_object()
            .expect("signed Soracloud mutation request must be a JSON object");
        assert!(
            !object.contains_key("authority"),
            "signed mutation request must not serialize inline authority"
        );
        assert!(
            !object.contains_key("private_key"),
            "signed mutation request must not serialize inline private key"
        );
    }

    #[test]
    fn signed_soracloud_mutation_requests_omit_inline_signing_material() {
        let key_pair = soracloud_fixture_key_pair(0x12);
        let authority = AccountId::new(key_pair.public_key().clone());

        let config_set = signed_service_config_set_request(
            "web_portal",
            "feature_flags",
            norito::json!({ "enabled": true }),
            &authority,
            &key_pair,
        )
        .expect("signed service config set request");
        assert_signed_mutation_omits_inline_signing_material(&config_set);

        let config_delete = signed_service_config_delete_request(
            "web_portal",
            "feature_flags",
            &authority,
            &key_pair,
        )
        .expect("signed service config delete request");
        assert_signed_mutation_omits_inline_signing_material(&config_delete);

        let secret = SecretEnvelopeV1 {
            schema_version: SECRET_ENVELOPE_VERSION_V1,
            encryption: SecretEnvelopeEncryptionV1::ClientCiphertext,
            key_id: "test-kms-key".to_owned(),
            key_version: NonZeroU32::new(1).expect("non-zero key version"),
            nonce: vec![0x01; 12],
            ciphertext: vec![0x02; 32],
            commitment: Hash::new(b"test ciphertext"),
            aad_digest: None,
        };
        let secret_set = signed_service_secret_set_request(
            "web_portal",
            "api_token",
            secret,
            &authority,
            &key_pair,
        )
        .expect("signed service secret set request");
        assert_signed_mutation_omits_inline_signing_material(&secret_set);

        let secret_delete =
            signed_service_secret_delete_request("web_portal", "api_token", &authority, &key_pair)
                .expect("signed service secret delete request");
        assert_signed_mutation_omits_inline_signing_material(&secret_delete);

        let app_infra = signed_app_infra_request(
            MutationMode::Deploy,
            SoraAppInfraManifestV1 {
                schema_version: SORA_APP_INFRA_MANIFEST_VERSION_V1,
                app_name: "web_portal".parse().expect("valid app name"),
                app_version: "1.0.0".to_owned(),
                public_url: "https://web-portal.example".to_owned(),
                static_site: None,
                services: Vec::new(),
            },
            Vec::new(),
            &key_pair,
        )
        .expect("signed app infra request");
        assert_signed_mutation_omits_inline_signing_material(&app_infra);

        let heartbeat = signed_model_host_heartbeat_request(1, &authority, &key_pair)
            .expect("signed model host heartbeat request");
        assert_signed_mutation_omits_inline_signing_material(&heartbeat);

        let withdraw = signed_model_host_withdraw_request(&authority, &key_pair)
            .expect("signed model host withdraw request");
        assert_signed_mutation_omits_inline_signing_material(&withdraw);
    }

    #[test]
    fn soracloud_fixture_key_pair_uses_checked_seed_derivation() {
        assert_eq!(
            soracloud_fixture_key_pair(0x11).algorithm(),
            Algorithm::Ed25519
        );
        assert!(
            KeyPair::try_from_seed(vec![0; 32], Algorithm::Ed25519).is_err(),
            "checked Ed25519 seed derivation must reject weak all-zero fixture seeds"
        );
    }

    fn hf_shared_lease_asset_definition() -> AssetDefinitionId {
        AssetDefinitionId::derive_from_components(
            iroha_data_model::domain::DomainId::try_new("wonderland", "universal").expect("domain"),
            "lease".parse().expect("name"),
        )
    }

    fn sample_uploaded_model_encryption_recipient() -> SoraUploadedModelEncryptionRecipientV1 {
        let public_key_bytes = vec![7_u8; 32];
        SoraUploadedModelEncryptionRecipientV1 {
            schema_version: SORA_UPLOADED_MODEL_ENCRYPTION_RECIPIENT_VERSION_V1,
            key_id: "soracloud-upload-x25519:test".to_owned(),
            key_version: NonZeroU32::new(1).expect("non-zero key version"),
            kem: SoraUploadedModelKeyEncapsulationV1::X25519HkdfSha256,
            aead: SoraUploadedModelKeyWrapAeadV1::Aes256Gcm,
            public_key_bytes: public_key_bytes.clone(),
            public_key_fingerprint: Hash::new(public_key_bytes),
        }
    }

    fn sample_uploaded_model_wrapped_key() -> SoraUploadedModelWrappedKeyV1 {
        let wrapped_key_ciphertext = vec![8_u8; 48];
        SoraUploadedModelWrappedKeyV1 {
            schema_version: SORA_UPLOADED_MODEL_WRAPPED_KEY_VERSION_V1,
            recipient_key_id: "soracloud-upload-x25519:test".to_owned(),
            recipient_key_version: NonZeroU32::new(1).expect("non-zero key version"),
            kem: SoraUploadedModelKeyEncapsulationV1::X25519HkdfSha256,
            aead: SoraUploadedModelKeyWrapAeadV1::Aes256Gcm,
            ephemeral_public_key: vec![9_u8; 32],
            nonce: vec![5_u8; 12],
            ciphertext_hash: Hash::new(wrapped_key_ciphertext.as_slice()),
            wrapped_key_ciphertext,
            aad_digest: Hash::new([0xAA_u8]),
        }
    }

    fn sample_uploaded_model_bundle() -> SoraUploadedModelBundleV1 {
        SoraUploadedModelBundleV1 {
            schema_version: SORA_UPLOADED_MODEL_BUNDLE_VERSION_V1,
            service_name: "private_models".parse().expect("service name"),
            model_id: "upload-1".to_owned(),
            weight_version: "1.0.0".to_owned(),
            family: "hf-transformers".to_owned(),
            modalities: vec!["text".to_owned()],
            plaintext_root: Hash::new(b"plaintext-root"),
            runtime_format: SoraUploadedModelRuntimeFormatV1::HuggingFaceSafetensors,
            bundle_root: Hash::new(b"bundle-root"),
            sorafs_manifest_digest: iroha::data_model::sorafs::pin_registry::ManifestDigest::new(
                [0xA5; 32],
            ),
            chunk_count: 1,
            plaintext_bytes: 48,
            ciphertext_bytes: 64,
            chunk_manifest_root: Hash::new(b"sorafs-chunk-manifest"),
            upload_recipient: sample_uploaded_model_encryption_recipient(),
            wrapped_bundle_key: sample_uploaded_model_wrapped_key(),
            pricing_policy: Default::default(),
            decryption_policy_ref: "policy://release/default".to_owned(),
        }
    }

    fn sample_uploaded_model_finalize_payload() -> UploadedModelFinalizePayload {
        let bundle = sample_uploaded_model_bundle();
        UploadedModelFinalizePayload {
            service_name: bundle.service_name.to_string(),
            model_name: "vision-model".to_owned(),
            model_id: bundle.model_id,
            artifact_id: "artifact-1".to_owned(),
            weight_version: bundle.weight_version,
            bundle_root: bundle.bundle_root,
            weight_artifact_hash: Hash::new(b"artifact-hash"),
            dataset_ref: "dataset://synthetic/v1".to_owned(),
            training_config_hash: Hash::new(b"train-config"),
            reproducibility_hash: Hash::new(b"repro"),
            provenance_attestation_hash: Hash::new(b"attestation"),
        }
    }

    fn uploaded_model_register_validation_error(
        bundle: SoraUploadedModelBundleV1,
        finalize: UploadedModelFinalizePayload,
    ) -> String {
        let key_pair = soracloud_fixture_key_pair(0x12);
        let authority = AccountId::new(key_pair.public_key().clone());
        signed_uploaded_model_register_request(bundle, finalize, &authority, &key_pair)
            .expect_err("uploaded-model register request must be rejected")
            .to_string()
    }

    #[test]
    fn decode_soracloud_tx_instructions_accepts_framed_payloads() {
        use iroha::data_model::{
            domain::Domain,
            isi::{Instruction, Register, frame_instruction_payload},
        };

        let instruction = InstructionBox::from(Register::domain(Domain::new(
            iroha_data_model::domain::DomainId::try_new("wonderland", "universal")
                .expect("domain id"),
        )));
        let wire_id = Instruction::id(&*instruction);
        let payload = Instruction::dyn_encode(&*instruction);
        let framed =
            frame_instruction_payload(wire_id, &payload).expect("frame soracloud instruction");
        let response = json::from_str(&format!(
            r#"{{"tx_instructions":[{{"wire_id":"{wire_id}","payload_hex":"{}"}}]}}"#,
            hex::encode(framed)
        ))
        .expect("build draft response");

        let decoded =
            decode_soracloud_tx_instructions(&response).expect("decode framed instructions");
        let decoded_instruction = decoded.first().expect("single instruction");

        assert_eq!(decoded.len(), 1);
        assert_eq!(Instruction::id(&**decoded_instruction), wire_id);
        assert_eq!(
            norito::to_bytes(decoded_instruction).expect("encode decoded"),
            norito::to_bytes(&instruction).expect("encode expected"),
        );
    }

    #[test]
    fn decode_soracloud_tx_instructions_rejects_raw_wire_payloads() {
        let wire_id = "soracloud::UpgradeSoracloudService";
        let framed = norito::core::frame_bare_with_header_flags::<
            iroha::data_model::isi::soracloud::UpgradeSoracloudService,
        >(&[1_u8, 2, 3], norito::core::default_encode_flags())
        .expect("frame opaque payload");
        let response = json::from_str(&format!(
            r#"{{"tx_instructions":[{{"wire_id":"{wire_id}","payload_hex":"{}"}}]}}"#,
            hex::encode(&framed)
        ))
        .expect("build draft response");

        let error = decode_soracloud_tx_instructions(&response).expect_err("raw draft rejected");

        assert!(
            error
                .to_string()
                .contains("failed to decode Soracloud instruction skeleton")
        );
    }

    #[test]
    fn publish_app_static_site_queues_finalized_registry_ingest_and_keeps_cid_gateway_url() {
        let dir = temp_dir("publish_static_site_already_stored");
        let dist_dir = dir.join("frontend/dist");
        fs::create_dir_all(&dist_dir).expect("create dist dir");
        fs::write(
            dist_dir.join("index.html"),
            "<!doctype html><title>Travel Ops</title>",
        )
        .expect("write index");

        let manifest = SoracloudAppManifestV1 {
            schema_version: SORACLOUD_APP_MANIFEST_VERSION_V1,
            app_name: "travel_ops".to_owned(),
            app_version: Some("1.0.0".to_owned()),
            public_url: "https://travel-ops.sora".to_owned(),
            static_site: Some(SoracloudAppStaticSiteV1 {
                dist_dir: "frontend/dist".to_owned(),
                mount_path: "/".to_owned(),
                publish_mode: APP_STATIC_SITE_PUBLISH_MODE_CID_ONLY.to_owned(),
                api_base_path: Some("/api".to_owned()),
                publish_label: None,
            }),
            services: Vec::new(),
        };
        let static_site = manifest
            .static_site
            .as_ref()
            .expect("static site should exist");

        let server = MockHttpServer::start(BTreeMap::from([(
            "/v1/sorafs/pin/register".to_owned(),
            MockHttpResponse {
                content_type: "application/json",
                body: json::to_vec(&norito::json!({ "ok": true }))
                    .expect("encode pin register response"),
            },
        )]));

        let key_pair = soracloud_fixture_key_pair(0x13);
        let authority = AccountId::new(key_pair.public_key().clone());
        install_mock_submission_config(&authority, &key_pair);
        let publication = publish_app_static_site(
            &manifest,
            &dir,
            static_site,
            &server.base_url,
            &authority,
            &key_pair,
            5,
        )
        .expect("publish should register finalized provider ingest");

        assert_eq!(publication.hostname, "travel-ops.sora");
        assert_eq!(publication.public_url, "https://travel-ops.sora/");
        assert!(publication.content_cid.starts_with('b'));
        assert_eq!(
            publication.cid_gateway_url,
            format!(
                "https://travel-ops.sora/sorafs/cid/{}",
                publication.content_cid
            )
        );
        assert_eq!(publication.manifest_id_hex, None);

        let register_request = server
            .requests()
            .into_iter()
            .find(|request| request.method == "POST" && request.path == "/v1/sorafs/pin/register")
            .expect("captured pin registration");
        let registration = mock_sorafs_pin_registration(&register_request)
            .expect("decode native pin registration transaction");
        let published_manifest =
            sorafs_manifest::decode_manifest_v1_canonical(&registration.manifest_payload)
                .expect("decode registered manifest");

        let descriptor = chunker_registry::default_descriptor();
        let (plan, payload) =
            CarBuildPlan::from_directory_with_profile(&dist_dir, descriptor.profile)
                .expect("rebuild published static-site plan");
        let mut car_bytes = Vec::new();
        let car_stats = CarWriter::new(&plan, &payload)
            .expect("prepare published static-site CAR")
            .write_to(&mut car_bytes)
            .expect("write published static-site CAR");
        let archive_digest = *blake3::hash(&car_bytes).as_bytes();

        assert_eq!(
            published_manifest.car_digest, archive_digest,
            "published manifest must bind every byte of the canonical CARv2 archive"
        );
        assert_eq!(
            published_manifest.car_digest,
            *car_stats.car_archive_digest.as_bytes()
        );
        assert_ne!(
            published_manifest.car_digest,
            *car_stats.car_payload_digest.as_bytes(),
            "CARv1 payload-section digest must not be published as ManifestV1.car_digest"
        );
    }

    fn write_test_inrou_guest_images(inrou_dir: &Path, label: &str) {
        for isa in ["x86_64", "aarch64"] {
            let isa_dir = inrou_dir.join(isa);
            fs::create_dir_all(&isa_dir).expect("create test inrou isa dir");
            fs::write(
                isa_dir.join("vmlinux"),
                format!("{label}-{isa}-kernel").as_bytes(),
            )
            .expect("write test inrou kernel");
            fs::write(
                isa_dir.join("rootfs.ext4"),
                format!("{label}-{isa}-rootfs").as_bytes(),
            )
            .expect("write test inrou rootfs");
        }
    }

    #[derive(Clone)]
    struct MockHttpResponse {
        content_type: &'static str,
        body: Vec<u8>,
    }

    #[derive(Clone, Debug)]
    struct CapturedHttpRequest {
        method: String,
        path: String,
        body: Vec<u8>,
    }

    #[derive(Clone, Debug)]
    struct MockSorafsPinRegistration {
        manifest_payload: Vec<u8>,
        manifest_digest_hex: String,
        tx_hash_hex: String,
    }

    struct MockHttpServer {
        base_url: String,
        address: String,
        stop: Arc<AtomicBool>,
        requests: Arc<Mutex<Vec<CapturedHttpRequest>>>,
        handle: Option<thread::JoinHandle<()>>,
    }

    impl MockHttpServer {
        fn start(routes: BTreeMap<String, MockHttpResponse>) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock HTTP server");
            listener
                .set_nonblocking(true)
                .expect("set mock listener nonblocking");
            let address = listener
                .local_addr()
                .expect("mock listener address")
                .to_string();
            let base_url = format!("http://{address}");
            let stop = Arc::new(AtomicBool::new(false));
            let requests = Arc::new(Mutex::new(Vec::new()));
            let stop_flag = Arc::clone(&stop);
            let captured_requests = Arc::clone(&requests);
            let handle = thread::spawn(move || {
                let mut registered_pin_manifests = BTreeSet::<String>::new();
                while !stop_flag.load(Ordering::SeqCst) {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                            let request = read_mock_http_request(&mut stream);
                            if request.path.is_empty() {
                                continue;
                            }
                            let path = request.path.clone();
                            let fee_quote_response = mock_fee_quote_response(&request);
                            let pin_registration = mock_sorafs_pin_registration(&request);
                            let is_pin_registration = request.method == "POST"
                                && request.path == "/v1/sorafs/pin/register";
                            captured_requests
                                .lock()
                                .expect("lock captured requests")
                                .push(request);
                            let configured_response = routes.get(&path).cloned();
                            let pin_registration_response = configured_response
                                .as_ref()
                                .filter(|_| is_pin_registration)
                                .and_then(|_| pin_registration.as_ref())
                                .map(mock_sorafs_pin_registration_response);
                            let pin_registry_response = if configured_response.is_none()
                                && fee_quote_response.is_none()
                                && pin_registration_response.is_none()
                            {
                                mock_sorafs_pin_registry_response(&path, &registered_pin_manifests)
                            } else {
                                None
                            };
                            let (response, status) =
                                if let Some(response) = pin_registration_response {
                                    (response, "202 Accepted")
                                } else if configured_response.is_some()
                                    && is_pin_registration
                                    && pin_registration.is_none()
                                {
                                    (
                                        MockHttpResponse {
                                            content_type: "text/plain",
                                            body: b"invalid pin registration transaction".to_vec(),
                                        },
                                        "400 Bad Request",
                                    )
                                } else if let Some(response) = configured_response {
                                    (response, "200 OK")
                                } else if let Some(response) = fee_quote_response {
                                    (response, "200 OK")
                                } else if let Some(response) = pin_registry_response {
                                    (response, "200 OK")
                                } else {
                                    (
                                        MockHttpResponse {
                                            content_type: "text/plain",
                                            body: b"not found".to_vec(),
                                        },
                                        "404 Not Found",
                                    )
                                };
                            if status == "202 Accepted" {
                                registered_pin_manifests.insert(
                                    pin_registration
                                        .expect("accepted pin registration was decoded")
                                        .manifest_digest_hex,
                                );
                            }
                            if let Err(error) = write!(
                                stream,
                                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nContent-Type: {}\r\nConnection: close\r\n\r\n",
                                response.body.len(),
                                response.content_type
                            ) {
                                if mock_http_connection_closed(&error) {
                                    continue;
                                }
                                panic!("write mock HTTP headers failed: {error}");
                            }
                            if let Err(error) = stream.write_all(&response.body) {
                                if mock_http_connection_closed(&error) {
                                    continue;
                                }
                                panic!("write mock HTTP body failed: {error}");
                            }
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(10));
                        }
                        Err(error) => panic!("mock HTTP server accept failed: {error}"),
                    }
                }
            });
            Self {
                base_url,
                address,
                stop,
                requests,
                handle: Some(handle),
            }
        }

        fn requests(&self) -> Vec<CapturedHttpRequest> {
            self.requests
                .lock()
                .expect("lock captured requests")
                .clone()
        }
    }

    fn mock_fee_quote_response(request: &CapturedHttpRequest) -> Option<MockHttpResponse> {
        if request.method != "POST" || request.path != iroha_torii_shared::uri::FEES_QUOTE {
            return None;
        }
        let request: FeeQuoteRequest = json::from_slice(&request.body).ok()?;
        let (debit_source, program_revision) = match request.payload.fee_payment.sponsor_program() {
            Some((program_id, revision)) => (
                FeeDebitSource::SponsorProgram(program_id.clone()),
                Some(revision),
            ),
            None => (
                FeeDebitSource::Account(request.payload.authority.clone()),
                None,
            ),
        };
        let response = FeeQuoteResponse {
            intent: request.payload.fee_payment.clone(),
            observation: FeeQuoteObservation {
                ledger_time_ms: 1,
                next_block_height: 1,
                route_dataspace_id: DataSpaceId::UNIVERSAL,
            },
            components: Vec::new(),
            capacities: Vec::new(),
            decision: FeeQuoteDecision::Accepted {
                debit_source,
                program_revision,
            },
        };
        Some(MockHttpResponse {
            content_type: "application/json",
            body: json::to_vec(&response).ok()?,
        })
    }

    fn mock_sorafs_pin_registration(
        request: &CapturedHttpRequest,
    ) -> Option<MockSorafsPinRegistration> {
        if request.method != "POST" || request.path != "/v1/sorafs/pin/register" {
            return None;
        }
        let transaction = SignedTransaction::decode_all_versioned(&request.body).ok()?;
        transaction.verify_signature().ok()?;
        let Executable::Instructions(instructions) = transaction.instructions() else {
            return None;
        };
        let [instruction] = instructions.as_ref() else {
            return None;
        };
        let registration = instruction
            .as_any()
            .downcast_ref::<iroha::data_model::isi::sorafs::RegisterPinManifest>()?;
        let manifest =
            sorafs_manifest::decode_manifest_v1_canonical(&registration.manifest_payload).ok()?;
        let digest = manifest.digest().ok()?;
        Some(MockSorafsPinRegistration {
            manifest_payload: registration.manifest_payload.clone(),
            manifest_digest_hex: hex::encode(digest.as_bytes()),
            tx_hash_hex: hex::encode(transaction.hash().as_ref()),
        })
    }

    fn mock_sorafs_pin_registration_response(
        registration: &MockSorafsPinRegistration,
    ) -> MockHttpResponse {
        MockHttpResponse {
            content_type: "application/json",
            body: json::to_vec(&norito::json!({
                "status": "submitted",
                "tx_hash_hex": (registration.tx_hash_hex.clone()),
                "manifest_digest_hex": (registration.manifest_digest_hex.clone()),
            }))
            .expect("encode mock SoraFS pin registration response"),
        }
    }

    fn mock_sorafs_pin_registry_response(
        path: &str,
        registered_pin_manifests: &BTreeSet<String>,
    ) -> Option<MockHttpResponse> {
        let digest = mock_sorafs_pin_registry_path_is_registered(path, registered_pin_manifests)?;
        Some(MockHttpResponse {
            content_type: "application/json",
            body: json::to_vec(&norito::json!({ "manifest_digest_hex": digest }))
                .expect("encode mock SoraFS pin registry response"),
        })
    }

    fn mock_sorafs_pin_registry_path_is_registered<'a>(
        path: &'a str,
        registered_pin_manifests: &'a BTreeSet<String>,
    ) -> Option<&'a str> {
        let digest = path.strip_prefix("/v1/sorafs/pin/")?;
        if digest.contains('/') || digest.contains('?') {
            return None;
        }
        registered_pin_manifests
            .get(&digest.to_ascii_lowercase())
            .map(String::as_str)
    }

    #[test]
    fn mock_http_server_quotes_the_exact_requested_fee_intent() {
        let server = MockHttpServer::start(BTreeMap::new());
        let key_pair = soracloud_fixture_key_pair(0x49);
        let authority = AccountId::new(key_pair.public_key().clone());
        let mut config = crate::fallback_config();
        config.account = authority.clone();
        config.key_pair = key_pair;
        config.torii_api_url = server.base_url.parse().expect("mock Torii URL");
        let client = Client::new(config);
        let requested_intent = FeePaymentIntent::authority(Vec::new(), None);
        let payload = client
            .try_build_transaction_payload(
                Vec::<InstructionBox>::new(),
                requested_intent.clone(),
                Metadata::default(),
            )
            .expect("build exact unsigned fee quote payload");

        let quote = client.quote_fees(&payload).expect("quote mock fees");

        assert_eq!(quote.intent, requested_intent);
        assert_eq!(quote.observation.route_dataspace_id, DataSpaceId::UNIVERSAL);
        assert!(matches!(
            quote.decision,
            FeeQuoteDecision::Accepted {
                debit_source: FeeDebitSource::Account(ref quoted_authority),
                program_revision: None,
            } if quoted_authority == &authority
        ));
        assert!(server.requests().iter().any(|request| {
            request.method == "POST" && request.path == iroha_torii_shared::uri::FEES_QUOTE
        }));
    }

    #[test]
    fn mock_http_server_helpers_track_sorafs_pin_registration_digest() {
        let manifest = ManifestBuilder::new()
            .root_cid(sorafs_manifest::canonical_manifest_root_cid([0xA1; 32]))
            .dag_codec(DagCodecId(0x71))
            .chunking_profile(ChunkingProfileV1::from_descriptor(
                chunker_registry::default_descriptor(),
            ))
            .chunk_digest_sha3_256([0xB2; 32])
            .por_root([0xC3; 32])
            .content_length(1)
            .car_digest([0xD4; 32])
            .car_size(1)
            .pin_policy(PinPolicy::default())
            .build()
            .expect("build mock pin registration manifest");
        let manifest_bytes = manifest.encode().expect("encode mock pin manifest");
        let digest = hex::encode(
            manifest
                .digest()
                .expect("digest mock pin manifest")
                .as_bytes(),
        );
        let key_pair = soracloud_fixture_key_pair(0x4A);
        let authority = AccountId::new(key_pair.public_key().clone());
        let mut config = crate::fallback_config();
        config.account = authority;
        config.key_pair = key_pair;
        let client = Client::new(config);
        let transaction = client
            .try_build_transaction_from_items(
                [iroha::data_model::isi::sorafs::RegisterPinManifest::new(
                    manifest_bytes.clone(),
                    None,
                    None,
                )],
                FeePaymentIntent::authority(Vec::new(), None),
                Metadata::default(),
            )
            .expect("build mock native pin registration transaction");
        let request = CapturedHttpRequest {
            method: "POST".to_owned(),
            path: "/v1/sorafs/pin/register".to_owned(),
            body: transaction.encode_versioned(),
        };

        let registration =
            mock_sorafs_pin_registration(&request).expect("decode mock registration transaction");
        assert_eq!(registration.manifest_payload, manifest_bytes);
        assert_eq!(registration.manifest_digest_hex, digest);
        assert_eq!(
            registration.tx_hash_hex,
            hex::encode(transaction.hash().as_ref())
        );

        let mut registered_pin_manifests = BTreeSet::new();
        let path = format!("/v1/sorafs/pin/{digest}");
        assert!(
            mock_sorafs_pin_registry_response(&path, &registered_pin_manifests).is_none(),
            "unregistered mock pin records should return 404"
        );

        registered_pin_manifests.insert(digest.clone());
        assert_eq!(
            mock_sorafs_pin_registry_path_is_registered(&path, &registered_pin_manifests),
            Some(digest.as_str())
        );
        assert!(
            mock_sorafs_pin_registry_response(&path, &registered_pin_manifests).is_some(),
            "registered mock pin records should be visible to polling GETs"
        );
    }

    impl Drop for MockHttpServer {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            let _ = TcpStream::connect(&self.address);
            if let Some(handle) = self.handle.take() {
                handle.join().expect("join mock HTTP server");
            }
        }
    }

    fn mock_http_connection_closed(error: &std::io::Error) -> bool {
        matches!(
            error.kind(),
            std::io::ErrorKind::BrokenPipe
                | std::io::ErrorKind::ConnectionAborted
                | std::io::ErrorKind::ConnectionReset
                | std::io::ErrorKind::NotConnected
                | std::io::ErrorKind::UnexpectedEof
        )
    }

    fn read_mock_http_request(stream: &mut TcpStream) -> CapturedHttpRequest {
        const READ_IDLE_TIMEOUT: Duration = Duration::from_secs(2);
        let mut request = Vec::new();
        let mut buffer = [0_u8; 1024];
        let mut header_end = None;
        let mut header_deadline = Instant::now() + READ_IDLE_TIMEOUT;
        loop {
            match std::io::Read::read(stream, &mut buffer) {
                Ok(0) => break,
                Ok(read) => {
                    request.extend_from_slice(&buffer[..read]);
                    header_deadline = Instant::now() + READ_IDLE_TIMEOUT;
                    if let Some(end) = request.windows(4).position(|window| window == b"\r\n\r\n") {
                        header_end = Some(end + 4);
                        break;
                    }
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    if Instant::now() >= header_deadline {
                        break;
                    }
                    thread::sleep(Duration::from_millis(10));
                    continue;
                }
                Err(error) if mock_http_connection_closed(&error) => {
                    break;
                }
                Err(error) if mock_http_connection_closed(&error) => {
                    break;
                }
                Err(error) => panic!("read mock HTTP request failed: {error}"),
            }
        }

        let header_end = header_end.unwrap_or(request.len());
        let header_text = String::from_utf8_lossy(&request[..header_end]);
        let mut lines = header_text.lines();
        let request_line = lines.next().unwrap_or_default();
        let mut request_parts = request_line.split_whitespace();
        let method = request_parts.next().unwrap_or_default().to_owned();
        let path = request_parts.next().unwrap_or_default().to_owned();
        let mut headers = BTreeMap::new();
        for line in lines {
            let line = line.trim_end_matches('\r');
            if line.is_empty() {
                continue;
            }
            if let Some((name, value)) = line.split_once(':') {
                headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
            }
        }

        let content_length = headers
            .get("content-length")
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(0);
        let mut body = request[header_end..].to_vec();
        let mut body_deadline = Instant::now() + READ_IDLE_TIMEOUT;
        while body.len() < content_length {
            match std::io::Read::read(stream, &mut buffer) {
                Ok(0) => break,
                Ok(read) => {
                    body.extend_from_slice(&buffer[..read]);
                    body_deadline = Instant::now() + READ_IDLE_TIMEOUT;
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    if Instant::now() >= body_deadline {
                        break;
                    }
                    thread::sleep(Duration::from_millis(10));
                    continue;
                }
                Err(error) if mock_http_connection_closed(&error) => {
                    break;
                }
                Err(error) => panic!("read mock HTTP request body failed: {error}"),
            }
        }
        body.truncate(content_length);

        CapturedHttpRequest { method, path, body }
    }

    fn node_available() -> bool {
        match Command::new("node").arg("--version").output() {
            Ok(output) => output.status.success(),
            Err(_) => false,
        }
    }

    fn bash_available() -> bool {
        match Command::new("bash").arg("--version").output() {
            Ok(output) => output.status.success(),
            Err(_) => false,
        }
    }

    fn js_string_literal(path: &Path) -> String {
        format!("{:?}", path.to_string_lossy())
    }

    fn run_bash_syntax_check(script_path: &Path) {
        let output = Command::new("bash")
            .arg("-n")
            .arg(script_path)
            .output()
            .expect("run bash syntax check");
        assert!(
            output.status.success(),
            "bash syntax check failed: {}\nstdout:\n{}\nstderr:\n{}",
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    static NODE_HARNESS_LOCK: Mutex<()> = Mutex::new(());

    fn run_node_harness(script_path: &Path) {
        let _guard = NODE_HARNESS_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let output = Command::new("node")
            .arg(script_path)
            .output()
            .expect("run node harness");
        assert!(
            output.status.success(),
            "node harness failed: {}\nstdout:\n{}\nstderr:\n{}",
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn assert_generated_pii_app_startup_import_fails(
        dir_name: &str,
        harness_name: &str,
        env_overrides: &[(&str, &str)],
        expected_error: &str,
        static_markers: &[&str],
    ) {
        let dir = temp_dir(dir_name);
        InitArgs {
            output_dir: dir.clone(),
            service_name: "clinic_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::PiiApp,
            overwrite: false,
        }
        .run()
        .expect("pii-app init should succeed");

        let server_path = dir.join("pii-app/api/server.mjs");
        if !node_available() {
            eprintln!(
                "node unavailable; validating static pii startup-failure markers in scaffold"
            );
            let api = fs::read_to_string(&server_path).expect("read pii api");
            for marker in static_markers {
                assert!(
                    api.contains(marker),
                    "generated pii api missing startup-failure marker: {marker}"
                );
            }
            return;
        }

        let mut env_values = BTreeMap::from([
            ("AUTH_MODE".to_owned(), "strict".to_owned()),
            (
                "AUTH_CAPABILITY_MAP_JSON".to_owned(),
                r#"{"1111111111111111111111111111111111111111111111111111111111111111":["pii.records.read"]}"#
                    .to_owned(),
            ),
            (
                "AUTH_CHALLENGE_TTL_SECS".to_owned(),
                "120".to_owned(),
            ),
            (
                "AUTH_REQUIRE_EXTERNAL_SHARED_STATE".to_owned(),
                "0".to_owned(),
            ),
            ("AUTH_SESSION_TTL_SECS".to_owned(), "900".to_owned()),
            (
                "SESSION_HMAC_KEY".to_owned(),
                "0123456789abcdef0123456789abcdef0123456789abcdef".to_owned(),
            ),
            ("NODE_ENV".to_owned(), "development".to_owned()),
            ("PUBLIC_BASE_URL".to_owned(), "http://127.0.0.1".to_owned()),
        ]);
        for (name, value) in env_overrides {
            env_values.insert((*name).to_owned(), (*value).to_owned());
        }
        let env_assignments = env_values
            .iter()
            .map(|(name, value)| format!("process.env.{name} = {value:?};"))
            .collect::<Vec<_>>()
            .join("\n");

        let harness_path = dir.join(harness_name);
        let scenario = harness_name.trim_end_matches(".mjs");
        let mut script = TEST_HARNESSES_V1[0].to_owned();
        script = script.replace("__SERVER_PATH__", &js_string_literal(&server_path));
        script = script.replace("__EXPECTED_ERROR__", &format!("{expected_error:?}"));
        script = script.replace("__ENV_ASSIGNMENTS__", &env_assignments);
        script = script.replace("__SCENARIO__", scenario);
        fs::write(&harness_path, script).expect("write node harness");
        run_node_harness(&harness_path);
    }

    fn run_generated_pii_app_auth_core_harness(
        dir_name: &str,
        harness_name: &str,
        env_overrides: &[(&str, &str)],
        static_markers: &[&str],
        test_body: &str,
    ) {
        run_generated_pii_app_auth_core_harness_with_setup(
            dir_name,
            harness_name,
            env_overrides,
            static_markers,
            "",
            test_body,
        );
    }

    fn run_generated_pii_app_auth_core_harness_with_setup(
        dir_name: &str,
        harness_name: &str,
        env_overrides: &[(&str, &str)],
        static_markers: &[&str],
        setup_before_import: &str,
        test_body: &str,
    ) {
        let dir = temp_dir(dir_name);
        InitArgs {
            output_dir: dir.clone(),
            service_name: "clinic_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::PiiApp,
            overwrite: false,
        }
        .run()
        .expect("pii-app init should succeed");

        let server_path = dir.join("pii-app/api/server.mjs");
        let api = fs::read_to_string(&server_path).expect("read pii api");
        for marker in static_markers {
            assert!(
                api.contains(marker),
                "generated pii api missing auth-core marker: {marker}"
            );
        }
        if !node_available() {
            eprintln!("node unavailable; static auth-core markers validated in scaffold");
            return;
        }

        let (auth_core, _) = api
            .split_once("\nimport http from \"node:http\";")
            .expect("generated pii api must include auth core before http server");
        let core_module_path = dir.join(format!("{harness_name}.generated.mjs"));
        fs::write(&core_module_path, format!("{auth_core}\n{test_body}"))
            .expect("write auth core harness module");

        let state_file = dir.join(format!("{harness_name}.state.json"));
        let mut env_values = BTreeMap::from([
            ("AUTH_MODE".to_owned(), "strict".to_owned()),
            ("AUTH_CAPABILITY_MAP_JSON".to_owned(), "{}".to_owned()),
            ("AUTH_CHALLENGE_TTL_SECS".to_owned(), "120".to_owned()),
            (
                "AUTH_REQUIRE_EXTERNAL_SHARED_STATE".to_owned(),
                "0".to_owned(),
            ),
            ("AUTH_SESSION_TTL_SECS".to_owned(), "900".to_owned()),
            (
                "SESSION_HMAC_KEY".to_owned(),
                "0123456789abcdef0123456789abcdef0123456789abcdef".to_owned(),
            ),
            ("NODE_ENV".to_owned(), "development".to_owned()),
            ("PUBLIC_BASE_URL".to_owned(), "http://127.0.0.1".to_owned()),
            (
                "SORACLOUD_SHARED_STATE_FILE".to_owned(),
                state_file.to_string_lossy().into_owned(),
            ),
        ]);
        for (name, value) in env_overrides {
            env_values.insert((*name).to_owned(), (*value).to_owned());
        }
        let env_assignments = env_values
            .iter()
            .map(|(name, value)| format!("process.env.{name} = {value:?};"))
            .collect::<Vec<_>>()
            .join("\n");

        let harness_path = dir.join(harness_name);
        let scenario = harness_name.trim_end_matches(".mjs");
        let mut script = TEST_HARNESSES_V1[1].to_owned();
        script = script.replace(
            "__CORE_MODULE_PATH__",
            &js_string_literal(&core_module_path),
        );
        script = script.replace("__ENV_ASSIGNMENTS__", &env_assignments);
        script = script.replace("__SETUP_BEFORE_IMPORT__", setup_before_import);
        script = script.replace("__SCENARIO__", scenario);
        fs::write(&harness_path, script).expect("write node harness");
        run_node_harness(&harness_path);
    }

    fn install_mock_submission_config(authority: &AccountId, key_pair: &KeyPair) {
        let mut config = crate::fallback_config();
        config.account = authority.clone();
        config.key_pair = key_pair.clone();
        SORACLOUD_SUBMISSION_CONFIG.with(|slot| {
            *slot.borrow_mut() = Some(config);
        });
        SORACLOUD_FEE_PAYMENT.with(|slot| {
            *slot.borrow_mut() = Some(Ok(FeePaymentIntent::authority(Vec::new(), None)));
        });
    }

    fn install_mock_protected_read_signer() {
        let key_pair = soracloud_fixture_key_pair(0x2f);
        let authority = AccountId::new(key_pair.public_key().clone());
        install_mock_submission_config(&authority, &key_pair);
    }

    fn mock_control_plane_status_payload(service_names: &[&str]) -> norito::json::Value {
        norito::json!({
            "schema_version": 1,
            "control_plane": {
                "service_count": (service_names.len()),
                "services": (service_names
                    .iter()
                    .map(|service_name| {
                        norito::json!({
                            "service_name": (*service_name),
                            "current_version": "1.0.0",
                            "revision_count": 1
                        })
                    })
                    .collect::<Vec<_>>()),
                "recent_audit_events": []
            }
        })
    }

    #[test]
    fn direct_service_mutation_output_hoists_authoritative_status_fields() {
        let response = norito::json!({
            "service_name": "echo_console",
            "current_version": "1.1.0",
            "rollout_handle": "echo_console:rollout:2",
            "rollout_stage": { "stage": "Canary" },
            "stage": { "stage": "Canary" },
            "traffic_percent": 25
        });
        let output = build_direct_service_mutation_output(
            Path::new("container_manifest.json"),
            Path::new("service_manifest.json"),
            ServiceWorkspacePlan {
                service_name: "echo_console".to_owned(),
                execution_plane: "HttpService".to_owned(),
                runtime: "Inrou".to_owned(),
                route_host: Some("example.test".to_owned()),
                route_path_prefix: Some("/api/v1".to_owned()),
                route_visibility: Some("Public".to_owned()),
                replica_count: 2,
                state_binding_count: 1,
                lease_volume_count: 0,
                handler_count: 0,
                routes: Vec::new(),
                workspace_dir: ".".to_owned(),
                workspace_scripts: ServiceWorkspaceScriptsOutput {
                    local_dev: None,
                    build_and_sync: None,
                    doctor: None,
                    release: None,
                    deploy: None,
                    upgrade: None,
                },
                notes: Vec::new(),
            },
            MutationMode::Upgrade,
            "http://127.0.0.1:8080",
            false,
            None,
            response,
        );

        assert_eq!(output.current_version.as_deref(), Some("1.1.0"));
        assert_eq!(
            output.rollout_handle.as_deref(),
            Some("echo_console:rollout:2")
        );
        assert_eq!(output.traffic_percent, Some(25));
        assert_eq!(
            output
                .rollout_stage
                .as_ref()
                .and_then(|stage| stage.get("stage"))
                .and_then(norito::json::Value::as_str),
            Some("Canary")
        );
        assert_eq!(
            output
                .stage
                .as_ref()
                .and_then(|stage| stage.get("stage"))
                .and_then(norito::json::Value::as_str),
            Some("Canary")
        );
    }

    fn mock_hf_status_path(
        base_url: &str,
        repo_id: &str,
        revision: Option<&str>,
        storage_class: StorageClass,
        lease_term_ms: u64,
        account_id: Option<&str>,
    ) -> String {
        let mut endpoint = reqwest::Url::parse(base_url)
            .expect("mock base URL")
            .join("v1/soracloud/hf/status")
            .expect("hf status endpoint");
        {
            let mut query = endpoint.query_pairs_mut();
            query
                .append_pair("repo_id", repo_id)
                .append_pair("storage_class", storage_class_query_label(storage_class))
                .append_pair("lease_term_ms", &lease_term_ms.to_string());
            if let Some(revision) = revision {
                query.append_pair("revision", revision);
            }
            if let Some(account_id) = account_id {
                query.append_pair("account_id", account_id);
            }
        }
        let query = endpoint.query().unwrap_or_default();
        format!("{}?{query}", endpoint.path())
    }

    #[test]
    fn status_output_can_represent_torii_control_plane_snapshot() {
        let payload = norito::json!({
            "schema_version": 1,
            "service_health": {
                "mode": "local_only",
                "status": "not_configured"
            }
        });
        let output = StatusOutput::from_network(
            "http://127.0.0.1:8080/v1/soracloud/status".to_owned(),
            payload.clone(),
            None,
        )
        .expect("status output should decode");
        assert_eq!(output.source, "torii_control_plane");
        assert!(output.torii_endpoint.is_some());
        assert_eq!(output.schema_version, Some(1));
        assert_eq!(output.service_count, Some(0));
        assert_eq!(output.audit_event_count, None);
        assert!(output.services.is_empty());
        let payload = output.network_status.expect("network payload");
        assert_eq!(
            payload
                .get("schema_version")
                .and_then(norito::json::Value::as_u64),
            Some(1)
        );
    }

    #[test]
    fn status_output_projects_embedded_control_plane_services() {
        let service_value = json::to_value(&ServiceStatusOutput {
            service_name: "echo_console".to_owned(),
            current_version: "1.2.3".to_owned(),
            revision_count: 4,
            public_discovery_content_cid: Some("bafyteststatus".to_owned()),
            public_discovery_url: Some(
                "https://taira.sora.org/sorafs/cid/bafyteststatus/index.json".to_owned(),
            ),
            public_discovery_cid_host_url: Some(
                "https://bafyteststatus.sorafs.taira.sora.org/index.json".to_owned(),
            ),
            latest_revision: Some(ControlPlaneServiceRevision {
                sequence: 7,
                action: SoracloudAction::Deploy,
                service_version: "1.2.3".to_owned(),
                service_manifest_hash: Hash::new(b"status-output-service-manifest"),
                container_manifest_hash: Hash::new(b"status-output-container-manifest"),
                replicas: 1,
                route_host: Some("taira.sora.org".to_owned()),
                route_path_prefix: Some("/api/v1".to_owned()),
                base_url: Some("https://taira.sora.org/api/v1/".to_owned()),
                healthcheck_url: Some("https://taira.sora.org/api/v1/health".to_owned()),
                public_discovery_content_cid: Some("bafyteststatus".to_owned()),
                public_discovery_url: Some(
                    "https://taira.sora.org/sorafs/cid/bafyteststatus/index.json".to_owned(),
                ),
                public_discovery_cid_host_url: Some(
                    "https://bafyteststatus.sorafs.taira.sora.org/index.json".to_owned(),
                ),
                state_binding_count: 0,
            }),
            active_rollout: Some(RolloutRuntimeState {
                rollout_handle: "rollout-1".to_owned(),
                baseline_version: Some("1.2.2".to_owned()),
                candidate_version: "1.2.3".to_owned(),
                canary_percent: 10,
                traffic_percent: 10,
                stage: RolloutStage::Canary,
                health_failures: 0,
                max_health_failures: 3,
                health_window_secs: 30,
                created_sequence: 7,
                updated_sequence: 8,
            }),
            last_rollout: None,
        })
        .expect("encode service status");
        let payload = norito::json!({
            "schema_version": 1,
            "control_plane": {
                "service_count": 1,
                "services": [(service_value)],
                "recent_audit_events": [
                    { "service_name": "echo_console", "action": "deploy" }
                ]
            }
        });

        let output = StatusOutput::from_network(
            "http://127.0.0.1:8080/v1/soracloud/status".to_owned(),
            payload,
            None,
        )
        .expect("status output should decode");

        assert_eq!(output.schema_version, Some(1));
        assert_eq!(output.service_count, Some(1));
        assert_eq!(output.audit_event_count, Some(1));
        assert_eq!(output.services.len(), 1);
        assert_eq!(output.services[0].service_name, "echo_console");
        assert_eq!(output.services[0].current_version, "1.2.3");
        assert_eq!(output.services[0].revision_count, 4);
        assert_eq!(
            output.services[0]
                .latest_revision
                .as_ref()
                .map(|revision| revision.sequence),
            Some(7)
        );
        assert_eq!(
            output.services[0]
                .active_rollout
                .as_ref()
                .map(|rollout| rollout.rollout_handle.as_str()),
            Some("rollout-1")
        );
    }

    #[test]
    fn status_output_rejects_malformed_embedded_service_snapshot() {
        let payload = norito::json!({
            "schema_version": 1,
            "control_plane": {
                "service_count": 1,
                "services": [
                    {
                        "service_name": "echo_console"
                    }
                ],
                "recent_audit_events": []
            }
        });

        let error = StatusOutput::from_network(
            "http://127.0.0.1:8080/v1/soracloud/status".to_owned(),
            payload,
            None,
        )
        .expect_err("malformed embedded service snapshot must fail");
        assert!(
            error
                .to_string()
                .contains("failed to decode embedded Soracloud service status")
        );
    }

    #[test]
    fn filter_soracloud_status_payload_filters_embedded_control_plane_snapshot() {
        let mut payload = norito::json!({
            "schema_version": 1,
            "control_plane": {
                "service_count": 2,
                "services": [
                    {
                        "service_name": "alpha",
                        "current_version": "1.0.0"
                    },
                    {
                        "service_name": "beta",
                        "current_version": "2.0.0"
                    }
                ],
                "recent_audit_events": [
                    {
                        "service_name": "alpha",
                        "action": "deploy"
                    },
                    {
                        "service_name": "beta",
                        "action": "upgrade"
                    }
                ]
            }
        });

        filter_soracloud_status_payload(&mut payload, Some("beta"));

        let control_plane = payload
            .get("control_plane")
            .and_then(norito::json::Value::as_object)
            .expect("control_plane object");
        assert_eq!(
            control_plane
                .get("service_count")
                .and_then(norito::json::Value::as_u64),
            Some(1)
        );

        let services = control_plane
            .get("services")
            .and_then(norito::json::Value::as_array)
            .expect("services array");
        assert_eq!(services.len(), 1);
        assert_eq!(
            services[0]
                .get("service_name")
                .and_then(norito::json::Value::as_str),
            Some("beta")
        );

        let audit_events = control_plane
            .get("recent_audit_events")
            .and_then(norito::json::Value::as_array)
            .expect("recent_audit_events array");
        assert_eq!(audit_events.len(), 1);
        assert_eq!(
            audit_events[0]
                .get("service_name")
                .and_then(norito::json::Value::as_str),
            Some("beta")
        );
    }

    #[test]
    fn status_args_can_resolve_service_filter_from_manifest_pair() {
        install_mock_protected_read_signer();
        let dir = temp_dir("status_service_filter_from_manifest_pair");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "echo_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::HttpService,
            overwrite: false,
        }
        .run()
        .expect("http-service init should succeed");

        let status_payload =
            mock_control_plane_status_payload(&["echo_console", "unrelated_service"]);
        let server = MockHttpServer::start(BTreeMap::from([(
            "/v1/soracloud/status".to_owned(),
            MockHttpResponse {
                content_type: "application/json",
                body: json::to_vec(&status_payload).expect("encode status response"),
            },
        )]));

        let output = StatusArgs {
            service_name: None,
            container: Some(dir.join("container_manifest.json")),
            service: Some(dir.join("service_manifest.json")),
            torii_url: Some(server.base_url.clone()),
            api_token: None,
            timeout_secs: 5,
        }
        .run()
        .expect("status should succeed");

        assert_eq!(output.schema_version, Some(1));
        assert_eq!(output.service_count, Some(1));
        assert_eq!(output.audit_event_count, Some(0));
        assert_eq!(output.services.len(), 1);
        assert_eq!(output.services[0].service_name, "echo_console");
        assert_eq!(output.services[0].current_version, "1.0.0");
        let payload = output.network_status.expect("network payload");
        let services = payload
            .get("control_plane")
            .and_then(norito::json::Value::as_object)
            .and_then(|control_plane| control_plane.get("services"))
            .and_then(norito::json::Value::as_array)
            .expect("filtered services");
        assert_eq!(services.len(), 1);
        assert_eq!(
            services[0]
                .get("service_name")
                .and_then(norito::json::Value::as_str),
            Some("echo_console")
        );
        let service_plan = output.service_plan.expect("manifest-backed service plan");
        assert_eq!(service_plan.service_name, "echo_console");
        assert_eq!(service_plan.execution_plane, "HttpService");
        assert_eq!(service_plan.runtime, "Inrou");
        assert_eq!(service_plan.route_path_prefix.as_deref(), Some("/api/v1"));
        assert!(
            service_plan
                .workspace_scripts
                .local_dev
                .as_deref()
                .is_some_and(|path| path.ends_with("dev.sh"))
        );
    }

    #[test]
    fn status_args_reject_conflicting_service_name_against_manifest_pair() {
        let dir = temp_dir("status_service_name_manifest_mismatch");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "echo_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::HttpService,
            overwrite: false,
        }
        .run()
        .expect("http-service init should succeed");

        let server = MockHttpServer::start(BTreeMap::new());
        let error = StatusArgs {
            service_name: Some("wrong_name".to_owned()),
            container: Some(dir.join("container_manifest.json")),
            service: Some(dir.join("service_manifest.json")),
            torii_url: Some(server.base_url.clone()),
            api_token: None,
            timeout_secs: 5,
        }
        .run()
        .expect_err("conflicting manifest filter should fail");

        assert!(error.to_string().contains("wrong_name"));
        assert!(error.to_string().contains("echo_console"));
        assert!(
            server.requests().is_empty(),
            "manifest mismatch should fail before any network request"
        );
    }

    #[test]
    fn resolve_required_workspace_service_name_requires_explicit_or_manifest_identity() {
        let error = resolve_required_workspace_service_name(
            None,
            None,
            None,
            "iroha soracloud service config-status",
        )
        .expect_err("missing service identity should fail");

        assert!(error.to_string().contains("--service-name"));
        assert!(error.to_string().contains("--container"));
        assert!(error.to_string().contains("--service"));
    }

    #[test]
    fn config_status_args_can_resolve_service_name_from_manifest_pair() {
        install_mock_protected_read_signer();
        let dir = temp_dir("config_status_service_filter_from_manifest_pair");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "echo_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::HttpService,
            overwrite: false,
        }
        .run()
        .expect("http-service init should succeed");

        let response = norito::json!({
            "service_name": "echo_console",
            "configs": [
                {
                    "config_name": "soracloud/app_static_site",
                    "value": {"ok": true}
                }
            ]
        });
        let server = MockHttpServer::start(BTreeMap::from([(
            "/v1/soracloud/service/config/status?service_name=echo_console&config_name=demo_config"
                .to_owned(),
            MockHttpResponse {
                content_type: "application/json",
                body: json::to_vec(&response).expect("encode config status response"),
            },
        )]));

        let output = ConfigStatusArgs {
            service_name: None,
            container: Some(dir.join("container_manifest.json")),
            service: Some(dir.join("service_manifest.json")),
            config_name: Some("demo_config".to_owned()),
            torii_url: Some(server.base_url.clone()),
            api_token: Some("token".to_owned()),
            timeout_secs: 5,
        }
        .run()
        .expect("config-status should succeed");

        assert_eq!(
            output
                .get("service_name")
                .and_then(norito::json::Value::as_str),
            Some("echo_console")
        );
        assert_eq!(
            output
                .get("service_plan")
                .and_then(norito::json::Value::as_object)
                .and_then(|plan| plan.get("route_path_prefix"))
                .and_then(norito::json::Value::as_str),
            Some("/api/v1")
        );
        assert!(
            output
                .get("service_plan")
                .and_then(norito::json::Value::as_object)
                .and_then(|plan| plan.get("workspace_scripts"))
                .and_then(norito::json::Value::as_object)
                .and_then(|scripts| scripts.get("build_and_sync"))
                .and_then(norito::json::Value::as_str)
                .is_some_and(|path| path.ends_with("build-and-sync.sh"))
        );
        let request = server
            .requests()
            .into_iter()
            .find(|request| request.method == "GET")
            .expect("config-status request");
        assert_eq!(
            request.path,
            "/v1/soracloud/service/config/status?service_name=echo_console&config_name=demo_config"
        );
    }

    #[test]
    fn secret_status_args_can_resolve_service_name_from_manifest_pair() {
        install_mock_protected_read_signer();
        let dir = temp_dir("secret_status_service_filter_from_manifest_pair");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "echo_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::HttpService,
            overwrite: false,
        }
        .run()
        .expect("http-service init should succeed");

        let response = norito::json!({
            "service_name": "echo_console",
            "secrets": [
                {
                    "secret_name": "demo_secret"
                }
            ]
        });
        let server = MockHttpServer::start(BTreeMap::from([(
            "/v1/soracloud/service/secret/status?service_name=echo_console&secret_name=demo_secret"
                .to_owned(),
            MockHttpResponse {
                content_type: "application/json",
                body: json::to_vec(&response).expect("encode secret status response"),
            },
        )]));

        let output = SecretStatusArgs {
            service_name: None,
            container: Some(dir.join("container_manifest.json")),
            service: Some(dir.join("service_manifest.json")),
            secret_name: Some("demo_secret".to_owned()),
            torii_url: Some(server.base_url.clone()),
            api_token: Some("token".to_owned()),
            timeout_secs: 5,
        }
        .run()
        .expect("secret-status should succeed");

        assert_eq!(
            output
                .get("service_name")
                .and_then(norito::json::Value::as_str),
            Some("echo_console")
        );
        assert_eq!(
            output
                .get("service_plan")
                .and_then(norito::json::Value::as_object)
                .and_then(|plan| plan.get("route_path_prefix"))
                .and_then(norito::json::Value::as_str),
            Some("/api/v1")
        );
        assert!(
            output
                .get("service_plan")
                .and_then(norito::json::Value::as_object)
                .and_then(|plan| plan.get("workspace_scripts"))
                .and_then(norito::json::Value::as_object)
                .and_then(|scripts| scripts.get("upgrade"))
                .and_then(norito::json::Value::as_str)
                .is_some_and(|path| path.ends_with("upgrade.sh"))
        );
        let request = server
            .requests()
            .into_iter()
            .find(|request| request.method == "GET")
            .expect("secret-status request");
        assert_eq!(
            request.path,
            "/v1/soracloud/service/secret/status?service_name=echo_console&secret_name=demo_secret"
        );
    }

    #[test]
    fn rollback_args_can_resolve_service_name_from_manifest_pair() {
        let dir = temp_dir("rollback_service_name_from_manifest_pair");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "echo_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::HttpService,
            overwrite: false,
        }
        .run()
        .expect("http-service init should succeed");

        let status_payload = mock_control_plane_status_payload(&["echo_console"]);
        let rollback_response = norito::json!({ "tx_instructions": [] });
        let server = MockHttpServer::start(BTreeMap::from([
            (
                "/v1/soracloud/rollback".to_owned(),
                MockHttpResponse {
                    content_type: "application/json",
                    body: json::to_vec(&rollback_response).expect("encode rollback response"),
                },
            ),
            (
                "/v1/soracloud/status".to_owned(),
                MockHttpResponse {
                    content_type: "application/json",
                    body: json::to_vec(&status_payload).expect("encode status response"),
                },
            ),
        ]));

        let key_pair = soracloud_fixture_key_pair(0x14);
        let authority = AccountId::new(key_pair.public_key().clone());
        install_mock_submission_config(&authority, &key_pair);
        let output = RollbackArgs {
            service_name: None,
            container: Some(dir.join("container_manifest.json")),
            service: Some(dir.join("service_manifest.json")),
            target_version: Some("0.9.0".to_owned()),
            torii_url: Some(server.base_url.clone()),
            api_token: None,
            timeout_secs: 5,
        }
        .run(&authority, &key_pair)
        .expect("rollback should succeed");

        assert_eq!(
            output
                .get("service_name")
                .and_then(norito::json::Value::as_str),
            Some("echo_console")
        );
        assert_eq!(
            output
                .get("service_plan")
                .and_then(norito::json::Value::as_object)
                .and_then(|plan| plan.get("route_path_prefix"))
                .and_then(norito::json::Value::as_str),
            Some("/api/v1")
        );
        assert!(
            output
                .get("service_plan")
                .and_then(norito::json::Value::as_object)
                .and_then(|plan| plan.get("workspace_scripts"))
                .and_then(norito::json::Value::as_object)
                .and_then(|scripts| scripts.get("local_dev"))
                .and_then(norito::json::Value::as_str)
                .is_some_and(|path| path.ends_with("dev.sh"))
        );
        let rollback_request = server
            .requests()
            .into_iter()
            .find(|request| request.method == "POST" && request.path == "/v1/soracloud/rollback")
            .expect("rollback request");
        let rollback_body: norito::json::Value =
            json::from_slice(&rollback_request.body).expect("decode rollback request");
        assert_eq!(
            rollback_body
                .get("payload")
                .and_then(norito::json::Value::as_object)
                .and_then(|payload| payload.get("service_name"))
                .and_then(norito::json::Value::as_str),
            Some("echo_console")
        );
    }

    #[test]
    fn rollout_args_can_resolve_service_name_from_manifest_pair() {
        let dir = temp_dir("rollout_service_name_from_manifest_pair");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "echo_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::HttpService,
            overwrite: false,
        }
        .run()
        .expect("http-service init should succeed");

        let status_payload = norito::json!({
            "schema_version": 1,
            "control_plane": {
                "service_count": 1,
                "services": [
                    {
                        "service_name": "echo_console",
                        "current_version": "1.0.0",
                        "revision_count": 2,
                        "active_rollout": {
                            "rollout_handle": "echo_console:rollout:2",
                            "candidate_version": "1.1.0",
                            "canary_percent": 10,
                            "traffic_percent": 50,
                            "stage": { "stage": "Promoted" },
                            "health_failures": 0,
                            "max_health_failures": 1,
                            "health_window_secs": 60,
                            "created_sequence": 1,
                            "updated_sequence": 2
                        }
                    }
                ],
                "recent_audit_events": []
            }
        });
        let rollout_response = norito::json!({ "tx_instructions": [] });
        let server = MockHttpServer::start(BTreeMap::from([
            (
                "/v1/soracloud/rollout".to_owned(),
                MockHttpResponse {
                    content_type: "application/json",
                    body: json::to_vec(&rollout_response).expect("encode rollout response"),
                },
            ),
            (
                "/v1/soracloud/status".to_owned(),
                MockHttpResponse {
                    content_type: "application/json",
                    body: json::to_vec(&status_payload).expect("encode status response"),
                },
            ),
        ]));

        let key_pair = soracloud_fixture_key_pair(0x15);
        let authority = AccountId::new(key_pair.public_key().clone());
        install_mock_submission_config(&authority, &key_pair);
        let output = RolloutArgs {
            service_name: None,
            container: Some(dir.join("container_manifest.json")),
            service: Some(dir.join("service_manifest.json")),
            rollout_handle: "echo_console:rollout:2".to_owned(),
            health: RolloutHealth::Healthy,
            promote_to_percent: Some(100),
            governance_tx_hash: Hash::new(b"governance"),
            torii_url: Some(server.base_url.clone()),
            api_token: None,
            timeout_secs: 5,
        }
        .run(&authority, &key_pair)
        .expect("rollout should succeed");

        assert_eq!(
            output
                .get("service_name")
                .and_then(norito::json::Value::as_str),
            Some("echo_console")
        );
        assert_eq!(
            output
                .get("service_plan")
                .and_then(norito::json::Value::as_object)
                .and_then(|plan| plan.get("route_path_prefix"))
                .and_then(norito::json::Value::as_str),
            Some("/api/v1")
        );
        assert!(
            output
                .get("service_plan")
                .and_then(norito::json::Value::as_object)
                .and_then(|plan| plan.get("workspace_scripts"))
                .and_then(norito::json::Value::as_object)
                .and_then(|scripts| scripts.get("upgrade"))
                .and_then(norito::json::Value::as_str)
                .is_some_and(|path| path.ends_with("upgrade.sh"))
        );
        let rollout_request = server
            .requests()
            .into_iter()
            .find(|request| request.method == "POST" && request.path == "/v1/soracloud/rollout")
            .expect("rollout request");
        let rollout_body: norito::json::Value =
            json::from_slice(&rollout_request.body).expect("decode rollout request");
        assert_eq!(
            rollout_body
                .get("payload")
                .and_then(norito::json::Value::as_object)
                .and_then(|payload| payload.get("service_name"))
                .and_then(norito::json::Value::as_str),
            Some("echo_console")
        );
    }

    #[test]
    fn hf_deploy_args_can_resolve_service_name_from_manifest_pair() {
        let dir = temp_dir("hf_deploy_service_name_from_manifest_pair");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "echo_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::HttpService,
            overwrite: false,
        }
        .run()
        .expect("http-service init should succeed");

        let key_pair = soracloud_fixture_key_pair(0x16);
        let authority = AccountId::new(key_pair.public_key().clone());
        let authority_id = authority.to_string();
        let status_path = mock_hf_status_path(
            "http://127.0.0.1:1",
            "openai/gpt-oss",
            None,
            StorageClass::Warm,
            604_800_000,
            Some(&authority_id),
        );
        let status_payload = norito::json!({
            "repo_id": "openai/gpt-oss",
            "storage_class": "Warm",
            "lease_term_ms": 604_800_000,
            "members": [],
            "latest_audit_event": { "action": "HfDeploy" }
        });
        let deploy_response = norito::json!({ "tx_instructions": [] });
        let server = MockHttpServer::start(BTreeMap::from([
            (
                "/v1/soracloud/hf/deploy".to_owned(),
                MockHttpResponse {
                    content_type: "application/json",
                    body: json::to_vec(&deploy_response).expect("encode hf deploy response"),
                },
            ),
            (
                status_path.replace("http://127.0.0.1:1", ""),
                MockHttpResponse {
                    content_type: "application/json",
                    body: json::to_vec(&status_payload).expect("encode hf status response"),
                },
            ),
        ]));

        install_mock_submission_config(&authority, &key_pair);
        let output = HfDeployArgs {
            repo_id: "openai/gpt-oss".to_owned(),
            revision: None,
            model_name: None,
            service_name: None,
            container: Some(dir.join("container_manifest.json")),
            service: Some(dir.join("service_manifest.json")),
            apartment_name: None,
            storage_class: HfStorageClassArg::Warm,
            lease_term_ms: 604_800_000,
            lease_asset_definition: hf_shared_lease_asset_definition().to_string(),
            base_fee: "0.00001".parse().expect("canonical exact base fee"),
            torii_url: Some(server.base_url.clone()),
            api_token: None,
            timeout_secs: 5,
        }
        .run(&authority, &key_pair)
        .expect("hf deploy should succeed");
        assert_manifest_pair_service_plan(&output);

        let deploy_request = server
            .requests()
            .into_iter()
            .find(|request| request.method == "POST" && request.path == "/v1/soracloud/hf/deploy")
            .expect("hf deploy request");
        let deploy_body: norito::json::Value =
            json::from_slice(&deploy_request.body).expect("decode hf deploy request");
        assert_eq!(
            deploy_body
                .get("payload")
                .and_then(norito::json::Value::as_object)
                .and_then(|payload| payload.get("service_name"))
                .and_then(norito::json::Value::as_str),
            Some("echo_console")
        );
        let deploy_payload = deploy_body
            .get("payload")
            .and_then(norito::json::Value::as_object)
            .expect("HF deploy payload object");
        assert_eq!(
            deploy_payload
                .get("base_fee")
                .and_then(norito::json::Value::as_str),
            Some("0.00001")
        );
        assert!(!deploy_payload.contains_key("base_fee_nanos"));
    }

    #[test]
    fn hf_status_args_can_attach_service_plan_from_manifest_pair() {
        install_mock_protected_read_signer();
        let dir = temp_dir("hf_status_service_plan_from_manifest_pair");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "echo_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::HttpService,
            overwrite: false,
        }
        .run()
        .expect("http-service init should succeed");

        let status_payload = norito::json!({
            "repo_id": "openai/gpt-oss",
            "storage_class": "Warm",
            "lease_term_ms": 604_800_000,
            "members": []
        });
        let status_path = mock_hf_status_path(
            "http://127.0.0.1:1",
            "openai/gpt-oss",
            None,
            StorageClass::Warm,
            604_800_000,
            None,
        );
        let server = MockHttpServer::start(BTreeMap::from([(
            status_path.replace("http://127.0.0.1:1", ""),
            MockHttpResponse {
                content_type: "application/json",
                body: json::to_vec(&status_payload).expect("encode hf status response"),
            },
        )]));

        let output = HfStatusArgs {
            repo_id: "openai/gpt-oss".to_owned(),
            revision: None,
            storage_class: HfStorageClassArg::Warm,
            lease_term_ms: 604_800_000,
            account_id: None,
            container: Some(dir.join("container_manifest.json")),
            service: Some(dir.join("service_manifest.json")),
            torii_url: Some(server.base_url.clone()),
            api_token: None,
            timeout_secs: 5,
        }
        .run()
        .expect("hf status should succeed");

        assert_manifest_pair_service_plan(&output);
        assert_eq!(
            output.get("repo_id").and_then(norito::json::Value::as_str),
            Some("openai/gpt-oss")
        );
        let request = server
            .requests()
            .into_iter()
            .find(|request| request.method == "GET")
            .expect("hf status request");
        assert_eq!(
            request.path,
            mock_hf_status_path(
                &server.base_url,
                "openai/gpt-oss",
                None,
                StorageClass::Warm,
                604_800_000,
                None,
            )
        );
    }

    #[test]
    fn hf_lease_leave_args_can_resolve_service_name_from_manifest_pair() {
        let dir = temp_dir("hf_lease_leave_service_name_from_manifest_pair");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "echo_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::HttpService,
            overwrite: false,
        }
        .run()
        .expect("http-service init should succeed");

        let key_pair = soracloud_fixture_key_pair(0x17);
        let authority = AccountId::new(key_pair.public_key().clone());
        let authority_id = authority.to_string();
        let status_path = mock_hf_status_path(
            "http://127.0.0.1:1",
            "openai/gpt-oss",
            None,
            StorageClass::Warm,
            604_800_000,
            Some(&authority_id),
        );
        let status_payload = norito::json!({
            "repo_id": "openai/gpt-oss",
            "storage_class": "Warm",
            "lease_term_ms": 604_800_000,
            "members": [],
            "latest_audit_event": { "action": "HfLeaseLeave" }
        });
        let leave_response = norito::json!({ "tx_instructions": [] });
        let server = MockHttpServer::start(BTreeMap::from([
            (
                "/v1/soracloud/hf/lease/leave".to_owned(),
                MockHttpResponse {
                    content_type: "application/json",
                    body: json::to_vec(&leave_response).expect("encode hf leave response"),
                },
            ),
            (
                status_path.replace("http://127.0.0.1:1", ""),
                MockHttpResponse {
                    content_type: "application/json",
                    body: json::to_vec(&status_payload).expect("encode hf status response"),
                },
            ),
        ]));

        install_mock_submission_config(&authority, &key_pair);
        let output = HfLeaseLeaveArgs {
            repo_id: "openai/gpt-oss".to_owned(),
            revision: None,
            storage_class: HfStorageClassArg::Warm,
            lease_term_ms: 604_800_000,
            service_name: None,
            container: Some(dir.join("container_manifest.json")),
            service: Some(dir.join("service_manifest.json")),
            apartment_name: None,
            torii_url: Some(server.base_url.clone()),
            api_token: None,
            timeout_secs: 5,
        }
        .run(&authority, &key_pair)
        .expect("hf lease leave should succeed");
        assert_manifest_pair_service_plan(&output);

        let leave_request = server
            .requests()
            .into_iter()
            .find(|request| {
                request.method == "POST" && request.path == "/v1/soracloud/hf/lease/leave"
            })
            .expect("hf lease leave request");
        let leave_body: norito::json::Value =
            json::from_slice(&leave_request.body).expect("decode hf leave request");
        assert_eq!(
            leave_body
                .get("payload")
                .and_then(norito::json::Value::as_object)
                .and_then(|payload| payload.get("service_name"))
                .and_then(norito::json::Value::as_str),
            Some("echo_console")
        );
    }

    #[test]
    fn hf_lease_renew_args_can_resolve_service_name_from_manifest_pair() {
        let dir = temp_dir("hf_lease_renew_service_name_from_manifest_pair");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "echo_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::HttpService,
            overwrite: false,
        }
        .run()
        .expect("http-service init should succeed");

        let key_pair = soracloud_fixture_key_pair(0x1F);
        let authority = AccountId::new(key_pair.public_key().clone());
        let authority_id = authority.to_string();
        let status_path = mock_hf_status_path(
            "http://127.0.0.1:1",
            "openai/gpt-oss",
            None,
            StorageClass::Warm,
            604_800_000,
            Some(&authority_id),
        );
        let status_payload = norito::json!({
            "repo_id": "openai/gpt-oss",
            "storage_class": "Warm",
            "lease_term_ms": 604_800_000,
            "members": [],
            "latest_audit_event": { "action": "HfLeaseRenew" }
        });
        let renew_response = norito::json!({ "tx_instructions": [] });
        let server = MockHttpServer::start(BTreeMap::from([
            (
                "/v1/soracloud/hf/lease/renew".to_owned(),
                MockHttpResponse {
                    content_type: "application/json",
                    body: json::to_vec(&renew_response).expect("encode hf renew response"),
                },
            ),
            (
                status_path.replace("http://127.0.0.1:1", ""),
                MockHttpResponse {
                    content_type: "application/json",
                    body: json::to_vec(&status_payload).expect("encode hf status response"),
                },
            ),
        ]));

        install_mock_submission_config(&authority, &key_pair);
        let output = HfLeaseRenewArgs {
            repo_id: "openai/gpt-oss".to_owned(),
            revision: None,
            model_name: None,
            service_name: None,
            container: Some(dir.join("container_manifest.json")),
            service: Some(dir.join("service_manifest.json")),
            apartment_name: None,
            storage_class: HfStorageClassArg::Warm,
            lease_term_ms: 604_800_000,
            lease_asset_definition: hf_shared_lease_asset_definition().to_string(),
            base_fee: "0.00001".parse().expect("canonical exact base fee"),
            torii_url: Some(server.base_url.clone()),
            api_token: None,
            timeout_secs: 5,
        }
        .run(&authority, &key_pair)
        .expect("hf lease renew should succeed");
        assert_manifest_pair_service_plan(&output);

        let renew_request = server
            .requests()
            .into_iter()
            .find(|request| {
                request.method == "POST" && request.path == "/v1/soracloud/hf/lease/renew"
            })
            .expect("hf lease renew request");
        let renew_body: norito::json::Value =
            json::from_slice(&renew_request.body).expect("decode hf renew request");
        assert_eq!(
            renew_body
                .get("payload")
                .and_then(norito::json::Value::as_object)
                .and_then(|payload| payload.get("service_name"))
                .and_then(norito::json::Value::as_str),
            Some("echo_console")
        );
        let renew_payload = renew_body
            .get("payload")
            .and_then(norito::json::Value::as_object)
            .expect("HF renew payload object");
        assert_eq!(
            renew_payload
                .get("base_fee")
                .and_then(norito::json::Value::as_str),
            Some("0.00001")
        );
        assert!(!renew_payload.contains_key("base_fee_nanos"));
    }

    #[test]
    fn training_job_start_args_can_resolve_service_name_from_manifest_pair() {
        let dir = temp_dir("training_job_start_service_name_from_manifest_pair");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "echo_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::HttpService,
            overwrite: false,
        }
        .run()
        .expect("http-service init should succeed");

        let response = norito::json!({ "tx_instructions": [] });
        let server = MockHttpServer::start(BTreeMap::from([(
            "/v1/soracloud/training/job/start".to_owned(),
            MockHttpResponse {
                content_type: "application/json",
                body: json::to_vec(&response).expect("encode training start response"),
            },
        )]));

        let key_pair = soracloud_fixture_key_pair(0x18);
        let authority = AccountId::new(key_pair.public_key().clone());
        install_mock_submission_config(&authority, &key_pair);
        let output = TrainingJobStartArgs {
            service_name: None,
            container: Some(dir.join("container_manifest.json")),
            service: Some(dir.join("service_manifest.json")),
            model_name: "fare-model".to_owned(),
            job_id: "job-1".to_owned(),
            worker_group_size: 1,
            target_steps: 100,
            checkpoint_interval_steps: 10,
            max_retries: 3,
            step_compute_units: 10,
            compute_budget_units: 1_000,
            storage_budget_bytes: 1_024,
            torii_url: Some(server.base_url.clone()),
            api_token: None,
            timeout_secs: 5,
        }
        .run(&authority, &key_pair)
        .expect("training-job-start should succeed");
        assert_manifest_pair_service_plan(&output);

        let request = server
            .requests()
            .into_iter()
            .find(|request| {
                request.method == "POST" && request.path == "/v1/soracloud/training/job/start"
            })
            .expect("training job start request");
        let body: norito::json::Value =
            json::from_slice(&request.body).expect("decode training job start request");
        assert_eq!(
            body.get("payload")
                .and_then(norito::json::Value::as_object)
                .and_then(|payload| payload.get("service_name"))
                .and_then(norito::json::Value::as_str),
            Some("echo_console")
        );
    }

    #[test]
    fn training_job_checkpoint_args_can_resolve_service_name_from_manifest_pair() {
        let dir = temp_dir("training_job_checkpoint_service_name_from_manifest_pair");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "echo_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::HttpService,
            overwrite: false,
        }
        .run()
        .expect("http-service init should succeed");

        let response = norito::json!({ "tx_instructions": [] });
        let server = MockHttpServer::start(BTreeMap::from([(
            "/v1/soracloud/training/job/checkpoint".to_owned(),
            MockHttpResponse {
                content_type: "application/json",
                body: json::to_vec(&response).expect("encode training checkpoint response"),
            },
        )]));

        let key_pair = soracloud_fixture_key_pair(0x19);
        let authority = AccountId::new(key_pair.public_key().clone());
        install_mock_submission_config(&authority, &key_pair);
        let output = TrainingJobCheckpointArgs {
            service_name: None,
            container: Some(dir.join("container_manifest.json")),
            service: Some(dir.join("service_manifest.json")),
            job_id: "job-1".to_owned(),
            completed_step: 10,
            checkpoint_size_bytes: 1_024,
            metrics_hash: Hash::new(b"metrics"),
            torii_url: Some(server.base_url.clone()),
            api_token: None,
            timeout_secs: 5,
        }
        .run(&authority, &key_pair)
        .expect("training-job-checkpoint should succeed");
        assert_manifest_pair_service_plan(&output);

        let request = server
            .requests()
            .into_iter()
            .find(|request| {
                request.method == "POST" && request.path == "/v1/soracloud/training/job/checkpoint"
            })
            .expect("training job checkpoint request");
        let body: norito::json::Value =
            json::from_slice(&request.body).expect("decode training job checkpoint request");
        assert_eq!(
            body.get("payload")
                .and_then(norito::json::Value::as_object)
                .and_then(|payload| payload.get("service_name"))
                .and_then(norito::json::Value::as_str),
            Some("echo_console")
        );
    }

    #[test]
    fn training_job_retry_args_can_resolve_service_name_from_manifest_pair() {
        let dir = temp_dir("training_job_retry_service_name_from_manifest_pair");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "echo_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::HttpService,
            overwrite: false,
        }
        .run()
        .expect("http-service init should succeed");

        let response = norito::json!({ "tx_instructions": [] });
        let server = MockHttpServer::start(BTreeMap::from([(
            "/v1/soracloud/training/job/retry".to_owned(),
            MockHttpResponse {
                content_type: "application/json",
                body: json::to_vec(&response).expect("encode training retry response"),
            },
        )]));

        let key_pair = soracloud_fixture_key_pair(0x1A);
        let authority = AccountId::new(key_pair.public_key().clone());
        install_mock_submission_config(&authority, &key_pair);
        let output = TrainingJobRetryArgs {
            service_name: None,
            container: Some(dir.join("container_manifest.json")),
            service: Some(dir.join("service_manifest.json")),
            job_id: "job-1".to_owned(),
            reason: "transient failure".to_owned(),
            torii_url: Some(server.base_url.clone()),
            api_token: None,
            timeout_secs: 5,
        }
        .run(&authority, &key_pair)
        .expect("training-job-retry should succeed");
        assert_manifest_pair_service_plan(&output);

        let request = server
            .requests()
            .into_iter()
            .find(|request| {
                request.method == "POST" && request.path == "/v1/soracloud/training/job/retry"
            })
            .expect("training job retry request");
        let body: norito::json::Value =
            json::from_slice(&request.body).expect("decode training job retry request");
        assert_eq!(
            body.get("payload")
                .and_then(norito::json::Value::as_object)
                .and_then(|payload| payload.get("service_name"))
                .and_then(norito::json::Value::as_str),
            Some("echo_console")
        );
    }

    #[test]
    fn training_job_status_args_can_resolve_service_name_from_manifest_pair() {
        install_mock_protected_read_signer();
        let dir = temp_dir("training_job_status_service_name_from_manifest_pair");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "echo_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::HttpService,
            overwrite: false,
        }
        .run()
        .expect("http-service init should succeed");

        let response = norito::json!({
            "service_name": "echo_console",
            "job_id": "job-1",
            "status": "running"
        });
        let server = MockHttpServer::start(BTreeMap::from([(
            "/v1/soracloud/training/job/status?service_name=echo_console&job_id=job-1".to_owned(),
            MockHttpResponse {
                content_type: "application/json",
                body: json::to_vec(&response).expect("encode training status response"),
            },
        )]));

        let output = TrainingJobStatusArgs {
            service_name: None,
            container: Some(dir.join("container_manifest.json")),
            service: Some(dir.join("service_manifest.json")),
            job_id: "job-1".to_owned(),
            torii_url: Some(server.base_url.clone()),
            api_token: None,
            timeout_secs: 5,
        }
        .run()
        .expect("training-job-status should succeed");

        assert_eq!(
            output
                .get("service_name")
                .and_then(norito::json::Value::as_str),
            Some("echo_console")
        );
        assert_manifest_pair_service_plan(&output);
        let request = server
            .requests()
            .into_iter()
            .find(|request| request.method == "GET")
            .expect("training job status request");
        assert_eq!(
            request.path,
            "/v1/soracloud/training/job/status?service_name=echo_console&job_id=job-1"
        );
    }

    #[test]
    fn model_artifact_register_args_can_resolve_service_name_from_manifest_pair() {
        let dir = temp_dir("model_artifact_register_service_name_from_manifest_pair");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "echo_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::HttpService,
            overwrite: false,
        }
        .run()
        .expect("http-service init should succeed");

        let response = norito::json!({ "tx_instructions": [] });
        let server = MockHttpServer::start(BTreeMap::from([(
            "/v1/soracloud/model/artifact/register".to_owned(),
            MockHttpResponse {
                content_type: "application/json",
                body: json::to_vec(&response).expect("encode model artifact response"),
            },
        )]));

        let key_pair = soracloud_fixture_key_pair(0x1B);
        let authority = AccountId::new(key_pair.public_key().clone());
        install_mock_submission_config(&authority, &key_pair);
        let output = ModelArtifactRegisterArgs {
            service_name: None,
            container: Some(dir.join("container_manifest.json")),
            service: Some(dir.join("service_manifest.json")),
            model_name: "fare-model".to_owned(),
            training_job_id: "job-1".to_owned(),
            weight_artifact_hash: Hash::new(b"weights"),
            dataset_ref: "dataset:v1".to_owned(),
            training_config_hash: Hash::new(b"training-config"),
            reproducibility_hash: Hash::new(b"reproducibility"),
            provenance_attestation_hash: Hash::new(b"provenance"),
            torii_url: Some(server.base_url.clone()),
            api_token: None,
            timeout_secs: 5,
        }
        .run(&authority, &key_pair)
        .expect("model artifact-register should succeed");
        assert_manifest_pair_service_plan(&output);

        let request = server
            .requests()
            .into_iter()
            .find(|request| {
                request.method == "POST" && request.path == "/v1/soracloud/model/artifact/register"
            })
            .expect("model artifact register request");
        let body: norito::json::Value =
            json::from_slice(&request.body).expect("decode model artifact register request");
        assert_eq!(
            body.get("payload")
                .and_then(norito::json::Value::as_object)
                .and_then(|payload| payload.get("service_name"))
                .and_then(norito::json::Value::as_str),
            Some("echo_console")
        );
    }

    #[test]
    fn model_artifact_status_args_can_resolve_service_name_from_manifest_pair() {
        install_mock_protected_read_signer();
        let dir = temp_dir("model_artifact_status_service_name_from_manifest_pair");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "echo_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::HttpService,
            overwrite: false,
        }
        .run()
        .expect("http-service init should succeed");

        let response = norito::json!({
            "service_name": "echo_console",
            "training_job_id": "job-1",
            "artifact_status": "registered"
        });
        let server = MockHttpServer::start(BTreeMap::from([(
            "/v1/soracloud/model/artifact/status?service_name=echo_console&training_job_id=job-1"
                .to_owned(),
            MockHttpResponse {
                content_type: "application/json",
                body: json::to_vec(&response).expect("encode model artifact status response"),
            },
        )]));

        let output = ModelArtifactStatusArgs {
            service_name: None,
            container: Some(dir.join("container_manifest.json")),
            service: Some(dir.join("service_manifest.json")),
            training_job_id: "job-1".to_owned(),
            torii_url: Some(server.base_url.clone()),
            api_token: None,
            timeout_secs: 5,
        }
        .run()
        .expect("model artifact-status should succeed");

        assert_eq!(
            output
                .get("service_name")
                .and_then(norito::json::Value::as_str),
            Some("echo_console")
        );
        assert_manifest_pair_service_plan(&output);
        let request = server
            .requests()
            .into_iter()
            .find(|request| request.method == "GET")
            .expect("model artifact status request");
        assert_eq!(
            request.path,
            "/v1/soracloud/model/artifact/status?service_name=echo_console&training_job_id=job-1"
        );
    }

    #[test]
    fn model_weight_register_args_can_resolve_service_name_from_manifest_pair() {
        let dir = temp_dir("model_weight_register_service_name_from_manifest_pair");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "echo_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::HttpService,
            overwrite: false,
        }
        .run()
        .expect("http-service init should succeed");

        let response = norito::json!({ "tx_instructions": [] });
        let server = MockHttpServer::start(BTreeMap::from([(
            "/v1/soracloud/model/weight/register".to_owned(),
            MockHttpResponse {
                content_type: "application/json",
                body: json::to_vec(&response).expect("encode model weight register response"),
            },
        )]));

        let key_pair = soracloud_fixture_key_pair(0x1C);
        let authority = AccountId::new(key_pair.public_key().clone());
        install_mock_submission_config(&authority, &key_pair);
        let output = ModelWeightRegisterArgs {
            service_name: None,
            container: Some(dir.join("container_manifest.json")),
            service: Some(dir.join("service_manifest.json")),
            model_name: "fare-model".to_owned(),
            weight_version: "v1".to_owned(),
            training_job_id: "job-1".to_owned(),
            parent_version: None,
            weight_artifact_hash: Hash::new(b"weights"),
            dataset_ref: "dataset:v1".to_owned(),
            training_config_hash: Hash::new(b"training-config"),
            reproducibility_hash: Hash::new(b"reproducibility"),
            provenance_attestation_hash: Hash::new(b"provenance"),
            torii_url: Some(server.base_url.clone()),
            api_token: None,
            timeout_secs: 5,
        }
        .run(&authority, &key_pair)
        .expect("model weight-register should succeed");
        assert_manifest_pair_service_plan(&output);

        let request = server
            .requests()
            .into_iter()
            .find(|request| {
                request.method == "POST" && request.path == "/v1/soracloud/model/weight/register"
            })
            .expect("model weight register request");
        let body: norito::json::Value =
            json::from_slice(&request.body).expect("decode model weight register request");
        assert_eq!(
            body.get("payload")
                .and_then(norito::json::Value::as_object)
                .and_then(|payload| payload.get("service_name"))
                .and_then(norito::json::Value::as_str),
            Some("echo_console")
        );
    }

    #[test]
    fn model_weight_promote_args_can_resolve_service_name_from_manifest_pair() {
        let dir = temp_dir("model_weight_promote_service_name_from_manifest_pair");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "echo_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::HttpService,
            overwrite: false,
        }
        .run()
        .expect("http-service init should succeed");

        let response = norito::json!({ "tx_instructions": [] });
        let server = MockHttpServer::start(BTreeMap::from([(
            "/v1/soracloud/model/weight/promote".to_owned(),
            MockHttpResponse {
                content_type: "application/json",
                body: json::to_vec(&response).expect("encode model weight promote response"),
            },
        )]));

        let key_pair = soracloud_fixture_key_pair(0x1D);
        let authority = AccountId::new(key_pair.public_key().clone());
        install_mock_submission_config(&authority, &key_pair);
        let output = ModelWeightPromoteArgs {
            service_name: None,
            container: Some(dir.join("container_manifest.json")),
            service: Some(dir.join("service_manifest.json")),
            model_name: "fare-model".to_owned(),
            weight_version: "v1".to_owned(),
            gate_approved: true,
            gate_report_hash: Hash::new(b"gate-report"),
            torii_url: Some(server.base_url.clone()),
            api_token: None,
            timeout_secs: 5,
        }
        .run(&authority, &key_pair)
        .expect("model weight-promote should succeed");
        assert_manifest_pair_service_plan(&output);

        let request = server
            .requests()
            .into_iter()
            .find(|request| {
                request.method == "POST" && request.path == "/v1/soracloud/model/weight/promote"
            })
            .expect("model weight promote request");
        let body: norito::json::Value =
            json::from_slice(&request.body).expect("decode model weight promote request");
        assert_eq!(
            body.get("payload")
                .and_then(norito::json::Value::as_object)
                .and_then(|payload| payload.get("service_name"))
                .and_then(norito::json::Value::as_str),
            Some("echo_console")
        );
    }

    #[test]
    fn model_weight_rollback_args_can_resolve_service_name_from_manifest_pair() {
        let dir = temp_dir("model_weight_rollback_service_name_from_manifest_pair");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "echo_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::HttpService,
            overwrite: false,
        }
        .run()
        .expect("http-service init should succeed");

        let response = norito::json!({ "tx_instructions": [] });
        let server = MockHttpServer::start(BTreeMap::from([(
            "/v1/soracloud/model/weight/rollback".to_owned(),
            MockHttpResponse {
                content_type: "application/json",
                body: json::to_vec(&response).expect("encode model weight rollback response"),
            },
        )]));

        let key_pair = soracloud_fixture_key_pair(0x1E);
        let authority = AccountId::new(key_pair.public_key().clone());
        install_mock_submission_config(&authority, &key_pair);
        let output = ModelWeightRollbackArgs {
            service_name: None,
            container: Some(dir.join("container_manifest.json")),
            service: Some(dir.join("service_manifest.json")),
            model_name: "fare-model".to_owned(),
            target_version: "v0".to_owned(),
            reason: "failed eval".to_owned(),
            torii_url: Some(server.base_url.clone()),
            api_token: None,
            timeout_secs: 5,
        }
        .run(&authority, &key_pair)
        .expect("model weight-rollback should succeed");
        assert_manifest_pair_service_plan(&output);

        let request = server
            .requests()
            .into_iter()
            .find(|request| {
                request.method == "POST" && request.path == "/v1/soracloud/model/weight/rollback"
            })
            .expect("model weight rollback request");
        let body: norito::json::Value =
            json::from_slice(&request.body).expect("decode model weight rollback request");
        assert_eq!(
            body.get("payload")
                .and_then(norito::json::Value::as_object)
                .and_then(|payload| payload.get("service_name"))
                .and_then(norito::json::Value::as_str),
            Some("echo_console")
        );
    }

    #[test]
    fn model_weight_status_args_can_resolve_service_name_from_manifest_pair() {
        install_mock_protected_read_signer();
        let dir = temp_dir("model_weight_status_service_name_from_manifest_pair");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "echo_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::HttpService,
            overwrite: false,
        }
        .run()
        .expect("http-service init should succeed");

        let response = norito::json!({
            "service_name": "echo_console",
            "model_name": "fare-model",
            "current_weight_version": "v1"
        });
        let server = MockHttpServer::start(BTreeMap::from([(
            "/v1/soracloud/model/weight/status?service_name=echo_console&model_name=fare-model"
                .to_owned(),
            MockHttpResponse {
                content_type: "application/json",
                body: json::to_vec(&response).expect("encode model weight status response"),
            },
        )]));

        let output = ModelWeightStatusArgs {
            service_name: None,
            container: Some(dir.join("container_manifest.json")),
            service: Some(dir.join("service_manifest.json")),
            model_name: "fare-model".to_owned(),
            torii_url: Some(server.base_url.clone()),
            api_token: None,
            timeout_secs: 5,
        }
        .run()
        .expect("model weight-status should succeed");

        assert_eq!(
            output
                .get("service_name")
                .and_then(norito::json::Value::as_str),
            Some("echo_console")
        );
        assert_manifest_pair_service_plan(&output);
        let request = server
            .requests()
            .into_iter()
            .find(|request| request.method == "GET")
            .expect("model weight status request");
        assert_eq!(
            request.path,
            "/v1/soracloud/model/weight/status?service_name=echo_console&model_name=fare-model"
        );
    }

    #[test]
    fn model_upload_status_args_can_resolve_service_name_from_manifest_pair() {
        install_mock_protected_read_signer();
        let dir = temp_dir("model_upload_status_service_name_from_manifest_pair");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "echo_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::HttpService,
            overwrite: false,
        }
        .run()
        .expect("http-service init should succeed");

        let response = norito::json!({
            "service_name": "echo_console",
            "weight_version": "v1",
            "model_name": "fare-model"
        });
        let server = MockHttpServer::start(BTreeMap::from([(
            "/v1/soracloud/model/upload/status?service_name=echo_console&weight_version=v1&model_name=fare-model"
                .to_owned(),
            MockHttpResponse {
                content_type: "application/json",
                body: json::to_vec(&response).expect("encode model upload status response"),
            },
        )]));

        let output = ModelUploadStatusArgs {
            service_name: None,
            container: Some(dir.join("container_manifest.json")),
            service: Some(dir.join("service_manifest.json")),
            weight_version: "v1".to_owned(),
            model_id: None,
            model_name: Some("fare-model".to_owned()),
            bundle_root: None,
            torii_url: Some(server.base_url.clone()),
            api_token: None,
            timeout_secs: 5,
        }
        .run()
        .expect("model upload-status should succeed");

        assert_eq!(
            output
                .get("service_name")
                .and_then(norito::json::Value::as_str),
            Some("echo_console")
        );
        assert_manifest_pair_service_plan(&output);
        let request = server
            .requests()
            .into_iter()
            .find(|request| request.method == "GET")
            .expect("model upload status request");
        assert_eq!(
            request.path,
            "/v1/soracloud/model/upload/status?service_name=echo_console&weight_version=v1&model_name=fare-model"
        );
    }

    #[test]
    fn model_upload_encryption_recipient_args_can_attach_service_plan_from_manifest_pair() {
        let dir = temp_dir("model_upload_encryption_recipient_service_plan_from_manifest_pair");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "echo_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::HttpService,
            overwrite: false,
        }
        .run()
        .expect("http-service init should succeed");

        let recipient_response = json::Value::Object(norito::json::Map::from_iter([(
            "recipient".to_owned(),
            json::to_value(&sample_uploaded_model_encryption_recipient())
                .expect("encode uploaded-model recipient"),
        )]));
        let server = MockHttpServer::start(BTreeMap::from([(
            "/v1/soracloud/model/upload/encryption-recipient".to_owned(),
            MockHttpResponse {
                content_type: "application/json",
                body: json::to_vec(&recipient_response)
                    .expect("encode uploaded-model recipient response"),
            },
        )]));

        let output = ModelUploadEncryptionRecipientArgs {
            container: Some(dir.join("container_manifest.json")),
            service: Some(dir.join("service_manifest.json")),
            torii_url: Some(server.base_url.clone()),
            api_token: None,
            timeout_secs: 5,
        }
        .run()
        .expect("model upload-encryption-recipient should succeed");

        assert_manifest_pair_service_plan(&output);
        assert!(
            output
                .get("recipient")
                .and_then(norito::json::Value::as_object)
                .is_some()
        );
        let request = server
            .requests()
            .into_iter()
            .find(|request| request.method == "GET")
            .expect("model upload encryption recipient request");
        assert_eq!(
            request.path,
            "/v1/soracloud/model/upload/encryption-recipient"
        );
    }

    #[test]
    fn fetch_torii_status_rejects_invalid_url() {
        let err = fetch_torii_soracloud_status("not-a-url", None, None, 5)
            .expect_err("invalid URL must fail");
        assert!(err.to_string().contains("invalid --torii-url"));
    }

    #[test]
    fn fetch_torii_agent_autonomy_status_rejects_invalid_url() {
        let err = fetch_torii_soracloud_agent_autonomy_status("not-a-url", "ops_agent", None, 5)
            .expect_err("invalid URL must fail");
        assert!(err.to_string().contains("invalid --torii-url"));
    }

    #[test]
    fn fetch_torii_agent_status_rejects_invalid_url() {
        let err = fetch_torii_soracloud_agent_status("not-a-url", Some("ops_agent"), None, 5)
            .expect_err("invalid URL must fail");
        assert!(err.to_string().contains("invalid --torii-url"));
    }

    #[test]
    fn fetch_torii_agent_mailbox_status_rejects_invalid_url() {
        let err = fetch_torii_soracloud_agent_mailbox_status("not-a-url", "ops_agent", None, 5)
            .expect_err("invalid URL must fail");
        assert!(err.to_string().contains("invalid --torii-url"));
    }

    #[test]
    fn fetch_torii_training_job_status_rejects_invalid_url() {
        let err =
            fetch_torii_soracloud_training_job_status("not-a-url", "web_portal", "job-1", None, 5)
                .expect_err("invalid URL must fail");
        assert!(err.to_string().contains("invalid --torii-url"));
    }

    #[test]
    fn fetch_torii_model_artifact_status_rejects_invalid_url() {
        let err = fetch_torii_soracloud_model_artifact_status(
            "not-a-url",
            "web_portal",
            "job-1",
            None,
            5,
        )
        .expect_err("invalid URL must fail");
        assert!(err.to_string().contains("invalid --torii-url"));
    }

    #[test]
    fn fetch_torii_model_weight_status_rejects_invalid_url() {
        let err = fetch_torii_soracloud_model_weight_status(
            "not-a-url",
            "web_portal",
            "model-v1",
            None,
            5,
        )
        .expect_err("invalid URL must fail");
        assert!(err.to_string().contains("invalid --torii-url"));
    }

    #[test]
    fn fetch_torii_hf_status_rejects_invalid_url() {
        let err = fetch_torii_soracloud_hf_status(
            "not-a-url",
            "openai/gpt-oss",
            None,
            StorageClass::Warm,
            604_800_000,
            None,
            None,
            5,
        )
        .expect_err("invalid URL must fail");
        assert!(err.to_string().contains("torii-url"));
    }

    #[test]
    fn sign_soracloud_payload_returns_verifiable_signature() {
        let key_pair = soracloud_fixture_key_pair(0x21);
        let payload = b"soracloud cli checked signing";
        let signature =
            sign_soracloud_payload(&key_pair, payload).expect("checked signature construction");

        signature
            .verify(key_pair.public_key(), payload)
            .expect("checked signature should verify");
    }

    #[test]
    fn signed_request_builders_serialize_without_inline_signing_fields() {
        let key_pair = soracloud_fixture_key_pair(0x20);
        let authority = AccountId::new(key_pair.public_key().clone());

        let config_set = signed_service_config_set_request(
            "web_portal",
            "runtime",
            norito::json!({"workers": 2}),
            &authority,
            &key_pair,
        )
        .expect("signed service config set request");
        assert_request_has_no_inline_signing_fields(&config_set);

        let config_delete =
            signed_service_config_delete_request("web_portal", "runtime", &authority, &key_pair)
                .expect("signed service config delete request");
        assert_request_has_no_inline_signing_fields(&config_delete);

        let secret = SecretEnvelopeV1 {
            schema_version: iroha::data_model::soracloud::prelude::SECRET_ENVELOPE_VERSION_V1,
            encryption: iroha::data_model::soracloud::SecretEnvelopeEncryptionV1::ClientCiphertext,
            key_id: "kms/test".to_owned(),
            key_version: NonZeroU32::new(1).expect("non-zero key version"),
            nonce: vec![0x01],
            ciphertext: vec![0x02],
            commitment: Hash::new(b"secret"),
            aad_digest: None,
        };
        let secret_set = signed_service_secret_set_request(
            "web_portal",
            "api_token",
            secret,
            &authority,
            &key_pair,
        )
        .expect("signed service secret set request");
        assert_request_has_no_inline_signing_fields(&secret_set);

        let secret_delete =
            signed_service_secret_delete_request("web_portal", "api_token", &authority, &key_pair)
                .expect("signed service secret delete request");
        assert_request_has_no_inline_signing_fields(&secret_delete);

        let app = signed_app_infra_request(
            MutationMode::Deploy,
            SoraAppInfraManifestV1 {
                schema_version: SORA_APP_INFRA_MANIFEST_VERSION_V1,
                app_name: "test_app".parse().expect("valid app name"),
                app_version: "1".to_owned(),
                public_url: "https://test.invalid".to_owned(),
                static_site: None,
                services: Vec::new(),
            },
            Vec::new(),
            &key_pair,
        )
        .expect("signed app infra request");
        assert_request_has_no_inline_signing_fields(&app);

        let heartbeat = signed_model_host_heartbeat_request(1, &authority, &key_pair)
            .expect("signed model host heartbeat request");
        assert_request_has_no_inline_signing_fields(&heartbeat);

        let withdraw = signed_model_host_withdraw_request(&authority, &key_pair)
            .expect("signed model host withdraw request");
        assert_request_has_no_inline_signing_fields(&withdraw);
    }

    #[test]
    fn signed_bundle_request_uses_verifiable_signature() {
        let container = fixture_container();
        let mut service = fixture_service();
        service.container.manifest_hash = Hash::new(Encode::encode(&container));
        let bundle = SoraDeploymentBundleV1 {
            schema_version: SORA_DEPLOYMENT_BUNDLE_VERSION_V1,
            container,
            service,
        };
        let key_pair = soracloud_fixture_key_pair(0x22);
        let authority = AccountId::new(key_pair.public_key().clone());
        let request = signed_bundle_request(
            bundle,
            BTreeMap::new(),
            BTreeMap::new(),
            Some(&authority),
            &key_pair,
        )
        .expect("signed request");
        let payload = iroha_data_model::soracloud::encode_bundle_with_materials_provenance_payload(
            &request.bundle,
            &request.initial_service_configs,
            &request.initial_service_secrets,
        )
        .expect("encode payload");
        request
            .provenance
            .signature
            .verify(&request.provenance.signer, &payload)
            .expect("signature should verify");
        assert_request_has_no_inline_signing_fields(&request);
    }

    #[test]
    fn signed_inrou_bundle_request_uses_canonical_guest_images_signature() {
        let mut container = fixture_container();
        container.runtime = SoraContainerRuntimeV1::Inrou;
        container.inrou = Some(SoraInrouManifestV1 {
            schema_version: SORA_INROU_MANIFEST_VERSION_V1,
            guest_os: SoraInrouGuestOsV1::DebianSlim,
            guest_images: BTreeMap::from([
                (
                    SoraInrouGuestIsaV1::X8664,
                    SoraInrouGuestImageV1 {
                        kernel_image_path: "/inrou/x86_64/vmlinux".to_owned(),
                        rootfs_image_path: "/inrou/x86_64/rootfs.ext4".to_owned(),
                        initrd_image_path: None,
                        distribution: SoraArtifactDistributionPolicyV1::default(),
                        published_artifact: None,
                    },
                ),
                (
                    SoraInrouGuestIsaV1::Aarch64,
                    SoraInrouGuestImageV1 {
                        kernel_image_path: "/inrou/aarch64/vmlinux".to_owned(),
                        rootfs_image_path: "/inrou/aarch64/rootfs.ext4".to_owned(),
                        initrd_image_path: None,
                        distribution: SoraArtifactDistributionPolicyV1::default(),
                        published_artifact: None,
                    },
                ),
            ]),
            bootstrap_user_data_path: None,
            ssh_authorized_keys: vec!["ssh-ed25519 test soracloud".to_owned()],
        });
        let mut service = fixture_service();
        service.container.manifest_hash = Hash::new(Encode::encode(&container));
        let bundle = SoraDeploymentBundleV1 {
            schema_version: SORA_DEPLOYMENT_BUNDLE_VERSION_V1,
            container,
            service,
        };

        let key_pair = soracloud_fixture_key_pair(0x23);
        let authority = AccountId::new(key_pair.public_key().clone());
        let request = signed_bundle_request(
            bundle,
            BTreeMap::new(),
            BTreeMap::new(),
            Some(&authority),
            &key_pair,
        )
        .expect("signed request");
        let payload = encode_bundle_with_materials_provenance_payload(
            &request.bundle,
            &request.initial_service_configs,
            &request.initial_service_secrets,
        )
        .expect("encode canonical payload");
        request
            .provenance
            .signature
            .verify(&request.provenance.signer, &payload)
            .expect("canonical signature should verify");
    }

    #[test]
    fn sorafs_cid_host_suffix_for_hostname_prefers_network_suffix() {
        assert_eq!(
            sorafs_cid_host_suffix_for_hostname("solswap-indexer.taira.sora.org"),
            "sorafs.taira.sora.org"
        );
        assert_eq!(
            sorafs_cid_host_suffix_for_hostname("market-api.sora.org"),
            "sorafs.sora.org"
        );
        assert_eq!(
            sorafs_cid_host_suffix_for_hostname("travel-ops.sora"),
            "sorafs.sora"
        );
    }

    #[test]
    fn normalize_public_service_base_url_uses_route_prefix() {
        let container = fixture_container();
        let mut service = fixture_service();
        service.route.as_mut().expect("fixture route").host =
            "solswap-indexer.taira.sora.org".to_owned();
        service.route.as_mut().expect("fixture route").path_prefix = "/".to_owned();
        service.container.manifest_hash = Hash::new(Encode::encode(&container));
        let bundle = SoraDeploymentBundleV1 {
            schema_version: SORA_DEPLOYMENT_BUNDLE_VERSION_V1,
            container,
            service,
        };

        let base_url = normalize_public_service_base_url(&bundle).expect("public base url");
        assert_eq!(base_url.as_str(), "https://solswap-indexer.taira.sora.org/");
    }

    #[test]
    fn signed_rollback_request_uses_verifiable_signature() {
        let key_pair = soracloud_fixture_key_pair(0x24);
        let authority = AccountId::new(key_pair.public_key().clone());
        let request = signed_rollback_request("web_portal", None, Some(&authority), &key_pair)
            .expect("signed rollback request");
        let payload = encode_rollback_signature_payload(&request.payload).expect("encode payload");
        request
            .provenance
            .signature
            .verify(&request.provenance.signer, &payload)
            .expect("signature should verify");
        assert_request_has_no_inline_signing_fields(&request);
    }

    #[test]
    fn signed_rollout_request_uses_verifiable_signature() {
        let key_pair = soracloud_fixture_key_pair(0x25);
        let authority = AccountId::new(key_pair.public_key().clone());
        let request = signed_rollout_request(
            "web_portal",
            "web_portal:rollout:2",
            true,
            Some(100),
            Hash::new(b"governance"),
            Some(&authority),
            &key_pair,
        )
        .expect("signed rollout request");
        let payload = encode_rollout_signature_payload(&request.payload).expect("encode payload");
        request
            .provenance
            .signature
            .verify(&request.provenance.signer, &payload)
            .expect("signature should verify");
        assert_request_has_no_inline_signing_fields(&request);
    }

    #[test]
    fn signed_agent_deploy_request_uses_verifiable_signature() {
        let key_pair = soracloud_fixture_key_pair(0x26);
        let authority = AccountId::new(key_pair.public_key().clone());
        let request =
            signed_agent_deploy_request(fixture_agent_apartment(), 120, 500, &authority, &key_pair)
                .expect("signed agent deploy request");
        let payload =
            encode_agent_deploy_signature_payload(&request.payload).expect("encode payload");
        request
            .provenance
            .signature
            .verify(&request.provenance.signer, &payload)
            .expect("signature should verify");
        assert_request_has_no_inline_signing_fields(&request);
    }

    #[test]
    fn signed_agent_lease_renew_request_uses_verifiable_signature() {
        let key_pair = soracloud_fixture_key_pair(0x27);
        let authority = AccountId::new(key_pair.public_key().clone());
        let request = signed_agent_lease_renew_request("ops_agent", 120, &authority, &key_pair)
            .expect("signed agent lease renew request");
        let payload =
            encode_agent_lease_renew_signature_payload(&request.payload).expect("encode payload");
        request
            .provenance
            .signature
            .verify(&request.provenance.signer, &payload)
            .expect("signature should verify");
        assert_request_has_no_inline_signing_fields(&request);
    }

    #[test]
    fn signed_hf_deploy_request_uses_verifiable_signature() {
        let key_pair = soracloud_fixture_key_pair(0x28);
        let authority = AccountId::new(key_pair.public_key().clone());
        let base_fee = "0.00001".parse().expect("canonical exact base fee");
        let request = signed_hf_deploy_request(
            "openai/gpt-oss",
            None,
            None,
            "hf_lease_a",
            Some("ops_agent"),
            StorageClass::Warm,
            604_800_000,
            &hf_shared_lease_asset_definition().to_string(),
            &base_fee,
            &authority,
            &key_pair,
        )
        .expect("signed hf deploy request");
        let payload = encode_hf_deploy_signature_payload(&request.payload).expect("encode payload");
        request
            .provenance
            .signature
            .verify(&request.provenance.signer, &payload)
            .expect("signature should verify");
        assert_eq!(request.payload.model_name, "gpt-oss");
        request
            .generated_service_provenance
            .as_ref()
            .expect("generated service provenance")
            .signature
            .verify(
                &request
                    .generated_service_provenance
                    .as_ref()
                    .expect("generated service provenance")
                    .signer,
                &encode_bundle_with_materials_provenance_payload(
                    &build_soracloud_hf_generated_service_bundle(
                        "hf_lease_a".parse().expect("service name"),
                        &hf_source_hash("openai/gpt-oss", "main")
                            .expect("source id")
                            .to_string(),
                        "openai/gpt-oss",
                        "main",
                        "gpt-oss",
                    ),
                    &BTreeMap::new(),
                    &BTreeMap::new(),
                )
                .expect("generated bundle payload"),
            )
            .expect("generated service provenance should verify");
        assert!(request.generated_apartment_provenance.is_some());
        assert_request_has_no_inline_signing_fields(&request);
    }

    #[test]
    fn signed_hf_lease_leave_request_uses_verifiable_signature() {
        let key_pair = soracloud_fixture_key_pair(0x29);
        let authority = AccountId::new(key_pair.public_key().clone());
        let request = signed_hf_lease_leave_request(
            "openai/gpt-oss",
            Some("rev-1"),
            StorageClass::Warm,
            604_800_000,
            Some("hf_lease_a"),
            Some("ops_agent"),
            &authority,
            &key_pair,
        )
        .expect("signed hf leave request");
        let payload =
            encode_hf_lease_leave_signature_payload(&request.payload).expect("encode payload");
        request
            .provenance
            .signature
            .verify(&request.provenance.signer, &payload)
            .expect("signature should verify");
        assert_request_has_no_inline_signing_fields(&request);
    }

    #[test]
    fn signed_hf_lease_renew_request_uses_verifiable_signature() {
        let key_pair = soracloud_fixture_key_pair(0x2A);
        let authority = AccountId::new(key_pair.public_key().clone());
        let base_fee = "0.00001".parse().expect("canonical exact base fee");
        let request = signed_hf_lease_renew_request(
            "openai/gpt-oss",
            None,
            None,
            "hf_lease_renew",
            Some("ops_agent"),
            StorageClass::Warm,
            604_800_000,
            &hf_shared_lease_asset_definition().to_string(),
            &base_fee,
            &authority,
            &key_pair,
        )
        .expect("signed hf renew request");
        let payload =
            encode_hf_lease_renew_signature_payload(&request.payload).expect("encode payload");
        request
            .provenance
            .signature
            .verify(&request.provenance.signer, &payload)
            .expect("signature should verify");
        assert_eq!(request.payload.model_name, "gpt-oss");
        assert!(request.generated_service_provenance.is_some());
        assert!(request.generated_apartment_provenance.is_some());
        assert_request_has_no_inline_signing_fields(&request);
    }

    #[test]
    fn signed_model_host_advertise_request_uses_supported_schema_version() {
        let key_pair = soracloud_fixture_key_pair(0x2B);
        let authority = AccountId::new(key_pair.public_key().clone());
        let heartbeat_expires_at_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("current time should be after unix epoch")
            .as_millis()
            .saturating_add(600_000)
            .min(u128::from(u64::MAX)) as u64;
        let request = signed_model_host_advertise_request(
            ModelHostAdvertiseArgs {
                peer_id: "12D3KooWTestHostPeer".to_owned(),
                backends: vec![ModelHostBackendArg::Transformers],
                formats: vec![ModelHostModelFormatArg::Safetensors],
                max_model_bytes: 16 * 1024 * 1024,
                max_disk_cache_bytes: 32 * 1024 * 1024,
                max_ram_bytes: 32 * 1024 * 1024,
                max_vram_bytes: 0,
                max_concurrent_resident_models: 4,
                host_class: "cpu.large".to_owned(),
                heartbeat_expires_at_ms,
                torii_url: Some("http://127.0.0.1:8080".to_owned()),
                api_token: None,
                timeout_secs: 10,
            },
            &authority,
            &key_pair,
        )
        .expect("signed model host advertise request");
        let payload = encode_model_host_advertise_signature_payload(&request.payload)
            .expect("encode payload");
        request
            .provenance
            .signature
            .verify(&request.provenance.signer, &payload)
            .expect("signature should verify");
        assert_eq!(
            request.payload.capability.schema_version,
            SORA_MODEL_HOST_CAPABILITY_RECORD_VERSION_V1
        );
        assert!(request.payload.capability.advertised_at_ms > 0);
        assert!(
            request.payload.capability.heartbeat_expires_at_ms
                > request.payload.capability.advertised_at_ms
        );
        assert_request_has_no_inline_signing_fields(&request);
    }

    #[test]
    fn signed_agent_restart_request_uses_verifiable_signature() {
        let key_pair = soracloud_fixture_key_pair(0x2C);
        let authority = AccountId::new(key_pair.public_key().clone());
        let request =
            signed_agent_restart_request("ops_agent", "manual-restart", &authority, &key_pair)
                .expect("signed agent restart request");
        let payload =
            encode_agent_restart_signature_payload(&request.payload).expect("encode payload");
        request
            .provenance
            .signature
            .verify(&request.provenance.signer, &payload)
            .expect("signature should verify");
        assert_request_has_no_inline_signing_fields(&request);
    }

    #[test]
    fn signed_agent_policy_revoke_request_uses_verifiable_signature() {
        let key_pair = soracloud_fixture_key_pair(0x2D);
        let authority = AccountId::new(key_pair.public_key().clone());
        let request = signed_agent_policy_revoke_request(
            "ops_agent",
            "agent.autonomy.run",
            Some("manual-review"),
            &authority,
            &key_pair,
        )
        .expect("signed agent policy revoke request");
        let payload =
            encode_agent_policy_revoke_signature_payload(&request.payload).expect("encode payload");
        request
            .provenance
            .signature
            .verify(&request.provenance.signer, &payload)
            .expect("signature should verify");
        assert_request_has_no_inline_signing_fields(&request);
    }

    #[test]
    fn signed_agent_wallet_spend_request_uses_verifiable_signature() {
        let key_pair = soracloud_fixture_key_pair(0x2E);
        let authority = AccountId::new(key_pair.public_key().clone());
        let amount = "0.001".parse().expect("canonical exact amount");
        let request = signed_agent_wallet_spend_request(
            "ops_agent",
            "61CtjvNd9T3THAR65GsMVHr82Bjc",
            &amount,
            &authority,
            &key_pair,
        )
        .expect("signed agent wallet spend request");
        let payload =
            encode_agent_wallet_spend_signature_payload(&request.payload).expect("encode payload");
        request
            .provenance
            .signature
            .verify(&request.provenance.signer, &payload)
            .expect("signature should verify");
        assert_request_has_no_inline_signing_fields(&request);
    }

    #[test]
    fn signed_agent_wallet_approve_request_uses_verifiable_signature() {
        let key_pair = soracloud_fixture_key_pair(0x2F);
        let authority = AccountId::new(key_pair.public_key().clone());
        let request = signed_agent_wallet_approve_request(
            "ops_agent",
            "ops_agent:wallet:7",
            &authority,
            &key_pair,
        )
        .expect("signed agent wallet approve request");
        let payload = encode_agent_wallet_approve_signature_payload(&request.payload)
            .expect("encode payload");
        request
            .provenance
            .signature
            .verify(&request.provenance.signer, &payload)
            .expect("signature should verify");
        assert_request_has_no_inline_signing_fields(&request);
    }

    #[test]
    fn signed_agent_message_send_request_uses_verifiable_signature() {
        let key_pair = soracloud_fixture_key_pair(0x30);
        let authority = AccountId::new(key_pair.public_key().clone());
        let request = signed_agent_message_send_request(
            "ops_agent",
            "worker_agent",
            "ops.sync",
            "rotate-key-42",
            &authority,
            &key_pair,
        )
        .expect("signed agent message send request");
        let payload =
            encode_agent_message_send_signature_payload(&request.payload).expect("encode payload");
        request
            .provenance
            .signature
            .verify(&request.provenance.signer, &payload)
            .expect("signature should verify");
        assert_request_has_no_inline_signing_fields(&request);
    }

    #[test]
    fn signed_agent_message_ack_request_uses_verifiable_signature() {
        let key_pair = soracloud_fixture_key_pair(0x31);
        let authority = AccountId::new(key_pair.public_key().clone());
        let request = signed_agent_message_ack_request(
            "worker_agent",
            "worker_agent:mail:3",
            &authority,
            &key_pair,
        )
        .expect("signed agent message ack request");
        let payload =
            encode_agent_message_ack_signature_payload(&request.payload).expect("encode payload");
        request
            .provenance
            .signature
            .verify(&request.provenance.signer, &payload)
            .expect("signature should verify");
        assert_request_has_no_inline_signing_fields(&request);
    }

    #[test]
    fn signed_agent_artifact_allow_request_uses_verifiable_signature() {
        let key_pair = soracloud_fixture_key_pair(0x32);
        let authority = AccountId::new(key_pair.public_key().clone());
        let request = signed_agent_artifact_allow_request(
            "ops_agent",
            "hash:ABCD0123#01",
            Some("hash:PROV0001#01"),
            &authority,
            &key_pair,
        )
        .expect("signed agent artifact allow request");
        let payload = encode_agent_artifact_allow_signature_payload(&request.payload)
            .expect("encode payload");
        request
            .provenance
            .signature
            .verify(&request.provenance.signer, &payload)
            .expect("signature should verify");
        assert_request_has_no_inline_signing_fields(&request);
    }

    #[test]
    fn signed_agent_autonomy_run_request_uses_verifiable_signature() {
        let key_pair = soracloud_fixture_key_pair(0x33);
        let authority = AccountId::new(key_pair.public_key().clone());
        let request = signed_agent_autonomy_run_request(
            "ops_agent",
            "hash:ABCD0123#01",
            Some("hash:PROV0001#01"),
            120,
            "nightly-train-step-1",
            Some("{\n  \"inputs\": [\"alpha\", \"beta\"],\n  \"parameters\": {\"max_new_tokens\": 4}\n}"),
            &authority,
            &key_pair,
        )
        .expect("signed agent autonomy run request");
        let payload =
            encode_agent_autonomy_run_signature_payload(&request.payload).expect("encode payload");
        request
            .provenance
            .signature
            .verify(&request.provenance.signer, &payload)
            .expect("signature should verify");
        assert_eq!(
            request.payload.workflow_input_json.as_deref(),
            Some("{\"inputs\":[\"alpha\",\"beta\"],\"parameters\":{\"max_new_tokens\":4}}")
        );
        assert_request_has_no_inline_signing_fields(&request);
    }

    #[test]
    fn signed_training_job_start_request_uses_verifiable_signature() {
        let key_pair = soracloud_fixture_key_pair(0x34);
        let authority = AccountId::new(key_pair.public_key().clone());
        let request = signed_training_job_start_request(
            "web_portal",
            "model-1",
            "job-1",
            4,
            100,
            20,
            3,
            500,
            50_000,
            4_000,
            Some(&authority),
            &key_pair,
        )
        .expect("signed training start request");
        let payload =
            encode_training_job_start_signature_payload(&request.payload).expect("encode payload");
        request
            .provenance
            .signature
            .verify(&request.provenance.signer, &payload)
            .expect("signature should verify");
        assert_request_has_no_inline_signing_fields(&request);
    }

    #[test]
    fn signed_training_job_checkpoint_request_uses_verifiable_signature() {
        let key_pair = soracloud_fixture_key_pair(0x35);
        let authority = AccountId::new(key_pair.public_key().clone());
        let request = signed_training_job_checkpoint_request(
            "web_portal",
            "job-1",
            20,
            1_024,
            Hash::new(b"metrics"),
            Some(&authority),
            &key_pair,
        )
        .expect("signed training checkpoint request");
        let payload = encode_training_job_checkpoint_signature_payload(&request.payload)
            .expect("encode payload");
        request
            .provenance
            .signature
            .verify(&request.provenance.signer, &payload)
            .expect("signature should verify");
        assert_request_has_no_inline_signing_fields(&request);
    }

    #[test]
    fn signed_training_job_retry_request_uses_verifiable_signature() {
        let key_pair = soracloud_fixture_key_pair(0x36);
        let authority = AccountId::new(key_pair.public_key().clone());
        let request = signed_training_job_retry_request(
            "web_portal",
            "job-1",
            "worker unavailable",
            Some(&authority),
            &key_pair,
        )
        .expect("signed training retry request");
        let payload =
            encode_training_job_retry_signature_payload(&request.payload).expect("encode payload");
        request
            .provenance
            .signature
            .verify(&request.provenance.signer, &payload)
            .expect("signature should verify");
        assert_request_has_no_inline_signing_fields(&request);
    }

    #[test]
    fn signed_model_artifact_register_request_uses_verifiable_signature() {
        let key_pair = soracloud_fixture_key_pair(0x37);
        let authority = AccountId::new(key_pair.public_key().clone());
        let request = signed_model_artifact_register_request(
            "web_portal",
            "model-1",
            "job-1",
            Hash::new(b"weight-artifact"),
            "dataset://synthetic/v2",
            Hash::new(b"train-config"),
            Hash::new(b"repro"),
            Hash::new(b"attestation"),
            Some(&authority),
            &key_pair,
        )
        .expect("signed model artifact request");
        let payload = encode_model_artifact_register_signature_payload(&request.payload)
            .expect("encode payload");
        request
            .provenance
            .signature
            .verify(&request.provenance.signer, &payload)
            .expect("signature should verify");
        assert_request_has_no_inline_signing_fields(&request);
    }

    #[test]
    fn signed_model_weight_register_request_uses_verifiable_signature() {
        let key_pair = soracloud_fixture_key_pair(0x38);
        let authority = AccountId::new(key_pair.public_key().clone());
        let request = signed_model_weight_register_request(
            "web_portal",
            "model-1",
            "1.0.0",
            "job-1",
            Some("0.9.0"),
            Hash::new(b"weight-artifact"),
            "dataset://synthetic/v2",
            Hash::new(b"train-config"),
            Hash::new(b"repro"),
            Hash::new(b"attestation"),
            Some(&authority),
            &key_pair,
        )
        .expect("signed model weight register request");
        let payload = encode_model_weight_register_signature_payload(&request.payload)
            .expect("encode payload");
        request
            .provenance
            .signature
            .verify(&request.provenance.signer, &payload)
            .expect("signature should verify");
        assert_request_has_no_inline_signing_fields(&request);
    }

    #[test]
    fn signed_model_weight_promote_request_uses_verifiable_signature() {
        let key_pair = soracloud_fixture_key_pair(0x39);
        let authority = AccountId::new(key_pair.public_key().clone());
        let request = signed_model_weight_promote_request(
            "web_portal",
            "model-1",
            "1.0.0",
            true,
            Hash::new(b"gate-report"),
            Some(&authority),
            &key_pair,
        )
        .expect("signed model weight promote request");
        let payload = encode_model_weight_promote_signature_payload(&request.payload)
            .expect("encode payload");
        request
            .provenance
            .signature
            .verify(&request.provenance.signer, &payload)
            .expect("signature should verify");
        assert_request_has_no_inline_signing_fields(&request);
    }

    #[test]
    fn signed_model_weight_rollback_request_uses_verifiable_signature() {
        let key_pair = soracloud_fixture_key_pair(0x3A);
        let authority = AccountId::new(key_pair.public_key().clone());
        let request = signed_model_weight_rollback_request(
            "web_portal",
            "model-1",
            "0.9.0",
            "gate regression",
            Some(&authority),
            &key_pair,
        )
        .expect("signed model weight rollback request");
        let payload = encode_model_weight_rollback_signature_payload(&request.payload)
            .expect("encode payload");
        request
            .provenance
            .signature
            .verify(&request.provenance.signer, &payload)
            .expect("signature should verify");
        assert_request_has_no_inline_signing_fields(&request);
    }

    #[test]
    fn bundle_signature_payload_layout_is_canonical_layout() {
        let container = fixture_container();
        let mut service = fixture_service();
        service.container.manifest_hash = Hash::new(Encode::encode(&container));
        let bundle = SoraDeploymentBundleV1 {
            schema_version: SORA_DEPLOYMENT_BUNDLE_VERSION_V1,
            container,
            service,
        };
        let encoded = iroha_data_model::soracloud::encode_bundle_provenance_payload(&bundle)
            .expect("encode signature payload");
        let expected = norito::to_bytes(&bundle).expect("encode canonical layout");
        assert_eq!(encoded, expected);
    }

    #[test]
    fn rollback_signature_payload_layout_is_canonical_tuple() {
        let payload = RollbackPayload {
            service_name: "web_portal".to_owned(),
            target_version: Some("1.0.0".to_owned()),
        };
        let encoded =
            encode_rollback_signature_payload(&payload).expect("encode signature payload");
        let expected = norito::to_bytes(&(
            payload.service_name.as_str(),
            payload.target_version.as_deref(),
        ))
        .expect("encode canonical tuple");
        assert_eq!(encoded, expected);
    }

    #[test]
    fn rollout_signature_payload_layout_is_canonical_tuple() {
        let governance_tx_hash = Hash::new(b"governance");
        let payload = RolloutAdvancePayload {
            service_name: "web_portal".to_owned(),
            rollout_handle: "web_portal:rollout:2".to_owned(),
            healthy: true,
            promote_to_percent: Some(100),
            governance_tx_hash: governance_tx_hash.clone(),
        };
        let encoded = encode_rollout_signature_payload(&payload).expect("encode signature payload");
        let expected = norito::to_bytes(&(
            payload.service_name.as_str(),
            payload.rollout_handle.as_str(),
            payload.healthy,
            payload.promote_to_percent,
            governance_tx_hash,
        ))
        .expect("encode canonical tuple");
        assert_eq!(encoded, expected);
    }

    #[test]
    fn agent_deploy_signature_payload_layout_is_canonical_tuple() {
        let manifest = fixture_agent_apartment();
        let payload = AgentDeployPayload {
            manifest: manifest.clone(),
            lease_ticks: 120,
            autonomy_budget_units: Some(500),
        };
        let encoded =
            encode_agent_deploy_signature_payload(&payload).expect("encode signature payload");
        let expected =
            norito::to_bytes(&(manifest, 120u64, Some(500u64))).expect("encode canonical tuple");
        assert_eq!(encoded, expected);
    }

    #[test]
    fn agent_lease_renew_signature_payload_layout_is_canonical_tuple() {
        let payload = AgentLeaseRenewPayload {
            apartment_name: "ops_agent".to_owned(),
            lease_ticks: 120,
        };
        let encoded =
            encode_agent_lease_renew_signature_payload(&payload).expect("encode signature payload");
        let expected = norito::to_bytes(&(payload.apartment_name.as_str(), payload.lease_ticks))
            .expect("encode canonical tuple");
        assert_eq!(encoded, expected);
    }

    #[test]
    fn agent_restart_signature_payload_layout_is_canonical_tuple() {
        let payload = AgentRestartPayload {
            apartment_name: "ops_agent".to_owned(),
            reason: "manual-restart".to_owned(),
        };
        let encoded =
            encode_agent_restart_signature_payload(&payload).expect("encode signature payload");
        let expected =
            norito::to_bytes(&(payload.apartment_name.as_str(), payload.reason.as_str()))
                .expect("encode canonical tuple");
        assert_eq!(encoded, expected);
    }

    #[test]
    fn agent_policy_revoke_signature_payload_layout_is_canonical_tuple() {
        let payload = AgentPolicyRevokePayload {
            apartment_name: "ops_agent".to_owned(),
            capability: "agent.autonomy.run".to_owned(),
            reason: Some("manual-review".to_owned()),
        };
        let encoded = encode_agent_policy_revoke_signature_payload(&payload)
            .expect("encode signature payload");
        let expected = norito::to_bytes(&(
            payload.apartment_name.as_str(),
            payload.capability.as_str(),
            payload.reason.as_deref(),
        ))
        .expect("encode canonical tuple");
        assert_eq!(encoded, expected);
    }

    #[test]
    fn agent_wallet_spend_signature_payload_layout_is_canonical_tuple() {
        let payload = AgentWalletSpendPayload {
            apartment_name: "ops_agent".to_owned(),
            asset_definition: "61CtjvNd9T3THAR65GsMVHr82Bjc".to_owned(),
            amount: "340282366920938463463374607431768211456.0000000001"
                .parse()
                .expect("wide exact amount"),
        };
        let encoded = encode_agent_wallet_spend_signature_payload(&payload)
            .expect("encode signature payload");
        let expected = norito::to_bytes(&(
            payload.apartment_name.as_str(),
            payload.asset_definition.as_str(),
            payload.amount.clone(),
        ))
        .expect("encode canonical tuple");
        assert_eq!(encoded, expected);

        let value = json::to_value(&payload).expect("serialize wallet spend payload");
        let object = value.as_object().expect("wallet spend payload object");
        assert_eq!(
            object.get("amount").and_then(norito::json::Value::as_str),
            Some("340282366920938463463374607431768211456.0000000001")
        );
        assert!(!object.contains_key("amount_nanos"));
    }

    #[test]
    fn agent_wallet_approve_signature_payload_layout_is_canonical_tuple() {
        let payload = AgentWalletApprovePayload {
            apartment_name: "ops_agent".to_owned(),
            request_id: "ops_agent:wallet:7".to_owned(),
        };
        let encoded = encode_agent_wallet_approve_signature_payload(&payload)
            .expect("encode signature payload");
        let expected =
            norito::to_bytes(&(payload.apartment_name.as_str(), payload.request_id.as_str()))
                .expect("encode canonical tuple");
        assert_eq!(encoded, expected);
    }

    #[test]
    fn agent_message_send_signature_payload_layout_is_canonical_tuple() {
        let payload = AgentMessageSendPayload {
            from_apartment: "ops_agent".to_owned(),
            to_apartment: "worker_agent".to_owned(),
            channel: "ops.sync".to_owned(),
            payload: "rotate-key-42".to_owned(),
        };
        let encoded = encode_agent_message_send_signature_payload(&payload)
            .expect("encode signature payload");
        let expected = norito::to_bytes(&(
            payload.from_apartment.as_str(),
            payload.to_apartment.as_str(),
            payload.channel.as_str(),
            payload.payload.as_str(),
        ))
        .expect("encode canonical tuple");
        assert_eq!(encoded, expected);
    }

    #[test]
    fn agent_message_ack_signature_payload_layout_is_canonical_tuple() {
        let payload = AgentMessageAckPayload {
            apartment_name: "worker_agent".to_owned(),
            message_id: "worker_agent:mail:3".to_owned(),
        };
        let encoded =
            encode_agent_message_ack_signature_payload(&payload).expect("encode signature payload");
        let expected =
            norito::to_bytes(&(payload.apartment_name.as_str(), payload.message_id.as_str()))
                .expect("encode canonical tuple");
        assert_eq!(encoded, expected);
    }

    #[test]
    fn agent_artifact_allow_signature_payload_layout_is_canonical_tuple() {
        let payload = AgentArtifactAllowPayload {
            apartment_name: "ops_agent".to_owned(),
            artifact_hash: "hash:ABCD0123#01".to_owned(),
            provenance_hash: Some("hash:PROV0001#01".to_owned()),
        };
        let encoded = encode_agent_artifact_allow_signature_payload(&payload)
            .expect("encode signature payload");
        let expected = norito::to_bytes(&(
            payload.apartment_name.as_str(),
            payload.artifact_hash.as_str(),
            payload.provenance_hash.as_deref(),
        ))
        .expect("encode canonical tuple");
        assert_eq!(encoded, expected);
    }

    #[test]
    fn agent_autonomy_run_signature_payload_layout_is_canonical_tuple() {
        let payload = AgentAutonomyRunPayload {
            apartment_name: "ops_agent".to_owned(),
            artifact_hash: "hash:ABCD0123#01".to_owned(),
            provenance_hash: Some("hash:PROV0001#01".to_owned()),
            budget_units: 120,
            run_label: "nightly-train-step-1".to_owned(),
            workflow_input_json: Some("{\"inputs\":\"nightly\"}".to_owned()),
        };
        let encoded = encode_agent_autonomy_run_signature_payload(&payload)
            .expect("encode signature payload");
        let expected = norito::to_bytes(&(
            payload.apartment_name.as_str(),
            payload.artifact_hash.as_str(),
            payload.provenance_hash.as_deref(),
            payload.budget_units,
            payload.run_label.as_str(),
            payload.workflow_input_json.as_deref(),
        ))
        .expect("encode canonical tuple");
        assert_eq!(encoded, expected);
    }

    #[test]
    fn canonicalize_agent_workflow_input_json_compacts_payload() {
        let canonical = canonicalize_agent_workflow_input_json(
            "{\n  \"inputs\": [\"alpha\", \"beta\"],\n  \"parameters\": {\"max_new_tokens\": 4}\n}",
        )
        .expect("canonicalize workflow input JSON");
        assert_eq!(
            canonical,
            "{\"inputs\":[\"alpha\",\"beta\"],\"parameters\":{\"max_new_tokens\":4}}"
        );
    }

    #[test]
    fn default_hf_model_name_uses_repo_slug() {
        assert_eq!(
            default_hf_model_name("openai/gpt-oss").expect("derive model name"),
            "gpt-oss"
        );
    }

    #[test]
    fn hf_deploy_signature_payload_layout_is_canonical_tuple() {
        let asset_definition = hf_shared_lease_asset_definition();
        let payload = HfDeployPayload {
            repo_id: "openai/gpt-oss".to_owned(),
            revision: None,
            model_name: "gpt-oss".to_owned(),
            service_name: "hf_lease_a".to_owned(),
            apartment_name: Some("ops_agent".to_owned()),
            storage_class: StorageClass::Warm,
            lease_term_ms: 604_800_000,
            lease_asset_definition_id: asset_definition.clone(),
            base_fee: "0.0000000001".parse().expect("sub-nano exact base fee"),
        };
        let encoded =
            encode_hf_deploy_signature_payload(&payload).expect("encode signature payload");
        let expected = norito::to_bytes(&(
            payload.repo_id.as_str(),
            HF_DEFAULT_RESOLVED_REVISION,
            payload.model_name.as_str(),
            payload.service_name.as_str(),
            payload.apartment_name.as_deref(),
            payload.storage_class,
            payload.lease_term_ms,
            asset_definition,
            payload.base_fee.clone(),
        ))
        .expect("encode canonical tuple");
        assert_eq!(encoded, expected);

        let value = json::to_value(&payload).expect("serialize HF deploy payload");
        let object = value.as_object().expect("HF deploy payload object");
        assert_eq!(
            object.get("base_fee").and_then(norito::json::Value::as_str),
            Some("0.0000000001")
        );
        assert!(!object.contains_key("base_fee_nanos"));
    }

    #[test]
    fn hf_lease_leave_signature_payload_layout_is_canonical_tuple() {
        let payload = HfLeaseLeavePayload {
            repo_id: "openai/gpt-oss".to_owned(),
            revision: Some("rev-1".to_owned()),
            storage_class: StorageClass::Warm,
            lease_term_ms: 604_800_000,
            service_name: Some("hf_lease_a".to_owned()),
            apartment_name: Some("ops_agent".to_owned()),
        };
        let encoded =
            encode_hf_lease_leave_signature_payload(&payload).expect("encode signature payload");
        let expected = norito::to_bytes(&(
            payload.repo_id.as_str(),
            "rev-1",
            payload.storage_class,
            payload.lease_term_ms,
            payload.service_name.as_deref(),
            payload.apartment_name.as_deref(),
        ))
        .expect("encode canonical tuple");
        assert_eq!(encoded, expected);
    }

    #[test]
    fn hf_lease_renew_signature_payload_layout_is_canonical_tuple() {
        let asset_definition = hf_shared_lease_asset_definition();
        let payload = HfDeployPayload {
            repo_id: "openai/gpt-oss".to_owned(),
            revision: None,
            model_name: "gpt-oss".to_owned(),
            service_name: "hf_lease_renew".to_owned(),
            apartment_name: Some("ops_agent".to_owned()),
            storage_class: StorageClass::Warm,
            lease_term_ms: 604_800_000,
            lease_asset_definition_id: asset_definition.clone(),
            base_fee: "340282366920938463463374607431768211456.0000000001"
                .parse()
                .expect("wide exact base fee"),
        };
        let encoded =
            encode_hf_lease_renew_signature_payload(&payload).expect("encode signature payload");
        let expected = norito::to_bytes(&(
            payload.repo_id.as_str(),
            HF_DEFAULT_RESOLVED_REVISION,
            payload.model_name.as_str(),
            payload.service_name.as_str(),
            payload.apartment_name.as_deref(),
            payload.storage_class,
            payload.lease_term_ms,
            asset_definition,
            payload.base_fee.clone(),
        ))
        .expect("encode canonical tuple");
        assert_eq!(encoded, expected);
    }

    #[test]
    fn training_job_start_signature_payload_layout_is_canonical_tuple() {
        let payload = TrainingJobStartPayload {
            service_name: "web_portal".to_owned(),
            model_name: "model-1".to_owned(),
            job_id: "job-1".to_owned(),
            worker_group_size: 4,
            target_steps: 100,
            checkpoint_interval_steps: 20,
            max_retries: 3,
            step_compute_units: 500,
            compute_budget_units: 50_000,
            storage_budget_bytes: 4_096,
        };
        let encoded = encode_training_job_start_signature_payload(&payload)
            .expect("encode signature payload");
        let expected = norito::to_bytes(&(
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
        ))
        .expect("encode canonical tuple");
        assert_eq!(encoded, expected);
    }

    #[test]
    fn training_job_checkpoint_signature_payload_layout_is_canonical_tuple() {
        let metrics_hash = Hash::new(b"metrics");
        let payload = TrainingJobCheckpointPayload {
            service_name: "web_portal".to_owned(),
            job_id: "job-1".to_owned(),
            completed_step: 20,
            checkpoint_size_bytes: 1_024,
            metrics_hash: metrics_hash.clone(),
        };
        let encoded = encode_training_job_checkpoint_signature_payload(&payload)
            .expect("encode signature payload");
        let expected = norito::to_bytes(&(
            payload.service_name.as_str(),
            payload.job_id.as_str(),
            payload.completed_step,
            payload.checkpoint_size_bytes,
            metrics_hash,
        ))
        .expect("encode canonical tuple");
        assert_eq!(encoded, expected);
    }

    #[test]
    fn training_job_retry_signature_payload_layout_is_canonical_tuple() {
        let payload = TrainingJobRetryPayload {
            service_name: "web_portal".to_owned(),
            job_id: "job-1".to_owned(),
            reason: "worker unavailable".to_owned(),
        };
        let encoded = encode_training_job_retry_signature_payload(&payload)
            .expect("encode signature payload");
        let expected = norito::to_bytes(&(
            payload.service_name.as_str(),
            payload.job_id.as_str(),
            payload.reason.as_str(),
        ))
        .expect("encode canonical tuple");
        assert_eq!(encoded, expected);
    }

    #[test]
    fn model_artifact_register_signature_payload_layout_is_canonical_tuple() {
        let weight_artifact_hash = Hash::new(b"weight-artifact");
        let training_config_hash = Hash::new(b"train-config");
        let reproducibility_hash = Hash::new(b"repro");
        let provenance_attestation_hash = Hash::new(b"attestation");
        let payload = ModelArtifactRegisterPayload {
            service_name: "web_portal".to_owned(),
            model_name: "model-1".to_owned(),
            training_job_id: "job-1".to_owned(),
            weight_artifact_hash: weight_artifact_hash.clone(),
            dataset_ref: "dataset://synthetic/v2".to_owned(),
            training_config_hash: training_config_hash.clone(),
            reproducibility_hash: reproducibility_hash.clone(),
            provenance_attestation_hash: provenance_attestation_hash.clone(),
        };
        let encoded = encode_model_artifact_register_signature_payload(&payload)
            .expect("encode signature payload");
        let expected = norito::to_bytes(&(
            payload.service_name.as_str(),
            payload.model_name.as_str(),
            payload.training_job_id.as_str(),
            weight_artifact_hash,
            payload.dataset_ref.as_str(),
            training_config_hash,
            reproducibility_hash,
            provenance_attestation_hash,
        ))
        .expect("encode canonical tuple");
        assert_eq!(encoded, expected);
    }

    #[test]
    fn model_weight_register_signature_payload_layout_is_canonical_tuple() {
        let weight_artifact_hash = Hash::new(b"weight-artifact");
        let training_config_hash = Hash::new(b"train-config");
        let reproducibility_hash = Hash::new(b"repro");
        let provenance_attestation_hash = Hash::new(b"attestation");
        let payload = ModelWeightRegisterPayload {
            service_name: "web_portal".to_owned(),
            model_name: "model-1".to_owned(),
            weight_version: "1.0.0".to_owned(),
            training_job_id: "job-1".to_owned(),
            parent_version: Some("0.9.0".to_owned()),
            weight_artifact_hash: weight_artifact_hash.clone(),
            dataset_ref: "dataset://synthetic/v2".to_owned(),
            training_config_hash: training_config_hash.clone(),
            reproducibility_hash: reproducibility_hash.clone(),
            provenance_attestation_hash: provenance_attestation_hash.clone(),
        };
        let encoded = encode_model_weight_register_signature_payload(&payload)
            .expect("encode signature payload");
        let expected = norito::to_bytes(&(
            payload.service_name.as_str(),
            payload.model_name.as_str(),
            payload.weight_version.as_str(),
            payload.training_job_id.as_str(),
            payload.parent_version.as_deref(),
            weight_artifact_hash,
            payload.dataset_ref.as_str(),
            training_config_hash,
            reproducibility_hash,
            provenance_attestation_hash,
        ))
        .expect("encode canonical tuple");
        assert_eq!(encoded, expected);
    }

    #[test]
    fn model_weight_promote_signature_payload_layout_is_canonical_tuple() {
        let gate_report_hash = Hash::new(b"gate-report");
        let payload = ModelWeightPromotePayload {
            service_name: "web_portal".to_owned(),
            model_name: "model-1".to_owned(),
            weight_version: "1.0.0".to_owned(),
            gate_approved: true,
            gate_report_hash: gate_report_hash.clone(),
        };
        let encoded = encode_model_weight_promote_signature_payload(&payload)
            .expect("encode signature payload");
        let expected = norito::to_bytes(&(
            payload.service_name.as_str(),
            payload.model_name.as_str(),
            payload.weight_version.as_str(),
            payload.gate_approved,
            gate_report_hash,
        ))
        .expect("encode canonical tuple");
        assert_eq!(encoded, expected);
    }

    #[test]
    fn model_weight_rollback_signature_payload_layout_is_canonical_tuple() {
        let payload = ModelWeightRollbackPayload {
            service_name: "web_portal".to_owned(),
            model_name: "model-1".to_owned(),
            target_version: "0.9.0".to_owned(),
            reason: "gate regression".to_owned(),
        };
        let encoded = encode_model_weight_rollback_signature_payload(&payload)
            .expect("encode signature payload");
        let expected = norito::to_bytes(&(
            payload.service_name.as_str(),
            payload.model_name.as_str(),
            payload.target_version.as_str(),
            payload.reason.as_str(),
        ))
        .expect("encode canonical tuple");
        assert_eq!(encoded, expected);
    }

    #[test]
    fn signed_uploaded_model_register_request_uses_verifiable_signatures() {
        let key_pair = soracloud_fixture_key_pair(0x3B);
        let authority = AccountId::new(key_pair.public_key().clone());
        let bundle = sample_uploaded_model_bundle();
        let finalize = sample_uploaded_model_finalize_payload();
        let request =
            signed_uploaded_model_register_request(bundle, finalize, &authority, &key_pair)
                .expect("signed uploaded-model register request");
        let bundle_payload = encode_uploaded_model_bundle_register_provenance_payload(
            request.payload.bundle.clone(),
        )
        .expect("encode bundle payload");
        request
            .bundle_provenance
            .signature
            .verify(&request.bundle_provenance.signer, &bundle_payload)
            .expect("bundle signature should verify");
        let finalize_payload = encode_uploaded_model_finalize_provenance_payload(
            request.payload.bundle.service_name.as_ref(),
            request.payload.model_name.as_str(),
            request.payload.bundle.model_id.as_str(),
            request.payload.artifact_id.as_str(),
            request.payload.bundle.weight_version.as_str(),
            request.payload.bundle.bundle_root,
            request.payload.weight_artifact_hash,
            request.payload.dataset_ref.as_str(),
            request.payload.training_config_hash,
            request.payload.reproducibility_hash,
            request.payload.provenance_attestation_hash,
        )
        .expect("encode finalize payload");
        request
            .finalize_provenance
            .signature
            .verify(&request.finalize_provenance.signer, &finalize_payload)
            .expect("finalize signature should verify");
        assert_request_has_no_inline_signing_fields(&request);
    }

    #[test]
    fn uploaded_model_register_service_name_override_updates_bundle_and_finalize() {
        let key_pair = soracloud_fixture_key_pair(0x3C);
        let authority = AccountId::new(key_pair.public_key().clone());
        let mut bundle = sample_uploaded_model_bundle();
        let mut finalize = sample_uploaded_model_finalize_payload();
        bundle.service_name = "legacy_models".parse().expect("legacy service name");
        finalize.service_name = "legacy_models".to_owned();

        apply_uploaded_model_register_service_name_override(
            &mut bundle,
            &mut finalize,
            Some("resolved_models"),
        )
        .expect("apply service-name override");

        assert_eq!(bundle.service_name.as_ref(), "resolved_models");
        assert_eq!(finalize.service_name, "resolved_models");
        let request =
            signed_uploaded_model_register_request(bundle, finalize, &authority, &key_pair)
                .expect("override should keep register request signable");
        assert_eq!(
            request.payload.bundle.service_name.as_ref(),
            "resolved_models"
        );
    }

    #[test]
    fn signed_uploaded_model_register_request_rejects_mismatched_finalize_fields() {
        let bundle = sample_uploaded_model_bundle();

        let mut finalize = sample_uploaded_model_finalize_payload();
        finalize.service_name = "other_models".to_owned();
        let error = uploaded_model_register_validation_error(bundle.clone(), finalize);
        assert!(error.contains("must match bundle service_name"));

        let mut finalize = sample_uploaded_model_finalize_payload();
        finalize.model_id = "other-upload".to_owned();
        let error = uploaded_model_register_validation_error(bundle.clone(), finalize);
        assert!(error.contains("must match bundle model_id"));

        let mut finalize = sample_uploaded_model_finalize_payload();
        finalize.weight_version = "2.0.0".to_owned();
        let error = uploaded_model_register_validation_error(bundle.clone(), finalize);
        assert!(error.contains("must match bundle weight_version"));

        let mut finalize = sample_uploaded_model_finalize_payload();
        finalize.bundle_root = Hash::new(b"tampered-bundle-root");
        let error = uploaded_model_register_validation_error(bundle, finalize);
        assert!(error.contains("bundle_root must match"));
    }

    #[test]
    fn signed_uploaded_model_register_request_rejects_empty_finalize_fields() {
        let bundle = sample_uploaded_model_bundle();

        let mut finalize = sample_uploaded_model_finalize_payload();
        finalize.model_name = " \t ".to_owned();
        let error = uploaded_model_register_validation_error(bundle.clone(), finalize);
        assert!(error.contains("model_name must not be empty"));

        let mut finalize = sample_uploaded_model_finalize_payload();
        finalize.artifact_id.clear();
        let error = uploaded_model_register_validation_error(bundle.clone(), finalize);
        assert!(error.contains("artifact_id must not be empty"));

        let mut finalize = sample_uploaded_model_finalize_payload();
        finalize.dataset_ref = "\n".to_owned();
        let error = uploaded_model_register_validation_error(bundle, finalize);
        assert!(error.contains("dataset_ref must not be empty"));
    }

    #[test]
    fn fetch_uploaded_model_recipient_rejects_invalid_url() {
        let err = fetch_torii_soracloud_uploaded_model_encryption_recipient("not-a-url", None, 5)
            .expect_err("invalid URL must fail");
        assert!(err.to_string().contains("invalid --torii-url"));
    }

    #[test]
    fn fetch_uploaded_model_status_rejects_invalid_url() {
        let err = fetch_torii_soracloud_uploaded_model_status(
            "not-a-url",
            "v1/soracloud/model/upload/status",
            "private_models",
            "1.0.0",
            Some("upload-1"),
            None,
            None,
            None,
            5,
        )
        .expect_err("invalid URL must fail");
        assert!(err.to_string().contains("invalid --torii-url"));
    }

    #[test]
    fn fetch_uploaded_model_status_requires_model_identifier_before_network() {
        let err = fetch_torii_soracloud_uploaded_model_status(
            "http://127.0.0.1:1",
            "v1/soracloud/model/upload/status",
            "private_models",
            "1.0.0",
            None,
            Some(" "),
            None,
            None,
            5,
        )
        .expect_err("missing uploaded-model identifier must fail locally");
        assert!(
            err.to_string()
                .contains("--model-id or --model-name is required")
        );
    }

    #[test]
    fn post_torii_mutation_rejects_invalid_url() {
        let payload = norito::json!({ "noop": true });
        let err =
            post_torii_soracloud_mutation("not-a-url", "v1/soracloud/deploy", &payload, None, 5)
                .expect_err("invalid URL must fail");
        assert!(err.to_string().contains("invalid --torii-url"));
    }

    include!("soracloud/network_auth_tests.rs");

    #[test]
    fn build_soracloud_mutation_auth_headers_rejects_witness_account_mismatch() {
        let mut config = crate::fallback_config();
        let endpoint =
            reqwest::Url::parse("http://127.0.0.1:8080/v1/soracloud/deploy").expect("endpoint");
        let body = br#"{"noop":true}"#;
        let other_account = AccountId::new(soracloud_fixture_key_pair(0x3D).public_key().clone());
        let witness = CanonicalRequestWitnessV1 {
            schema_version: CANONICAL_REQUEST_WITNESS_VERSION_V1,
            subject_account: other_account,
            timestamp_ms: 42,
            nonce: "fixture-witness".to_owned(),
            canonical_request_hash: canonical_network_request_hash(
                &config.network_id,
                &reqwest::Method::POST,
                &endpoint,
                body,
            )
            .expect("bounded canonical witness request hash"),
            signatures: Vec::new(),
        };
        let dir = temp_dir("witness_account_mismatch");
        let witness_path = dir.join("witness.json");
        fs::write(
            &witness_path,
            json::to_vec(&witness).expect("encode witness json"),
        )
        .expect("write witness file");
        config.soracloud_http_witness_file = Some(witness_path);

        let err = build_soracloud_mutation_auth_headers(&config, &endpoint, body)
            .expect_err("mismatched witness account must fail");
        assert!(err.to_string().contains("subject_account"));
    }

    #[test]
    fn build_soracloud_mutation_auth_headers_rejects_witness_hash_mismatch() {
        let mut config = crate::fallback_config();
        let endpoint =
            reqwest::Url::parse("http://127.0.0.1:8080/v1/soracloud/deploy").expect("endpoint");
        let body = br#"{"noop":true}"#;
        let witness = CanonicalRequestWitnessV1 {
            schema_version: CANONICAL_REQUEST_WITNESS_VERSION_V1,
            subject_account: config.account.clone(),
            timestamp_ms: 42,
            nonce: "fixture-witness".to_owned(),
            canonical_request_hash: Hash::new(b"wrong-hash"),
            signatures: Vec::new(),
        };
        let dir = temp_dir("witness_hash_mismatch");
        let witness_path = dir.join("witness.json");
        fs::write(
            &witness_path,
            json::to_vec(&witness).expect("encode witness json"),
        )
        .expect("write witness file");
        config.soracloud_http_witness_file = Some(witness_path);

        let err = build_soracloud_mutation_auth_headers(&config, &endpoint, body)
            .expect_err("mismatched witness hash must fail");
        assert!(err.to_string().contains("canonical_request_hash"));
    }

    #[test]
    fn deploy_requires_torii_url_after_local_simulator_removal() {
        let dir = temp_dir("deploy_requires_torii");
        let container_path = dir.join("container_manifest.json");
        let service_path = dir.join("service_manifest.json");
        let container = fixture_container();
        let mut service = fixture_service();
        service.container.manifest_hash = Hash::new(Encode::encode(&container));
        write_json(&container_path, &container).expect("write container manifest");
        write_json(&service_path, &service).expect("write service manifest");

        let key_pair = soracloud_fixture_key_pair(0x3E);
        let authority = AccountId::new(key_pair.public_key().clone());
        let err = ServiceMutationArgs {
            container: container_path,
            service: service_path,
            initial_configs: None,
            initial_secrets: None,
            torii_url: None,
            api_token: None,
            timeout_secs: 10,
        }
        .run(MutationMode::Deploy, &authority, &key_pair)
        .expect_err("deploy without torii should fail");
        assert!(err.to_string().contains("--torii-url is required"));
    }

    #[test]
    fn deploy_returns_manifest_backed_service_projection() {
        let dir = temp_dir("deploy_service_projection");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "echo_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::HttpService,
            overwrite: false,
        }
        .run()
        .expect("http-service init should succeed");

        let deploy_response = norito::json!({ "tx_instructions": [] });
        let status_payload = mock_control_plane_status_payload(&["echo_console"]);
        let server = MockHttpServer::start(BTreeMap::from([
            (
                "/v1/sorafs/pin/register".to_owned(),
                MockHttpResponse {
                    content_type: "application/json",
                    body: json::to_vec(&norito::json!({ "ok": true }))
                        .expect("encode public discovery pin register response"),
                },
            ),
            (
                "/v1/soracloud/deploy".to_owned(),
                MockHttpResponse {
                    content_type: "application/json",
                    body: json::to_vec(&deploy_response).expect("encode deploy response"),
                },
            ),
            (
                "/v1/soracloud/status".to_owned(),
                MockHttpResponse {
                    content_type: "application/json",
                    body: json::to_vec(&status_payload).expect("encode status response"),
                },
            ),
        ]));

        let key_pair = soracloud_fixture_key_pair(0x20);
        let authority = AccountId::new(key_pair.public_key().clone());
        install_mock_submission_config(&authority, &key_pair);
        let output = ServiceMutationArgs {
            container: dir.join("container_manifest.json"),
            service: dir.join("service_manifest.json"),
            initial_configs: None,
            initial_secrets: None,
            torii_url: Some(server.base_url.clone()),
            api_token: Some("token".to_owned()),
            timeout_secs: 5,
        }
        .run(MutationMode::Deploy, &authority, &key_pair)
        .expect("deploy should succeed");

        assert_eq!(output.service_name, "echo_console");
        assert_eq!(output.mode, "Deploy");
        assert_eq!(output.execution_plane, "HttpService");
        assert_eq!(output.runtime, "Inrou");
        assert_eq!(output.route_path_prefix.as_deref(), Some("/api/v1"));
        assert_eq!(output.lease_volume_count, 2);
        assert_eq!(output.torii_url, server.base_url);
        assert!(output.uses_api_token);
        assert!(output.workspace_dir.contains("deploy_service_projection"));
        assert!(
            output
                .workspace_scripts
                .local_dev
                .as_deref()
                .is_some_and(|path| path.ends_with("dev.sh"))
        );
        assert!(
            output
                .routes
                .iter()
                .any(|route| route.route_kind == "hosted_http_prefix" && route.path == "/api/v1")
        );
        assert_eq!(
            output
                .response
                .get("service_name")
                .and_then(norito::json::Value::as_str),
            Some("echo_console")
        );
        assert_eq!(
            output
                .response
                .get("current_version")
                .and_then(norito::json::Value::as_str),
            Some("1.0.0")
        );
        assert!(
            output
                .notes
                .iter()
                .any(|note| note.contains("live Torii status"))
        );
    }

    #[test]
    fn upgrade_returns_manifest_backed_service_projection() {
        let dir = temp_dir("upgrade_service_projection");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "echo_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::HttpService,
            overwrite: false,
        }
        .run()
        .expect("http-service init should succeed");

        let upgrade_response = norito::json!({ "tx_instructions": [] });
        let status_payload = mock_control_plane_status_payload(&["echo_console"]);
        let server = MockHttpServer::start(BTreeMap::from([
            (
                "/v1/sorafs/pin/register".to_owned(),
                MockHttpResponse {
                    content_type: "application/json",
                    body: json::to_vec(&norito::json!({ "ok": true }))
                        .expect("encode public discovery pin register response"),
                },
            ),
            (
                "/v1/soracloud/upgrade".to_owned(),
                MockHttpResponse {
                    content_type: "application/json",
                    body: json::to_vec(&upgrade_response).expect("encode upgrade response"),
                },
            ),
            (
                "/v1/soracloud/status".to_owned(),
                MockHttpResponse {
                    content_type: "application/json",
                    body: json::to_vec(&status_payload).expect("encode status response"),
                },
            ),
        ]));

        let key_pair = soracloud_fixture_key_pair(0x3F);
        let authority = AccountId::new(key_pair.public_key().clone());
        install_mock_submission_config(&authority, &key_pair);
        let output = ServiceMutationArgs {
            container: dir.join("container_manifest.json"),
            service: dir.join("service_manifest.json"),
            initial_configs: None,
            initial_secrets: None,
            torii_url: Some(server.base_url.clone()),
            api_token: None,
            timeout_secs: 5,
        }
        .run(MutationMode::Upgrade, &authority, &key_pair)
        .expect("upgrade should succeed");

        assert_eq!(output.service_name, "echo_console");
        assert_eq!(output.mode, "Upgrade");
        assert_eq!(output.execution_plane, "HttpService");
        assert_eq!(output.runtime, "Inrou");
        assert_eq!(output.route_path_prefix.as_deref(), Some("/api/v1"));
        assert_eq!(output.lease_volume_count, 2);
        assert_eq!(output.torii_url, server.base_url);
        assert!(!output.uses_api_token);
        assert!(output.workspace_dir.contains("upgrade_service_projection"));
        assert!(
            output
                .workspace_scripts
                .upgrade
                .as_deref()
                .is_some_and(|path| path.ends_with("upgrade.sh"))
        );
        assert!(
            output
                .routes
                .iter()
                .any(|route| route.route_kind == "hosted_http_prefix" && route.path == "/api/v1")
        );
        assert_eq!(
            output
                .response
                .get("service_name")
                .and_then(norito::json::Value::as_str),
            Some("echo_console")
        );
        assert_eq!(
            output
                .response
                .get("current_version")
                .and_then(norito::json::Value::as_str),
            Some("1.0.0")
        );
        assert!(
            output
                .notes
                .iter()
                .any(|note| note.contains("live Torii status"))
        );
    }

    #[test]
    fn init_http_service_template_scaffolds_inrou_service() {
        let dir = temp_dir("http_service_template");
        let output = InitArgs {
            output_dir: dir.clone(),
            service_name: "live_search".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::HttpService,
            overwrite: false,
        }
        .run()
        .expect("http-service init should succeed");

        assert_eq!(output.template, "http-service");
        assert!(dir.join("http-service/app/server.mjs").exists());
        assert!(dir.join("http-service/build.sh").exists());
        assert!(dir.join("http-service/dev.sh").exists());
        assert!(dir.join("dev.sh").exists());
        assert!(dir.join("build-and-sync.sh").exists());
        assert!(dir.join("doctor.sh").exists());
        assert!(dir.join("release.sh").exists());
        assert!(dir.join("deploy.sh").exists());
        assert!(dir.join("upgrade.sh").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;

            assert_eq!(
                fs::metadata(dir.join("http-service/build.sh"))
                    .expect("http-service build.sh metadata")
                    .permissions()
                    .mode()
                    & 0o111,
                0o111
            );
            assert_eq!(
                fs::metadata(dir.join("http-service/dev.sh"))
                    .expect("http-service dev.sh metadata")
                    .permissions()
                    .mode()
                    & 0o111,
                0o111
            );
            assert_eq!(
                fs::metadata(dir.join("dev.sh"))
                    .expect("http-service dev.sh metadata")
                    .permissions()
                    .mode()
                    & 0o111,
                0o111
            );
            assert_eq!(
                fs::metadata(dir.join("build-and-sync.sh"))
                    .expect("http-service build-and-sync.sh metadata")
                    .permissions()
                    .mode()
                    & 0o111,
                0o111
            );
            assert_eq!(
                fs::metadata(dir.join("doctor.sh"))
                    .expect("http-service doctor.sh metadata")
                    .permissions()
                    .mode()
                    & 0o111,
                0o111
            );
            assert_eq!(
                fs::metadata(dir.join("release.sh"))
                    .expect("http-service release.sh metadata")
                    .permissions()
                    .mode()
                    & 0o111,
                0o111
            );
            assert_eq!(
                fs::metadata(dir.join("deploy.sh"))
                    .expect("http-service deploy.sh metadata")
                    .permissions()
                    .mode()
                    & 0o111,
                0o111
            );
            assert_eq!(
                fs::metadata(dir.join("upgrade.sh"))
                    .expect("http-service upgrade.sh metadata")
                    .permissions()
                    .mode()
                    & 0o111,
                0o111
            );
        }

        let readme = fs::read_to_string(dir.join("http-service/README.md"))
            .expect("read http-service readme");
        assert!(readme.contains("runtime = Inrou"));
        assert!(readme.contains("SORACLOUD_LEASE_VOLUME_APP_DATA_DIR"));
        assert!(readme.contains("PersistentRootLeaseVolume"));
        assert!(readme.contains("starter routes `/health` and `/echo`"));
        assert!(readme.contains(
            "iroha soracloud service plan --container ./container_manifest.json --service ./service_manifest.json"
        ));
        assert!(readme.contains("./dev.sh"));
        assert!(readme.contains("./build-and-sync.sh"));
        assert!(readme.contains("IROHA_BIN"));
        assert!(readme.contains("IROHA_MANIFEST_PATH"));
        assert!(readme.contains("IROHA_CARGO_HOME"));
        assert!(readme.contains("IROHA_CARGO_TARGET_DIR"));
        assert!(readme.contains(
            "iroha soracloud service dev --container ./container_manifest.json --service ./service_manifest.json"
        ));
        assert!(readme.contains("wrappers return the same route, handler-count, replica, and"));
        assert!(readme.contains(
            "iroha soracloud service build --container ./container_manifest.json --service ./service_manifest.json"
        ));
        assert!(readme.contains("TORII_URL=http://127.0.0.1:8080 ./deploy.sh"));
        assert!(readme.contains(
            "iroha soracloud service deploy --container ./container_manifest.json --service ./service_manifest.json --torii-url http://127.0.0.1:8080"
        ));
        assert!(readme.contains(
            "iroha soracloud service deploy --container ./container_manifest.json --service ./service_manifest.json --torii-url http://127.0.0.1:8080"
        ));
        assert!(readme.contains(
            "direct `iroha soracloud service deploy` and `upgrade` commands also keep the"
        ));
        assert!(readme.contains("TORII_URL=http://127.0.0.1:8080 ./upgrade.sh"));
        assert!(readme.contains(
            "iroha soracloud service upgrade --container ./container_manifest.json --service ./service_manifest.json --torii-url http://127.0.0.1:8080"
        ));
        assert!(readme.contains(
            "iroha soracloud service upgrade --container ./container_manifest.json --service ./service_manifest.json --torii-url http://127.0.0.1:8080"
        ));
        assert!(readme.contains(
            "iroha soracloud service status --container ./container_manifest.json --service ./service_manifest.json --torii-url http://127.0.0.1:8080"
        ));
        assert!(readme.contains("status` is driven from `--container` plus `--service`"));
        assert!(readme.contains("## Service control-plane commands"));
        assert!(readme.contains("`service_plan` projection that `plan` reports"));
        assert!(readme.contains(
            "iroha soracloud service config-status --container ./container_manifest.json --service ./service_manifest.json --torii-url http://127.0.0.1:8080"
        ));
        assert!(readme.contains(
            "iroha soracloud service secret-status --container ./container_manifest.json --service ./service_manifest.json --torii-url http://127.0.0.1:8080"
        ));
        assert!(readme.contains(
            "iroha soracloud service rollback --container ./container_manifest.json --service ./service_manifest.json --torii-url http://127.0.0.1:8080"
        ));
        assert!(readme.contains("hf deploy"));
        assert!(readme.contains("hf status"));
        assert!(readme.contains("training-job-*"));
        assert!(readme.contains("model artifact-*"));
        assert!(readme.contains("model weight-*"));
        assert!(readme.contains("model upload-encryption-recipient"));
        assert!(readme.contains("model upload-register"));
        assert!(readme.contains("model upload-status"));
        let deploy_sh =
            fs::read_to_string(dir.join("deploy.sh")).expect("read http-service deploy.sh");
        assert!(deploy_sh.contains("soracloud service deploy"));
        assert!(deploy_sh.contains("${BASH_SOURCE[0]}"));
        assert!(!deploy_sh.contains("${{BASH_SOURCE[0]}}"));
        assert!(deploy_sh.contains("IROHA_BIN"));
        assert!(deploy_sh.contains("IROHA_MANIFEST_PATH"));
        assert!(deploy_sh.contains("IROHA_CARGO_HOME"));
        assert!(deploy_sh.contains("IROHA_CARGO_TARGET_DIR"));
        assert!(deploy_sh.contains("exec \"${IROHA_CMD[@]}\""));
        let build_and_sync_sh =
            fs::read_to_string(dir.join("build-and-sync.sh")).expect("read build-and-sync.sh");
        assert!(build_and_sync_sh.contains("IROHA_BIN"));
        assert!(build_and_sync_sh.contains("IROHA_MANIFEST_PATH"));
        assert!(build_and_sync_sh.contains("IROHA_CARGO_HOME"));
        assert!(build_and_sync_sh.contains("IROHA_CARGO_TARGET_DIR"));
        assert!(build_and_sync_sh.contains("\"${IROHA_CMD[@]}\""));
        let doctor_sh =
            fs::read_to_string(dir.join("doctor.sh")).expect("read http-service doctor.sh");
        assert!(doctor_sh.contains("\"$SCRIPT_DIR/build-and-sync.sh\""));
        assert!(doctor_sh.contains("soracloud service plan"));
        assert!(doctor_sh.contains("IROHA_BIN"));
        assert!(doctor_sh.contains("IROHA_MANIFEST_PATH"));
        assert!(doctor_sh.contains("exec \"${IROHA_CMD[@]}\""));
        let release_sh =
            fs::read_to_string(dir.join("release.sh")).expect("read http-service release.sh");
        assert!(release_sh.contains("\"$SCRIPT_DIR/doctor.sh\""));
        assert!(release_sh.contains("soracloud service deploy"));
        assert!(release_sh.contains("IROHA_BIN"));
        assert!(release_sh.contains("IROHA_MANIFEST_PATH"));
        assert!(release_sh.contains("exec \"${IROHA_CMD[@]}\""));
        let upgrade_sh =
            fs::read_to_string(dir.join("upgrade.sh")).expect("read http-service upgrade.sh");
        assert!(upgrade_sh.contains("soracloud service upgrade"));
        assert!(upgrade_sh.contains("\"$SCRIPT_DIR/build-and-sync.sh\""));
        assert!(upgrade_sh.contains("IROHA_BIN"));
        assert!(upgrade_sh.contains("IROHA_MANIFEST_PATH"));
        assert!(upgrade_sh.contains("IROHA_CARGO_HOME"));
        assert!(upgrade_sh.contains("IROHA_CARGO_TARGET_DIR"));
        assert!(upgrade_sh.contains("exec \"${IROHA_CMD[@]}\""));
        if bash_available() {
            run_bash_syntax_check(&dir.join("dev.sh"));
            run_bash_syntax_check(&dir.join("build-and-sync.sh"));
            run_bash_syntax_check(&dir.join("doctor.sh"));
            run_bash_syntax_check(&dir.join("release.sh"));
            run_bash_syntax_check(&dir.join("deploy.sh"));
            run_bash_syntax_check(&dir.join("upgrade.sh"));
        }

        let server = fs::read_to_string(dir.join("http-service/app/server.mjs"))
            .expect("read http-service server");
        assert!(server.contains("/echo"));
        assert!(server.contains("SORACLOUD_LEASE_VOLUME_APP_DATA_DIR"));
        assert!(!server.contains("/search"));
        assert!(!server.contains("/airports/search"));

        let container: SoraContainerManifestV1 =
            load_json(&dir.join("container_manifest.json")).expect("container manifest");
        assert_eq!(container.runtime, SoraContainerRuntimeV1::Inrou);
        assert_eq!(container.bundle_path, "/app/server.mjs");
        assert!(container.inrou.is_some());

        let service: SoraServiceManifestV1 =
            load_json(&dir.join("service_manifest.json")).expect("service manifest");
        assert_eq!(
            service.execution_plane,
            SoraServiceExecutionPlaneV1::HttpService
        );
        assert_eq!(
            service
                .route
                .as_ref()
                .map(|route| route.path_prefix.as_str()),
            Some("/api/v1")
        );
        assert_eq!(service.replicas.get(), 1);
        assert!(service.handlers.is_empty());
        assert_eq!(service.lease_volumes.len(), 2);
        assert_eq!(
            service.lease_volumes[0].kind,
            SoraLeaseVolumeKindV1::PersistentRootLeaseVolume
        );
        assert_eq!(service.lease_volumes[1].volume_name.as_ref(), "app_data");
    }

    #[test]
    fn generated_http_service_scaffold_smoke_serves_health_and_echo() {
        let dir = temp_dir("http_service_smoke");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "echo_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::HttpService,
            overwrite: false,
        }
        .run()
        .expect("http-service init should succeed");

        let server_path = dir.join("http-service/app/server.mjs");
        if !node_available() {
            let server = fs::read_to_string(&server_path).expect("read http-service server");
            assert!(server.contains("/echo"));
            assert!(server.contains("SORACLOUD_LEASE_VOLUME_APP_DATA_DIR"));
            return;
        }

        let harness_path = dir.join("http_service_smoke.mjs");
        let app_data_dir = dir.join("app-data");
        let mut script = TEST_HARNESSES_V1[2].to_owned();
        script = script.replace("__SERVER_PATH__", &js_string_literal(&server_path));
        script = script.replace("__APP_DATA_DIR__", &js_string_literal(&app_data_dir));
        fs::write(&harness_path, script).expect("write http-service smoke harness");
        run_node_harness(&harness_path);
    }

    #[test]
    fn local_plan_http_service_reports_workspace_scripts_and_hosted_runtime() {
        let dir = temp_dir("http_service_local_plan");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "echo_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::HttpService,
            overwrite: false,
        }
        .run()
        .expect("http-service init should succeed");

        let output = LocalPlanArgs {
            container: dir.join("container_manifest.json"),
            service: dir.join("service_manifest.json"),
        }
        .run()
        .expect("plan should succeed");

        assert_eq!(output.service_name, "echo_console");
        assert_eq!(output.execution_plane, "HttpService");
        assert_eq!(output.runtime, "Inrou");
        assert_eq!(output.route_path_prefix.as_deref(), Some("/api/v1"));
        assert_eq!(output.replica_count, 1);
        assert_eq!(output.lease_volume_count, 2);
        assert_eq!(output.handler_count, 0);
        assert!(output.workspace_dir.contains("http_service_local_plan"));
        assert!(
            output
                .workspace_scripts
                .local_dev
                .as_deref()
                .is_some_and(|path| path.ends_with("dev.sh"))
        );
        assert!(
            output
                .workspace_scripts
                .build_and_sync
                .as_deref()
                .is_some_and(|path| path.ends_with("build-and-sync.sh"))
        );
        assert!(
            output
                .workspace_scripts
                .deploy
                .as_deref()
                .is_some_and(|path| path.ends_with("deploy.sh"))
        );
        assert!(
            output
                .workspace_scripts
                .upgrade
                .as_deref()
                .is_some_and(|path| path.ends_with("upgrade.sh"))
        );
        assert!(
            output
                .routes
                .iter()
                .any(|route| route.route_kind == "hosted_http_prefix" && route.path == "/api/v1")
        );
        assert!(
            output
                .notes
                .iter()
                .any(|note| note.contains("hosted HttpService + Inrou"))
        );
    }

    #[test]
    fn local_plan_single_api_service_reports_deterministic_handler_routes() {
        let dir = temp_dir("single_api_service_local_plan");
        AppInitArgs {
            output_dir: dir.clone(),
            app_name: "travel_ops".to_owned(),
            app_version: "1.0.0".to_owned(),
            template: AppInitTemplate::SingleApi,
            existing_repo: false,
            public_host: None,
            static_site_dist_dir: None,
            overwrite: false,
        }
        .run()
        .expect("single-api init should succeed");

        let output = LocalPlanArgs {
            container: dir.join("services/api/container_manifest.json"),
            service: dir.join("services/api/service_manifest.json"),
        }
        .run()
        .expect("plan should succeed");

        assert_eq!(output.service_name, "travel-ops_api");
        assert_eq!(output.execution_plane, "DeterministicService");
        assert_eq!(output.runtime, "Ivm");
        assert_eq!(output.route_path_prefix.as_deref(), Some("/api"));
        assert_eq!(output.handler_count, 1);
        assert_eq!(output.state_binding_count, 0);
        assert_eq!(output.lease_volume_count, 0);
        assert!(output.workspace_dir.contains("services/api"));
        assert!(
            output
                .workspace_scripts
                .local_dev
                .as_deref()
                .is_some_and(|path| path.ends_with("dev.sh"))
        );
        assert_eq!(output.workspace_scripts.build_and_sync, None);
        assert_eq!(output.workspace_scripts.deploy, None);
        assert_eq!(output.workspace_scripts.upgrade, None);
        assert!(
            output
                .routes
                .iter()
                .any(|route| route.route_kind == "service_prefix" && route.path == "/api")
        );
        assert!(output.routes.iter().any(|route| {
            route.route_kind == "handler"
                && route.handler_name.as_deref() == Some("healthz")
                && route.path == "/api/healthz"
                && route.handler_class.as_deref() == Some("Query")
        }));
        assert!(
            output
                .notes
                .iter()
                .any(|note| note.contains("deterministic IVM"))
        );
    }

    #[test]
    fn local_dev_http_service_dry_run_reports_manifest_adjacent_script() {
        let dir = temp_dir("http_service_local_dev_dry_run");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "echo_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::HttpService,
            overwrite: false,
        }
        .run()
        .expect("http-service init should succeed");

        let output = LocalDevArgs {
            container: dir.join("container_manifest.json"),
            service: dir.join("service_manifest.json"),
            dry_run: true,
        }
        .run()
        .expect("dev dry-run should succeed");

        assert_eq!(output.mode, "dry_run");
        assert_eq!(output.execution_plane, "HttpService");
        assert_eq!(output.runtime, "Inrou");
        assert_eq!(output.command, vec!["./dev.sh".to_owned()]);
        assert!(output.script_path.ends_with("dev.sh"));
        assert!(
            output
                .working_dir
                .contains("http_service_local_dev_dry_run")
        );
        assert_eq!(output.route_path_prefix.as_deref(), Some("/api/v1"));
        assert_eq!(output.replica_count, 1);
        assert_eq!(output.lease_volume_count, 2);
        assert!(
            output
                .workspace_scripts
                .local_dev
                .as_deref()
                .is_some_and(|path| path.ends_with("dev.sh"))
        );
        assert!(
            output
                .routes
                .iter()
                .any(|route| route.route_kind == "hosted_http_prefix" && route.path == "/api/v1")
        );
        assert!(
            output
                .notes
                .iter()
                .any(|note| note.contains("hosted HttpService + Inrou"))
        );
    }

    #[test]
    fn local_dev_http_service_executes_manifest_adjacent_script() {
        if !bash_available() {
            return;
        }

        let dir = temp_dir("http_service_local_dev_run");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "echo_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::HttpService,
            overwrite: false,
        }
        .run()
        .expect("http-service init should succeed");

        let local_dev_script = dir.join("dev.sh");
        fs::write(&local_dev_script, STATIC_ASSETS_V1[0]).expect("write dev script");
        mark_template_file_executable(&local_dev_script).expect("mark dev executable");

        let output = LocalDevArgs {
            container: dir.join("container_manifest.json"),
            service: dir.join("service_manifest.json"),
            dry_run: false,
        }
        .run()
        .expect("dev execution should succeed");

        assert_eq!(output.mode, "completed");
        assert_eq!(output.execution_plane, "HttpService");
        assert_eq!(output.runtime, "Inrou");
        assert_eq!(output.route_path_prefix.as_deref(), Some("/api/v1"));
        assert!(
            output
                .workspace_scripts
                .build_and_sync
                .as_deref()
                .is_some_and(|path| path.ends_with("build-and-sync.sh"))
        );
        assert_eq!(output.command, vec!["./dev.sh".to_owned()]);
        assert!(
            dir.join("http-service-dev-ran.txt").exists(),
            "dev command should run the manifest-adjacent script"
        );
    }

    #[test]
    fn local_dev_http_service_treats_interrupt_exit_as_successful_session_end() {
        if !bash_available() {
            return;
        }

        let dir = temp_dir("http_service_local_dev_interrupt");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "echo_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::HttpService,
            overwrite: false,
        }
        .run()
        .expect("http-service init should succeed");

        let local_dev_script = dir.join("dev.sh");
        fs::write(&local_dev_script, STATIC_ASSETS_V1[1]).expect("write interrupting dev script");
        mark_template_file_executable(&local_dev_script).expect("mark dev executable");

        let output = LocalDevArgs {
            container: dir.join("container_manifest.json"),
            service: dir.join("service_manifest.json"),
            dry_run: false,
        }
        .run()
        .expect("interrupt status 130 should be treated as a successful dev stop");

        assert_eq!(output.mode, "interrupted");
        assert_eq!(output.exit_status, Some(130));
        assert_eq!(output.route_path_prefix.as_deref(), Some("/api/v1"));
        assert!(
            output
                .workspace_scripts
                .upgrade
                .as_deref()
                .is_some_and(|path| path.ends_with("upgrade.sh"))
        );
        assert!(
            output
                .notes
                .iter()
                .any(|note| note.contains("interactive interrupt"))
        );
    }

    #[test]
    fn build_and_sync_http_service_executes_manifest_adjacent_script() {
        if !bash_available() {
            return;
        }

        let dir = temp_dir("http_service_build_and_sync_run");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "echo_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::HttpService,
            overwrite: false,
        }
        .run()
        .expect("http-service init should succeed");

        let build_and_sync_script = dir.join("build-and-sync.sh");
        fs::write(&build_and_sync_script, STATIC_ASSETS_V1[2])
            .expect("write build-and-sync script");
        mark_template_file_executable(&build_and_sync_script)
            .expect("mark build-and-sync executable");

        let output = BuildAndSyncArgs {
            container: dir.join("container_manifest.json"),
            service: dir.join("service_manifest.json"),
            dry_run: false,
        }
        .run()
        .expect("build-and-sync execution should succeed");

        assert_eq!(output.mode, "completed");
        assert_eq!(output.execution_plane, "HttpService");
        assert_eq!(output.runtime, "Inrou");
        assert_eq!(output.route_path_prefix.as_deref(), Some("/api/v1"));
        assert_eq!(output.lease_volume_count, 2);
        assert!(
            output
                .workspace_scripts
                .deploy
                .as_deref()
                .is_some_and(|path| path.ends_with("deploy.sh"))
        );
        assert_eq!(output.command, vec!["./build-and-sync.sh".to_owned()]);
        assert!(
            dir.join("http-service-build-and-sync-ran.txt").exists(),
            "build-and-sync command should run the manifest-adjacent script"
        );
        assert!(
            output
                .notes
                .iter()
                .any(|note| note.contains("build-and-sync completed"))
        );
    }

    #[test]
    fn deploy_workspace_http_service_dry_run_reports_manifest_adjacent_script() {
        let dir = temp_dir("http_service_deploy_workspace_dry_run");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "echo_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::HttpService,
            overwrite: false,
        }
        .run()
        .expect("http-service init should succeed");

        let output = WorkspaceMutationArgs {
            container: dir.join("container_manifest.json"),
            service: dir.join("service_manifest.json"),
            initial_configs: None,
            initial_secrets: None,
            torii_url: Some("http://127.0.0.1:8080".to_owned()),
            api_token: Some("token".to_owned()),
            timeout_secs: 37,
            dry_run: true,
        }
        .run(MutationMode::Deploy)
        .expect("deploy dry-run should succeed");

        assert_eq!(output.mode, "dry_run");
        assert_eq!(output.script_name, "deploy.sh");
        assert_eq!(output.execution_plane, "HttpService");
        assert_eq!(output.runtime, "Inrou");
        assert_eq!(output.torii_url, "http://127.0.0.1:8080");
        assert!(output.uses_api_token);
        assert_eq!(output.route_path_prefix.as_deref(), Some("/api/v1"));
        assert_eq!(output.state_binding_count, 0);
        assert_eq!(output.lease_volume_count, 2);
        assert!(
            output
                .workspace_scripts
                .deploy
                .as_deref()
                .is_some_and(|path| path.ends_with("deploy.sh"))
        );
        assert_eq!(
            output.command,
            vec![
                "./deploy.sh".to_owned(),
                "--timeout-secs".to_owned(),
                "37".to_owned(),
            ]
        );
        assert!(output.script_path.ends_with("deploy.sh"));
        assert!(
            output
                .notes
                .iter()
                .any(|note| note.contains("exporting TORII_URL"))
        );
    }

    #[test]
    fn deploy_workspace_http_service_executes_manifest_adjacent_script() {
        if !bash_available() {
            return;
        }

        let dir = temp_dir("http_service_deploy_workspace_run");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "echo_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::HttpService,
            overwrite: false,
        }
        .run()
        .expect("http-service init should succeed");

        let configs_path = dir.join("materials").join("configs.json");
        let secrets_path = dir.join("materials").join("secrets.json");
        fs::create_dir_all(configs_path.parent().expect("materials parent"))
            .expect("create materials dir");
        fs::write(&configs_path, "{}").expect("write configs");
        fs::write(&secrets_path, "{}").expect("write secrets");
        let resolved_configs = fs::canonicalize(&configs_path).expect("canonicalize configs");
        let resolved_secrets = fs::canonicalize(&secrets_path).expect("canonicalize secrets");

        let deploy_script = dir.join("deploy.sh");
        fs::write(&deploy_script, STATIC_ASSETS_V1[3]).expect("write deploy script");
        mark_template_file_executable(&deploy_script).expect("mark deploy executable");

        let output = WorkspaceMutationArgs {
            container: dir.join("container_manifest.json"),
            service: dir.join("service_manifest.json"),
            initial_configs: Some(configs_path),
            initial_secrets: Some(secrets_path),
            torii_url: Some("http://127.0.0.1:8080".to_owned()),
            api_token: Some("top-secret".to_owned()),
            timeout_secs: 27,
            dry_run: false,
        }
        .run(MutationMode::Deploy)
        .expect("deploy execution should succeed");

        assert_eq!(output.mode, "completed");
        assert_eq!(output.exit_status, Some(0));
        assert_eq!(output.script_name, "deploy.sh");
        assert_eq!(output.execution_plane, "HttpService");
        assert_eq!(output.runtime, "Inrou");
        assert_eq!(output.torii_url, "http://127.0.0.1:8080");
        assert!(output.uses_api_token);
        assert_eq!(output.route_path_prefix.as_deref(), Some("/api/v1"));
        assert!(
            output
                .workspace_scripts
                .local_dev
                .as_deref()
                .is_some_and(|path| path.ends_with("dev.sh"))
        );
        assert_eq!(
            fs::read_to_string(dir.join("deploy-torii.txt")).expect("read deploy torii"),
            "http://127.0.0.1:8080"
        );
        assert_eq!(
            fs::read_to_string(dir.join("deploy-token.txt")).expect("read deploy token"),
            "top-secret"
        );
        let args = fs::read_to_string(dir.join("deploy-args.txt")).expect("read deploy args");
        assert!(args.contains("--initial-configs"));
        assert!(args.contains(resolved_configs.to_string_lossy().as_ref()));
        assert!(args.contains("--initial-secrets"));
        assert!(args.contains(resolved_secrets.to_string_lossy().as_ref()));
        assert!(args.contains("--timeout-secs"));
        assert!(args.contains("27"));
        assert!(
            output
                .notes
                .iter()
                .any(|note| note.contains("deploy completed"))
        );
    }

    #[test]
    fn upgrade_workspace_http_service_executes_manifest_adjacent_script() {
        if !bash_available() {
            return;
        }

        let dir = temp_dir("http_service_upgrade_workspace_run");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "echo_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::HttpService,
            overwrite: false,
        }
        .run()
        .expect("http-service init should succeed");

        let upgrade_script = dir.join("upgrade.sh");
        fs::write(&upgrade_script, STATIC_ASSETS_V1[4]).expect("write upgrade script");
        mark_template_file_executable(&upgrade_script).expect("mark upgrade executable");

        let output = WorkspaceMutationArgs {
            container: dir.join("container_manifest.json"),
            service: dir.join("service_manifest.json"),
            initial_configs: None,
            initial_secrets: None,
            torii_url: Some("http://127.0.0.1:8080".to_owned()),
            api_token: None,
            timeout_secs: 19,
            dry_run: false,
        }
        .run(MutationMode::Upgrade)
        .expect("upgrade execution should succeed");

        assert_eq!(output.mode, "completed");
        assert_eq!(output.exit_status, Some(0));
        assert_eq!(output.script_name, "upgrade.sh");
        assert_eq!(output.route_path_prefix.as_deref(), Some("/api/v1"));
        assert!(
            output
                .workspace_scripts
                .upgrade
                .as_deref()
                .is_some_and(|path| path.ends_with("upgrade.sh"))
        );
        assert_eq!(
            fs::read_to_string(dir.join("upgrade-torii.txt")).expect("read upgrade torii"),
            "http://127.0.0.1:8080"
        );
        let args = fs::read_to_string(dir.join("upgrade-args.txt")).expect("read upgrade args");
        assert!(args.contains("--timeout-secs"));
        assert!(args.contains("19"));
        assert!(
            output
                .notes
                .iter()
                .any(|note| note.contains("upgrade completed"))
        );
    }

    #[test]
    fn init_site_template_scaffolds_vue_and_sorafs_workflow() {
        let dir = temp_dir("site_template");
        let output = InitArgs {
            output_dir: dir.clone(),
            service_name: "docs_portal".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::Site,
            overwrite: false,
        }
        .run()
        .expect("site init should succeed");

        assert_eq!(output.template, "site");
        assert!(!dir.join("registry.json").exists());
        assert!(dir.join("site/package.json").exists());
        assert!(dir.join("site/src/App.vue").exists());

        let readme = fs::read_to_string(dir.join("site/README.md")).expect("read site readme");
        assert!(readme.contains("iroha app sorafs toolkit pack"));
        assert!(readme.contains("alias-namespace soradns"));

        let container: SoraContainerManifestV1 =
            load_json(&dir.join("container_manifest.json")).expect("container manifest");
        assert_eq!(container.runtime, SoraContainerRuntimeV1::Ivm);
        let service: SoraServiceManifestV1 =
            load_json(&dir.join("service_manifest.json")).expect("service manifest");
        assert_eq!(
            service
                .route
                .as_ref()
                .map(|route| route.path_prefix.as_str()),
            Some("/")
        );
        assert_eq!(service.handlers.len(), 1);
        assert_eq!(service.handlers[0].handler_name.as_ref(), "assets");
        assert_eq!(service.handlers[0].class, SoraServiceHandlerClassV1::Asset);
        assert_eq!(service.artifacts.len(), 1);
        assert_eq!(service.artifacts[0].kind, SoraArtifactKindV1::StaticAsset);
        assert_eq!(
            service.artifacts[0].handler_name.as_ref().map(Name::as_ref),
            Some("assets")
        );
    }

    #[test]
    fn init_webapp_template_scaffolds_frontend_and_api() {
        let dir = temp_dir("webapp_template");
        let output = InitArgs {
            output_dir: dir.clone(),
            service_name: "agent_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::Webapp,
            overwrite: false,
        }
        .run()
        .expect("webapp init should succeed");

        assert_eq!(output.template, "webapp");
        assert!(dir.join("webapp/frontend/package.json").exists());
        assert!(dir.join("webapp/api/server.mjs").exists());

        let api = fs::read_to_string(dir.join("webapp/api/server.mjs")).expect("read api file");
        assert!(api.contains("/api/auth/challenge"));
        assert!(api.contains("/api/auth/login"));
        assert!(api.contains("/api/auth/logout"));
        assert!(api.contains("/api/auth/me"));
        assert!(api.contains("AUTH_CHALLENGE_REPLAYED"));
        assert!(
            !api.contains("verifyChainIdentity"),
            "placeholder auth stub must be removed from webapp scaffold"
        );
        assert!(
            !api.contains("TODO"),
            "placeholder TODO markers must be removed from webapp scaffold auth"
        );

        let readme = fs::read_to_string(dir.join("webapp/README.md")).expect("read webapp readme");
        assert!(readme.contains("SESSION_HMAC_KEY"));
        assert!(readme.contains("AUTH_SESSION_TTL_SECS"));
        assert!(readme.contains("AUTH_CHALLENGE_TTL_SECS"));
        assert!(readme.contains("AUTH_CAPABILITY_MAP_JSON"));
        assert!(readme.contains("AUTH_REQUIRE_EXTERNAL_SHARED_STATE"));
        assert!(readme.contains("PUBLIC_BASE_URL"));

        let service: SoraServiceManifestV1 =
            load_json(&dir.join("service_manifest.json")).expect("service manifest");
        assert_eq!(
            service
                .route
                .as_ref()
                .map(|route| route.path_prefix.as_str()),
            Some("/api")
        );
        assert!(
            service
                .state_bindings
                .iter()
                .any(|binding| binding.key_prefix == "/state/auth/challenges")
        );
        assert!(
            service
                .state_bindings
                .iter()
                .any(|binding| binding.key_prefix == "/state/auth/sessions")
        );
        assert_eq!(service.handlers.len(), 2);
        assert_eq!(service.handlers[0].class, SoraServiceHandlerClassV1::Query);
        assert_eq!(service.handlers[1].class, SoraServiceHandlerClassV1::Update);
        assert_eq!(
            service.handlers[1]
                .mailbox
                .as_ref()
                .map(|mailbox| mailbox.queue_name.as_ref()),
            Some("updates")
        );
        assert_eq!(service.artifacts.len(), 1);
        assert_eq!(service.artifacts[0].kind, SoraArtifactKindV1::Journal);
        assert_eq!(
            service.artifacts[0].handler_name.as_ref().map(Name::as_ref),
            Some("update")
        );
    }

    #[test]
    fn init_pii_app_template_scaffolds_private_policy_workflows() {
        let dir = temp_dir("pii_app_template");
        let output = InitArgs {
            output_dir: dir.clone(),
            service_name: "clinic_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::PiiApp,
            overwrite: false,
        }
        .run()
        .expect("pii-app init should succeed");

        assert_eq!(output.template, "pii-app");
        assert!(dir.join("pii-app/frontend/package.json").exists());
        assert!(dir.join("pii-app/api/server.mjs").exists());
        assert!(
            dir.join("pii-app/policy/consent_policy_template.json")
                .exists()
        );
        assert!(
            dir.join("pii-app/policy/retention_policy_template.json")
                .exists()
        );
        assert!(
            dir.join("pii-app/policy/deletion_workflow_template.json")
                .exists()
        );

        let readme = fs::read_to_string(dir.join("pii-app/README.md")).expect("read pii readme");
        assert!(readme.contains("consent_policy_template.json"));
        assert!(readme.contains("retention_policy_template.json"));
        assert!(readme.contains("deletion_workflow_template.json"));
        assert!(readme.contains("AUTH_CAPABILITY_MAP_JSON"));
        assert!(readme.contains("AUTH_REQUIRE_EXTERNAL_SHARED_STATE"));

        let api = fs::read_to_string(dir.join("pii-app/api/server.mjs")).expect("read api file");
        assert!(api.contains("/pii/api/auth/challenge"));
        assert!(api.contains("/pii/api/auth/login"));
        assert!(api.contains("requireAuthenticatedSession"));
        assert!(api.contains("pii.records.read"));
        assert!(api.contains("pii.consent.grant"));
        assert!(api.contains("pii.consent.revoke"));
        assert!(api.contains("pii.records.retention.sweep"));
        assert!(api.contains("pii.records.delete"));
        assert!(
            !api.contains("verifyChainIdentity"),
            "placeholder auth stub must be removed from pii-app scaffold"
        );
        assert!(
            !api.contains("TODO"),
            "placeholder TODO markers must be removed from pii-app scaffold auth"
        );

        let service: SoraServiceManifestV1 =
            load_json(&dir.join("service_manifest.json")).expect("service manifest");
        assert_eq!(
            service
                .route
                .as_ref()
                .map(|route| route.path_prefix.as_str()),
            Some("/pii/api")
        );
        assert!(
            service.state_bindings.iter().any(|binding| {
                binding.binding_name.as_ref() == "pii_records"
                    && binding.encryption == SoraStateEncryptionV1::FheCiphertext
                    && binding.key_prefix == "/state/pii/records"
            }),
            "pii_records private binding missing from pii-app template"
        );
        assert!(
            service.state_bindings.iter().any(|binding| {
                binding.binding_name.as_ref() == "pii_consent_events"
                    && binding.key_prefix == "/state/pii/consent"
            }),
            "pii_consent_events binding missing from pii-app template"
        );
        assert!(
            service
                .state_bindings
                .iter()
                .any(|binding| binding.key_prefix == "/state/auth/challenges"),
            "auth challenge shared binding missing from pii-app template"
        );
        assert!(
            service
                .state_bindings
                .iter()
                .any(|binding| binding.key_prefix == "/state/auth/sessions"),
            "auth session shared binding missing from pii-app template"
        );
        assert_eq!(service.handlers.len(), 3);
        assert_eq!(service.handlers[0].class, SoraServiceHandlerClassV1::Query);
        assert_eq!(service.handlers[1].class, SoraServiceHandlerClassV1::Update);
        assert_eq!(
            service.handlers[1]
                .mailbox
                .as_ref()
                .map(|mailbox| mailbox.queue_name.as_ref()),
            Some("updates")
        );
        assert_eq!(
            service.handlers[2].class,
            SoraServiceHandlerClassV1::PrivateUpdate
        );
        assert_eq!(
            service.handlers[2]
                .mailbox
                .as_ref()
                .map(|mailbox| mailbox.queue_name.as_ref()),
            Some("private_updates")
        );
        assert_eq!(service.artifacts.len(), 2);
        assert_eq!(service.artifacts[0].kind, SoraArtifactKindV1::Journal);
        assert_eq!(service.artifacts[1].kind, SoraArtifactKindV1::Checkpoint);
    }

    #[test]
    fn app_init_single_api_template_scaffolds_admissible_root_binding_service() {
        let dir = temp_dir("single_api_template");
        let output = AppInitArgs {
            output_dir: dir.clone(),
            app_name: "travel_ops".to_owned(),
            app_version: "1.0.0".to_owned(),
            template: AppInitTemplate::SingleApi,
            existing_repo: false,
            public_host: None,
            static_site_dist_dir: None,
            overwrite: false,
        }
        .run()
        .expect("single-api init should succeed");

        assert_eq!(output.template, "single-api");
        assert!(dir.join("web/package.json").exists());
        assert!(dir.join("web/src/App.vue").exists());
        assert!(dir.join("services/api/contract/api_service.ko").exists());
        assert!(dir.join("services/api/dev-server.mjs").exists());
        assert!(dir.join("services/api/dev.sh").exists());
        assert!(dir.join("services/api/build.sh").exists());
        assert!(dir.join("services/api/verify-build.sh").exists());
        assert!(dir.join("dev.sh").exists());
        assert!(dir.join("build-and-sync.sh").exists());
        assert!(dir.join("deploy.sh").exists());
        assert!(dir.join("upgrade.sh").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;

            assert_eq!(
                fs::metadata(dir.join("services/api/dev.sh"))
                    .expect("single-api dev.sh metadata")
                    .permissions()
                    .mode()
                    & 0o111,
                0o111
            );
            assert_eq!(
                fs::metadata(dir.join("services/api/build.sh"))
                    .expect("single-api build.sh metadata")
                    .permissions()
                    .mode()
                    & 0o111,
                0o111
            );
            assert_eq!(
                fs::metadata(dir.join("services/api/verify-build.sh"))
                    .expect("single-api verify-build.sh metadata")
                    .permissions()
                    .mode()
                    & 0o111,
                0o111
            );
            assert_eq!(
                fs::metadata(dir.join("dev.sh"))
                    .expect("single-api dev.sh metadata")
                    .permissions()
                    .mode()
                    & 0o111,
                0o111
            );
            assert_eq!(
                fs::metadata(dir.join("build-and-sync.sh"))
                    .expect("single-api build-and-sync.sh metadata")
                    .permissions()
                    .mode()
                    & 0o111,
                0o111
            );
            assert_eq!(
                fs::metadata(dir.join("deploy.sh"))
                    .expect("single-api deploy.sh metadata")
                    .permissions()
                    .mode()
                    & 0o111,
                0o111
            );
            assert_eq!(
                fs::metadata(dir.join("upgrade.sh"))
                    .expect("single-api upgrade.sh metadata")
                    .permissions()
                    .mode()
                    & 0o111,
                0o111
            );
        }
        assert!(
            output
                .template_artifacts
                .iter()
                .any(|path| path.ends_with("services/api/build.sh"))
        );

        let manifest: SoracloudAppManifestV1 =
            load_json(&dir.join("app_manifest.json")).expect("app manifest");
        assert_eq!(
            manifest
                .static_site
                .as_ref()
                .map(|site| site.publish_mode.as_str()),
            Some(APP_STATIC_SITE_PUBLISH_MODE_ROOT_BINDING)
        );
        assert_eq!(manifest.services.len(), 1);
        assert_eq!(
            manifest.services[0].bundle_file.as_deref(),
            Some("services/api/build/api-service.to")
        );

        let container: SoraContainerManifestV1 =
            load_json(&dir.join("services/api/container_manifest.json")).expect("container");
        let service: SoraServiceManifestV1 =
            load_json(&dir.join("services/api/service_manifest.json")).expect("service");
        assert_eq!(container.runtime, SoraContainerRuntimeV1::Ivm);
        assert_eq!(
            service.execution_plane,
            SoraServiceExecutionPlaneV1::DeterministicService
        );
        assert_eq!(
            service
                .route
                .as_ref()
                .map(|route| route.path_prefix.as_str()),
            Some("/api")
        );
        assert_eq!(service.handlers.len(), 1);
        assert_eq!(service.handlers[0].handler_name.as_ref(), "healthz");
        assert_eq!(service.handlers[0].class, SoraServiceHandlerClassV1::Query);
        assert_eq!(service.handlers[0].route_path.as_deref(), Some("/healthz"));
        assert_eq!(
            service.handlers[0].certified_response,
            SoraCertifiedResponsePolicyV1::AuditReceipt
        );

        let frontend_app =
            fs::read_to_string(dir.join("web/src/App.vue")).expect("read single-api frontend");
        assert!(frontend_app.contains("fetch(\"/api/healthz\")"));
        let frontend_vite =
            fs::read_to_string(dir.join("web/vite.config.ts")).expect("read single-api vite");
        assert!(frontend_vite.contains("SORACLOUD_SINGLE_API_DEV_PROXY_TARGET"));
        assert!(frontend_vite.contains("\"/api\""));

        let contract = fs::read_to_string(dir.join("services/api/contract/api_service.ko"))
            .expect("read single-api contract");
        assert!(contract.contains("seiyaku travel_ops_api_service {"));
        assert!(contract.contains("view fn serve_healthz"));
        let dev_server = fs::read_to_string(dir.join("services/api/dev-server.mjs"))
            .expect("read single-api dev server");
        assert!(dev_server.contains("/api/healthz"));
        assert!(dev_server.contains("local_dev_shim"));

        let api_readme = fs::read_to_string(dir.join("services/api/README.md"))
            .expect("read single-api api readme");
        assert!(api_readme.contains("./dev.sh"));
        assert!(api_readme.contains("./verify-build.sh"));
        assert!(api_readme.contains("koto build"));

        let readme = fs::read_to_string(dir.join("README.md")).expect("read single-api readme");
        assert!(readme.contains("./dev.sh"));
        assert!(readme.contains("./build-and-sync.sh"));
        assert!(readme.contains("IROHA_BIN"));
        assert!(readme.contains("IROHA_MANIFEST_PATH"));
        assert!(readme.contains("IROHA_CARGO_HOME"));
        assert!(readme.contains("IROHA_CARGO_TARGET_DIR"));
        assert!(readme.contains("app dev --manifest ./app_manifest.json"));
        assert!(readme.contains("app build --manifest ./app_manifest.json"));
        assert!(readme.contains("app doctor --manifest ./app_manifest.json"));
        assert!(readme.contains("app release --manifest ./app_manifest.json"));
        assert!(readme.contains("TORII_URL=http://127.0.0.1:8080 ./deploy.sh"));
        assert!(readme.contains(
            "iroha soracloud app deploy --manifest ./app_manifest.json --torii-url http://127.0.0.1:8080"
        ));
        assert!(readme.contains("TORII_URL=http://127.0.0.1:8080 ./upgrade.sh"));
        assert!(readme.contains(
            "iroha soracloud app upgrade --manifest ./app_manifest.json --torii-url http://127.0.0.1:8080"
        ));
        assert!(readme.contains("https://travel-ops.sora/api/healthz"));
        assert!(readme.contains("./verify-build.sh"));
        assert!(readme.contains("app plan --manifest ./app_manifest.json"));
        assert!(readme.contains("workspace_dir"));
        assert!(readme.contains("workspace_scripts"));
        assert!(readme.contains("root `hostname`"));
        assert!(readme.contains("child service scripts"));
        assert!(readme.contains(
            "iroha soracloud app status --manifest ./app_manifest.json --torii-url http://127.0.0.1:8080"
        ));
        assert!(readme.contains("Torii control-plane status"));
        assert!(readme.contains("publish projection"));
        assert!(readme.contains("top-level `routes` split"));
        assert!(readme.contains("root `manifest_path`"));
        assert!(readme.contains("root `workspace_scripts`"));
        assert!(readme.contains("services/api/container_manifest.json"));
        assert!(readme.contains("services/api/service_manifest.json"));
        assert!(readme.contains("attach the same local `service_plan` projection"));
        let upgrade_sh =
            fs::read_to_string(dir.join("upgrade.sh")).expect("read single-api upgrade.sh");
        assert!(upgrade_sh.contains("soracloud app upgrade"));
        assert!(upgrade_sh.contains("\"$SCRIPT_DIR/build-and-sync.sh\""));
        assert!(upgrade_sh.contains("IROHA_BIN"));
        assert!(upgrade_sh.contains("IROHA_MANIFEST_PATH"));
        assert!(upgrade_sh.contains("IROHA_CARGO_HOME"));
        assert!(upgrade_sh.contains("IROHA_CARGO_TARGET_DIR"));
        assert!(upgrade_sh.contains("exec \"${IROHA_CMD[@]}\""));
        let build_and_sync_sh =
            fs::read_to_string(dir.join("build-and-sync.sh")).expect("read build-and-sync.sh");
        assert!(build_and_sync_sh.contains("IROHA_BIN"));
        assert!(build_and_sync_sh.contains("IROHA_MANIFEST_PATH"));
        assert!(build_and_sync_sh.contains("IROHA_CARGO_HOME"));
        assert!(build_and_sync_sh.contains("IROHA_CARGO_TARGET_DIR"));
        assert!(build_and_sync_sh.contains("\"${IROHA_CMD[@]}\""));
        if bash_available() {
            run_bash_syntax_check(&dir.join("dev.sh"));
            run_bash_syntax_check(&dir.join("build-and-sync.sh"));
            run_bash_syntax_check(&dir.join("deploy.sh"));
            run_bash_syntax_check(&dir.join("upgrade.sh"));
        }

        let bundle = SoraDeploymentBundleV1 {
            schema_version: SORA_DEPLOYMENT_BUNDLE_VERSION_V1,
            container,
            service,
        };
        bundle
            .validate_for_admission()
            .expect("single-api scaffold should be admissible");
    }

    #[test]
    fn generated_single_api_dev_server_smoke_serves_healthz() {
        let dir = temp_dir("single_api_dev_smoke");
        AppInitArgs {
            output_dir: dir.clone(),
            app_name: "travel_ops".to_owned(),
            app_version: "1.0.0".to_owned(),
            template: AppInitTemplate::SingleApi,
            existing_repo: false,
            public_host: None,
            static_site_dist_dir: None,
            overwrite: false,
        }
        .run()
        .expect("single-api init should succeed");

        let server_path = dir.join("services/api/dev-server.mjs");
        if !node_available() {
            let server = fs::read_to_string(&server_path).expect("read single-api dev server");
            assert!(server.contains("/api/healthz"));
            assert!(server.contains("local_dev_shim"));
            return;
        }

        let harness_path = dir.join("single_api_dev_smoke.mjs");
        let mut script = TEST_HARNESSES_V1[3].to_owned();
        script = script.replace("__SERVER_PATH__", &js_string_literal(&server_path));
        fs::write(&harness_path, script).expect("write single-api dev smoke harness");
        run_node_harness(&harness_path);
    }

    #[test]
    fn normalized_contract_identifier_rewrites_dns_labels_into_koto_safe_names() {
        assert_eq!(normalized_contract_identifier("travel-ops"), "travel_ops");
        assert_eq!(normalized_contract_identifier("travel ops"), "travel_ops");
        assert_eq!(
            normalized_contract_identifier("9lives-api"),
            "sora_9lives_api"
        );
        assert_eq!(normalized_contract_identifier("---"), "sora_contract");
    }

    #[test]
    fn app_init_split_app_template_scaffolds_live_and_vault_services() {
        let dir = temp_dir("split_app_template");
        let output = AppInitArgs {
            output_dir: dir.clone(),
            app_name: "travel_ops".to_owned(),
            app_version: "1.0.0".to_owned(),
            template: AppInitTemplate::SplitApp,
            existing_repo: false,
            public_host: None,
            static_site_dist_dir: None,
            overwrite: false,
        }
        .run()
        .expect("split-app init should succeed");

        assert_eq!(output.template, "split-app");
        assert!(dir.join("frontend/src/App.vue").exists());
        assert!(dir.join("services/live/app/server.mjs").exists());
        assert!(dir.join("services/live/dev.sh").exists());
        assert!(dir.join("services/live/inrou/README.md").exists());
        assert!(dir.join("services/live/inrou/x86_64/.gitkeep").exists());
        assert!(dir.join("services/live/inrou/aarch64/.gitkeep").exists());
        assert!(dir.join("services/vault/contract/vault_api.ko").exists());
        assert!(dir.join("services/vault/dev-server.mjs").exists());
        assert!(dir.join("services/vault/dev.sh").exists());
        assert!(dir.join("services/vault/verify-build.sh").exists());
        assert!(dir.join("dev.sh").exists());
        assert!(dir.join("build-and-sync.sh").exists());
        assert!(dir.join("deploy.sh").exists());
        assert!(dir.join("upgrade.sh").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;

            assert_eq!(
                fs::metadata(dir.join("services/live/build.sh"))
                    .expect("live build.sh metadata")
                    .permissions()
                    .mode()
                    & 0o111,
                0o111
            );
            assert_eq!(
                fs::metadata(dir.join("services/live/dev.sh"))
                    .expect("live dev.sh metadata")
                    .permissions()
                    .mode()
                    & 0o111,
                0o111
            );
            assert_eq!(
                fs::metadata(dir.join("services/vault/build.sh"))
                    .expect("vault build.sh metadata")
                    .permissions()
                    .mode()
                    & 0o111,
                0o111
            );
            assert_eq!(
                fs::metadata(dir.join("services/vault/dev.sh"))
                    .expect("vault dev.sh metadata")
                    .permissions()
                    .mode()
                    & 0o111,
                0o111
            );
            assert_eq!(
                fs::metadata(dir.join("services/vault/verify-build.sh"))
                    .expect("vault verify-build.sh metadata")
                    .permissions()
                    .mode()
                    & 0o111,
                0o111
            );
            assert_eq!(
                fs::metadata(dir.join("dev.sh"))
                    .expect("dev.sh metadata")
                    .permissions()
                    .mode()
                    & 0o111,
                0o111
            );
            assert_eq!(
                fs::metadata(dir.join("build-and-sync.sh"))
                    .expect("build-and-sync.sh metadata")
                    .permissions()
                    .mode()
                    & 0o111,
                0o111
            );
            assert_eq!(
                fs::metadata(dir.join("doctor.sh"))
                    .expect("doctor.sh metadata")
                    .permissions()
                    .mode()
                    & 0o111,
                0o111
            );
            assert_eq!(
                fs::metadata(dir.join("release.sh"))
                    .expect("release.sh metadata")
                    .permissions()
                    .mode()
                    & 0o111,
                0o111
            );
            assert_eq!(
                fs::metadata(dir.join("deploy.sh"))
                    .expect("deploy.sh metadata")
                    .permissions()
                    .mode()
                    & 0o111,
                0o111
            );
            assert_eq!(
                fs::metadata(dir.join("upgrade.sh"))
                    .expect("upgrade.sh metadata")
                    .permissions()
                    .mode()
                    & 0o111,
                0o111
            );
        }

        let manifest: SoracloudAppManifestV1 =
            load_json(&dir.join("app_manifest.json")).expect("app manifest");
        assert_eq!(
            manifest
                .static_site
                .as_ref()
                .map(|site| site.dist_dir.as_str()),
            Some("frontend/dist")
        );
        assert_eq!(
            manifest
                .static_site
                .as_ref()
                .map(|site| site.publish_mode.as_str()),
            Some(APP_STATIC_SITE_PUBLISH_MODE_CID_ONLY)
        );
        assert_eq!(manifest.services.len(), 2);
        assert!(
            manifest
                .services
                .iter()
                .any(|service| service.bundle_file.as_deref()
                    == Some("services/live/build/live-api.tgz"))
        );
        assert!(
            manifest
                .services
                .iter()
                .any(|service| service.bundle_file.as_deref()
                    == Some("services/vault/build/vault-api.to"))
        );

        let live_container: SoraContainerManifestV1 =
            load_json(&dir.join("services/live/container_manifest.json")).expect("live container");
        let live_service: SoraServiceManifestV1 =
            load_json(&dir.join("services/live/service_manifest.json")).expect("live service");
        assert_eq!(live_container.runtime, SoraContainerRuntimeV1::Inrou);
        assert_eq!(
            live_service.execution_plane,
            SoraServiceExecutionPlaneV1::HttpService
        );
        assert_eq!(
            live_service
                .route
                .as_ref()
                .map(|route| route.path_prefix.as_str()),
            Some("/api/v1")
        );
        assert_eq!(live_service.replicas.get(), 1);
        assert_eq!(live_service.lease_volumes.len(), 5);
        let inrou = live_container.inrou.expect("live inrou manifest");
        assert_eq!(inrou.guest_os, SoraInrouGuestOsV1::DebianSlim);
        assert_eq!(
            inrou
                .guest_images
                .get(&iroha_data_model::soracloud::SoraInrouGuestIsaV1::X8664)
                .expect("x86_64 guest image")
                .kernel_image_path,
            "/inrou/x86_64/vmlinux"
        );
        assert_eq!(
            inrou
                .guest_images
                .get(&iroha_data_model::soracloud::SoraInrouGuestIsaV1::X8664)
                .expect("x86_64 guest image")
                .rootfs_image_path,
            "/inrou/x86_64/rootfs.ext4"
        );
        assert_eq!(
            inrou
                .guest_images
                .get(&iroha_data_model::soracloud::SoraInrouGuestIsaV1::Aarch64)
                .expect("aarch64 guest image")
                .kernel_image_path,
            "/inrou/aarch64/vmlinux"
        );
        assert_eq!(
            inrou
                .guest_images
                .get(&iroha_data_model::soracloud::SoraInrouGuestIsaV1::Aarch64)
                .expect("aarch64 guest image")
                .rootfs_image_path,
            "/inrou/aarch64/rootfs.ext4"
        );
        assert_eq!(
            inrou.ssh_authorized_keys,
            vec!["ssh-ed25519 CHANGE_ME soracloud-inrou-template".to_owned()]
        );

        let live_server =
            fs::read_to_string(dir.join("services/live/app/server.mjs")).expect("read live server");
        assert!(live_server.contains("/airports/search"));
        assert!(live_server.contains("/filters/metadata"));
        assert!(live_server.contains("/luxury/catalog"));
        assert!(live_server.contains("/links/resolve"));
        assert!(
            !live_server.contains("\"BNE\""),
            "split-app live scaffold must not fabricate airport defaults"
        );
        assert!(
            !live_server.contains("\"HND\""),
            "split-app live scaffold must not fabricate destination defaults"
        );
        assert!(
            !live_server.contains("\"business\""),
            "split-app live scaffold must not fabricate cabin defaults"
        );
        let live_inrou_readme = fs::read_to_string(dir.join("services/live/inrou/README.md"))
            .expect("read inrou readme");
        assert!(live_inrou_readme.contains("x86_64/vmlinux"));
        assert!(live_inrou_readme.contains("aarch64/vmlinux"));

        let vault_container: SoraContainerManifestV1 =
            load_json(&dir.join("services/vault/container_manifest.json"))
                .expect("vault container");
        let vault_service: SoraServiceManifestV1 =
            load_json(&dir.join("services/vault/service_manifest.json")).expect("vault service");
        assert_eq!(vault_container.runtime, SoraContainerRuntimeV1::Ivm);
        assert_eq!(
            vault_service.execution_plane,
            SoraServiceExecutionPlaneV1::DeterministicService
        );
        assert!(
            vault_service
                .state_bindings
                .iter()
                .any(|binding| binding.key_prefix == "/state/users/preferences")
        );
        assert!(
            vault_service
                .state_bindings
                .iter()
                .any(|binding| binding.key_prefix == "/state/users/saved_searches")
        );
        assert!(
            vault_service
                .handlers
                .iter()
                .any(|handler| handler.route_path.as_deref() == Some("/auth/login"))
        );
        assert!(
            vault_service
                .handlers
                .iter()
                .any(|handler| handler.route_path.as_deref() == Some("/auth/me"))
        );
        assert!(
            vault_service
                .handlers
                .iter()
                .any(|handler| handler.route_path.as_deref() == Some("/v1/user/saved-searches"))
        );
        assert!(
            !vault_service
                .handlers
                .iter()
                .any(|handler| handler.route_path.as_deref() == Some("/auth/health"))
        );

        let vault_contract = fs::read_to_string(dir.join("services/vault/contract/vault_api.ko"))
            .expect("read vault contract");
        assert!(vault_contract.contains("seiyaku travel_ops_vault_api {"));
        assert!(!vault_contract.contains("seiyaku travel-ops_vault_api {"));
        assert!(vault_contract.contains("serve_saved_searches"));
        assert!(vault_contract.contains("store_saved_search"));
        assert!(!vault_contract.contains("serve_auth_health"));
        assert!(!vault_contract.contains("saved_items"));

        let frontend_package =
            fs::read_to_string(dir.join("frontend/package.json")).expect("read frontend package");
        assert!(frontend_package.contains("validate-production-env.mjs"));
        let frontend_guard =
            fs::read_to_string(dir.join("frontend/scripts/validate-production-env.mjs"))
                .expect("read frontend build guard");
        assert!(frontend_guard.contains("VITE_PUBLIC_API_BASE must be exactly '/api'"));
        assert!(frontend_guard.contains("VITE_DATA_MODE must be exactly 'live'"));
        let frontend_vite =
            fs::read_to_string(dir.join("frontend/vite.config.ts")).expect("read vite config");
        assert!(frontend_vite.contains("SORACLOUD_LIVE_DEV_PROXY_TARGET"));
        assert!(frontend_vite.contains("SORACLOUD_VAULT_DEV_PROXY_TARGET"));
        assert!(frontend_vite.contains("\"/api/auth\""));
        assert!(frontend_vite.contains("\"/api/v1/user\""));
        assert!(frontend_vite.contains("\"/api/v1/search\""));
        assert!(frontend_vite.contains("rewrite: rewriteApiPrefix"));
        assert!(frontend_vite.contains("path.replace(/^\\/api/, \"\")"));
        let frontend_app =
            fs::read_to_string(dir.join("frontend/src/App.vue")).expect("read frontend app");
        assert!(
            frontend_app
                .contains("const apiBase = import.meta.env.VITE_PUBLIC_API_BASE ?? \"/api\";")
        );
        assert!(!frontend_app.contains("destination: \"HND\""));

        let live_readme =
            fs::read_to_string(dir.join("services/live/README.md")).expect("read live readme");
        assert!(live_readme.contains("SORACLOUD_LEASE_VOLUME_*"));
        assert!(live_readme.contains("build/live-api.tgz"));
        assert!(live_readme.contains("./dev.sh"));

        let vault_readme =
            fs::read_to_string(dir.join("services/vault/README.md")).expect("read vault readme");
        assert!(vault_readme.contains("deterministic IVM plane"));
        assert!(vault_readme.contains("build/vault-api.to"));
        assert!(vault_readme.contains("./dev.sh"));
        assert!(vault_readme.contains("local HTTP shim"));
        assert!(vault_readme.contains("./verify-build.sh"));
        assert!(vault_readme.contains("koto build"));

        let app_readme = fs::read_to_string(dir.join("README.md")).expect("read app readme");
        assert!(app_readme.contains("/sorafs/cid/"));
        assert!(app_readme.contains("share `/api` on the host origin"));
        assert!(app_readme.contains("without manual pin"));
        assert!(app_readme.contains("SSH-only steps"));
        assert!(app_readme.contains("app plan"));
        assert!(app_readme.contains("workspace_dir"));
        assert!(app_readme.contains("workspace_scripts"));
        assert!(app_readme.contains("root `hostname`"));
        assert!(app_readme.contains("child service scripts"));
        assert!(app_readme.contains(
            "iroha soracloud app status --manifest ./app_manifest.json --torii-url http://127.0.0.1:8080"
        ));
        assert!(app_readme.contains("Torii control-plane status"));
        assert!(app_readme.contains("publish projection"));
        assert!(app_readme.contains("top-level mixed `routes` split"));
        assert!(app_readme.contains("root `manifest_path`"));
        assert!(app_readme.contains("root `workspace_scripts`"));
        assert!(app_readme.contains("./dev.sh"));
        assert!(app_readme.contains("app dev --manifest ./app_manifest.json"));
        assert!(app_readme.contains("./build-and-sync.sh"));
        assert!(app_readme.contains("IROHA_BIN"));
        assert!(app_readme.contains("IROHA_MANIFEST_PATH"));
        assert!(app_readme.contains("IROHA_CARGO_HOME"));
        assert!(app_readme.contains("IROHA_CARGO_TARGET_DIR"));
        assert!(app_readme.contains("app build --manifest ./app_manifest.json"));
        assert!(app_readme.contains("./doctor.sh"));
        assert!(app_readme.contains("./release.sh"));
        assert!(app_readme.contains("app doctor --manifest ./app_manifest.json"));
        assert!(app_readme.contains("app release --manifest ./app_manifest.json"));
        assert!(app_readme.contains("app doctor --manifest ./app_manifest.json"));
        assert!(app_readme.contains("app release --manifest ./app_manifest.json"));
        assert!(app_readme.contains("TORII_URL=http://127.0.0.1:8080 ./deploy.sh"));
        assert!(app_readme.contains("TORII_URL=http://127.0.0.1:8080 ./release.sh"));
        assert!(app_readme.contains("TORII_URL=http://127.0.0.1:8080 ./upgrade.sh"));
        assert!(app_readme.contains(
            "iroha soracloud app upgrade --manifest ./app_manifest.json --torii-url http://127.0.0.1:8080"
        ));
        assert!(app_readme.contains("services/live"));
        assert!(app_readme.contains("services/vault"));
        assert!(app_readme.contains("services/live/container_manifest.json"));
        assert!(app_readme.contains("services/live/service_manifest.json"));
        assert!(app_readme.contains("services/vault/container_manifest.json"));
        assert!(app_readme.contains("services/vault/service_manifest.json"));
        assert!(app_readme.contains("attach the same local `service_plan` projection"));
        let build_and_sync_sh =
            fs::read_to_string(dir.join("build-and-sync.sh")).expect("read build-and-sync.sh");
        assert!(build_and_sync_sh.contains("IROHA_BIN"));
        assert!(build_and_sync_sh.contains("IROHA_MANIFEST_PATH"));
        assert!(build_and_sync_sh.contains("IROHA_CARGO_HOME"));
        assert!(build_and_sync_sh.contains("IROHA_CARGO_TARGET_DIR"));
        assert!(build_and_sync_sh.contains("\"${IROHA_CMD[@]}\""));
        let upgrade_sh =
            fs::read_to_string(dir.join("upgrade.sh")).expect("read split-app upgrade.sh");
        assert!(upgrade_sh.contains("soracloud app upgrade"));
        assert!(upgrade_sh.contains("\"$SCRIPT_DIR/doctor.sh\""));
        assert!(upgrade_sh.contains("IROHA_BIN"));
        assert!(upgrade_sh.contains("IROHA_MANIFEST_PATH"));
        assert!(upgrade_sh.contains("IROHA_CARGO_HOME"));
        assert!(upgrade_sh.contains("IROHA_CARGO_TARGET_DIR"));
        assert!(upgrade_sh.contains("exec \"${IROHA_CMD[@]}\""));
        let deploy_sh =
            fs::read_to_string(dir.join("deploy.sh")).expect("read split-app deploy.sh");
        assert!(deploy_sh.contains("\"$SCRIPT_DIR/release.sh\""));
        let doctor_sh =
            fs::read_to_string(dir.join("doctor.sh")).expect("read split-app doctor.sh");
        assert!(doctor_sh.contains("\"$SCRIPT_DIR/build-and-sync.sh\""));
        assert!(doctor_sh.contains("IROHA_BIN"));
        assert!(doctor_sh.contains("IROHA_MANIFEST_PATH"));
        assert!(doctor_sh.contains("IROHA_CARGO_HOME"));
        assert!(doctor_sh.contains("IROHA_CARGO_TARGET_DIR"));
        assert!(doctor_sh.contains("exec \"${IROHA_CMD[@]}\""));
        let release_sh =
            fs::read_to_string(dir.join("release.sh")).expect("read split-app release.sh");
        assert!(release_sh.contains("\"$SCRIPT_DIR/doctor.sh\""));
        assert!(release_sh.contains("soracloud app release"));
        assert!(release_sh.contains("IROHA_BIN"));
        assert!(release_sh.contains("IROHA_MANIFEST_PATH"));
        assert!(release_sh.contains("IROHA_CARGO_HOME"));
        assert!(release_sh.contains("IROHA_CARGO_TARGET_DIR"));
        assert!(release_sh.contains("exec \"${IROHA_CMD[@]}\""));
        if bash_available() {
            run_bash_syntax_check(&dir.join("dev.sh"));
            run_bash_syntax_check(&dir.join("build-and-sync.sh"));
            run_bash_syntax_check(&dir.join("doctor.sh"));
            run_bash_syntax_check(&dir.join("release.sh"));
            run_bash_syntax_check(&dir.join("deploy.sh"));
            run_bash_syntax_check(&dir.join("upgrade.sh"));
        }
    }

    #[test]
    fn app_init_split_app_existing_repo_template_omits_starter_sources() {
        let dir = temp_dir("split_app_existing_repo_template");
        let output = AppInitArgs {
            output_dir: dir.clone(),
            app_name: "travel_ops".to_owned(),
            app_version: "1.0.0".to_owned(),
            template: AppInitTemplate::SplitApp,
            existing_repo: true,
            public_host: None,
            static_site_dist_dir: None,
            overwrite: false,
        }
        .run()
        .expect("split-app existing-repo init should succeed");

        assert_eq!(output.template, "split-app");
        assert!(dir.join("app_manifest.json").exists());
        assert!(dir.join("services/live/container_manifest.json").exists());
        assert!(dir.join("services/live/service_manifest.json").exists());
        assert!(dir.join("services/vault/container_manifest.json").exists());
        assert!(dir.join("services/vault/service_manifest.json").exists());
        assert!(dir.join("build-and-sync.sh").exists());
        assert!(dir.join("doctor.sh").exists());
        assert!(dir.join("release.sh").exists());
        assert!(dir.join("deploy.sh").exists());
        assert!(dir.join("upgrade.sh").exists());
        assert!(dir.join("README.md").exists());
        assert!(!dir.join("frontend").exists());
        assert!(!dir.join("dev.sh").exists());
        assert!(!dir.join("services/live/app/server.mjs").exists());
        assert!(!dir.join("services/live/dev.sh").exists());
        assert!(!dir.join("services/live/build.sh").exists());
        assert!(!dir.join("services/vault/contract/vault_api.ko").exists());
        assert!(!dir.join("services/vault/dev-server.mjs").exists());
        assert!(!dir.join("services/vault/dev.sh").exists());
        assert!(!dir.join("services/vault/build.sh").exists());
        assert!(!dir.join("services/vault/verify-build.sh").exists());

        let manifest: SoracloudAppManifestV1 =
            load_json(&dir.join("app_manifest.json")).expect("app manifest");
        assert_eq!(
            manifest
                .static_site
                .as_ref()
                .map(|site| site.dist_dir.as_str()),
            Some("frontend/dist")
        );
        assert_eq!(
            manifest.services.len(),
            2,
            "existing-repo mode must still wire both services into the app manifest"
        );

        let build_and_sync_sh =
            fs::read_to_string(dir.join("build-and-sync.sh")).expect("read build-and-sync.sh");
        assert!(build_and_sync_sh.contains("replace build-and-sync.sh with your real"));
        assert!(build_and_sync_sh.contains("soracloud service sync-manifests"));
        assert!(!build_and_sync_sh.contains("npm install"));
        assert!(!build_and_sync_sh.contains("services/live"));
        assert!(!build_and_sync_sh.contains("services/vault"));

        let app_readme = fs::read_to_string(dir.join("README.md")).expect("read app readme");
        assert!(app_readme.contains("Existing-Repo Template"));
        assert!(app_readme.contains("does not generate starter source"));
        assert!(app_readme.contains("replace `build-and-sync.sh`"));
        assert!(!app_readme.contains("./dev.sh"));

        if bash_available() {
            run_bash_syntax_check(&dir.join("build-and-sync.sh"));
            run_bash_syntax_check(&dir.join("doctor.sh"));
            run_bash_syntax_check(&dir.join("release.sh"));
            run_bash_syntax_check(&dir.join("deploy.sh"));
            run_bash_syntax_check(&dir.join("upgrade.sh"));
        }
    }

    #[test]
    fn app_init_existing_repo_rejects_non_split_templates() {
        let dir = temp_dir("single_api_existing_repo_template");
        let err = AppInitArgs {
            output_dir: dir,
            app_name: "travel_ops".to_owned(),
            app_version: "1.0.0".to_owned(),
            template: AppInitTemplate::SingleApi,
            existing_repo: true,
            public_host: None,
            static_site_dist_dir: None,
            overwrite: false,
        }
        .run()
        .expect_err("existing-repo should be rejected for single-api");
        assert!(
            err.to_string()
                .contains("--existing-repo is only supported with --template split-app")
        );
    }

    #[test]
    fn app_init_split_app_template_accepts_public_host_and_dist_dir_overrides() {
        let dir = temp_dir("split_app_template_overrides");
        let output = AppInitArgs {
            output_dir: dir.clone(),
            app_name: "hayahi".to_owned(),
            app_version: "1.0.0".to_owned(),
            template: AppInitTemplate::SplitApp,
            existing_repo: false,
            public_host: Some("taira.sora.org".to_owned()),
            static_site_dist_dir: Some("../../apps/web/dist".to_owned()),
            overwrite: false,
        }
        .run()
        .expect("split-app init with overrides should succeed");

        assert_eq!(output.public_url, "https://taira.sora.org");

        let manifest: SoracloudAppManifestV1 =
            load_json(&dir.join("app_manifest.json")).expect("app manifest");
        assert_eq!(manifest.public_url, "https://taira.sora.org");
        assert_eq!(
            manifest
                .static_site
                .as_ref()
                .map(|site| site.dist_dir.as_str()),
            Some("../../apps/web/dist")
        );

        let live_service: SoraServiceManifestV1 =
            load_json(&dir.join("services/live/service_manifest.json")).expect("live service");
        assert_eq!(
            live_service.route.as_ref().map(|route| route.host.as_str()),
            Some("taira.sora.org")
        );

        let vault_container: SoraContainerManifestV1 =
            load_json(&dir.join("services/vault/container_manifest.json"))
                .expect("vault container");
        assert_eq!(
            vault_container
                .env
                .get("PUBLIC_BASE_URL")
                .map(String::as_str),
            Some("https://taira.sora.org")
        );

        let vault_service: SoraServiceManifestV1 =
            load_json(&dir.join("services/vault/service_manifest.json")).expect("vault service");
        assert_eq!(
            vault_service
                .route
                .as_ref()
                .map(|route| route.host.as_str()),
            Some("taira.sora.org")
        );
    }

    #[test]
    fn app_local_plan_split_app_reports_mixed_routes_and_cid_gateway() {
        let dir = temp_dir("split_app_local_plan");
        AppInitArgs {
            output_dir: dir.clone(),
            app_name: "travel_ops".to_owned(),
            app_version: "1.0.0".to_owned(),
            template: AppInitTemplate::SplitApp,
            existing_repo: false,
            public_host: None,
            static_site_dist_dir: None,
            overwrite: false,
        }
        .run()
        .expect("split-app init should succeed");

        let output = AppLocalPlanArgs {
            manifest: dir.join("app_manifest.json"),
        }
        .run()
        .expect("plan should succeed");

        assert_eq!(output.app_name, "travel_ops");
        assert!(output.manifest_path.ends_with("app_manifest.json"));
        assert_eq!(output.hostname, "travel-ops.sora");
        assert!(output.has_mixed_planes);
        assert_eq!(output.hosted_http_service_count, 1);
        assert_eq!(output.deterministic_service_count, 1);
        assert!(output.workspace_dir.contains("split_app_local_plan"));
        assert!(
            output
                .workspace_scripts
                .local_dev
                .as_deref()
                .is_some_and(|path| path.ends_with("dev.sh"))
        );
        assert!(
            output
                .workspace_scripts
                .build_and_sync
                .as_deref()
                .is_some_and(|path| path.ends_with("build-and-sync.sh"))
        );
        assert!(
            output
                .workspace_scripts
                .deploy
                .as_deref()
                .is_some_and(|path| path.ends_with("deploy.sh"))
        );
        assert!(
            output
                .workspace_scripts
                .upgrade
                .as_deref()
                .is_some_and(|path| path.ends_with("upgrade.sh"))
        );
        assert_eq!(
            output
                .frontend
                .as_ref()
                .and_then(|frontend| frontend.cid_gateway_url_template.as_deref()),
            Some("https://travel-ops.sora/sorafs/cid/<cid>")
        );
        assert!(output.services.iter().any(|service| {
            service.service_name == "travel-ops_live"
                && service
                    .container_manifest_path
                    .ends_with("services/live/container_manifest.json")
                && service
                    .service_manifest_path
                    .ends_with("services/live/service_manifest.json")
                && service.workspace_dir.ends_with("services/live")
                && service
                    .workspace_scripts
                    .dev
                    .as_deref()
                    .is_some_and(|path| path.ends_with("services/live/dev.sh"))
                && service
                    .workspace_scripts
                    .build
                    .as_deref()
                    .is_some_and(|path| path.ends_with("services/live/build.sh"))
                && service.workspace_scripts.verify_build.is_none()
                && service.execution_plane == "HttpService"
                && service.runtime == "Inrou"
                && service.route_path_prefix.as_deref() == Some("/api/v1")
        }));
        assert!(output.services.iter().any(|service| {
            service.service_name == "travel-ops_vault"
                && service
                    .container_manifest_path
                    .ends_with("services/vault/container_manifest.json")
                && service
                    .service_manifest_path
                    .ends_with("services/vault/service_manifest.json")
                && service.workspace_dir.ends_with("services/vault")
                && service
                    .workspace_scripts
                    .dev
                    .as_deref()
                    .is_some_and(|path| path.ends_with("services/vault/dev.sh"))
                && service
                    .workspace_scripts
                    .build
                    .as_deref()
                    .is_some_and(|path| path.ends_with("services/vault/build.sh"))
                && service
                    .workspace_scripts
                    .verify_build
                    .as_deref()
                    .is_some_and(|path| path.ends_with("services/vault/verify-build.sh"))
                && service.execution_plane == "DeterministicService"
                && service.runtime == "Ivm"
                && service.route_path_prefix.as_deref() == Some("/api")
        }));
        assert!(
            output
                .routes
                .iter()
                .any(|route| route.service_name == "travel-ops_live"
                    && route.route_kind == "hosted_http_prefix"
                    && route.path == "/api/v1")
        );
        assert!(
            output
                .routes
                .iter()
                .any(|route| route.service_name == "travel-ops_vault"
                    && route.route_kind == "handler"
                    && route.handler_name.as_deref() == Some("auth_me")
                    && route.path == "/api/auth/me")
        );
        assert!(
            output
                .routes
                .iter()
                .any(|route| route.service_name == "travel-ops_vault"
                    && route.route_kind == "handler"
                    && route.handler_name.as_deref() == Some("user_preferences_put")
                    && route.path == "/api/v1/user/preferences"
                    && route.handler_class.as_deref() == Some("PrivateUpdate"))
        );
        assert!(output.notes.iter().any(|note| note.contains("CID-only")));
    }

    #[test]
    fn app_local_plan_single_api_reports_child_service_workspace() {
        let dir = temp_dir("single_api_app_local_plan");
        AppInitArgs {
            output_dir: dir.clone(),
            app_name: "travel_ops".to_owned(),
            app_version: "1.0.0".to_owned(),
            template: AppInitTemplate::SingleApi,
            existing_repo: false,
            public_host: None,
            static_site_dist_dir: None,
            overwrite: false,
        }
        .run()
        .expect("single-api init should succeed");

        let output = AppLocalPlanArgs {
            manifest: dir.join("app_manifest.json"),
        }
        .run()
        .expect("app plan should succeed");

        assert!(output.manifest_path.ends_with("app_manifest.json"));
        assert_eq!(output.hostname, "travel-ops.sora");
        assert!(!output.has_mixed_planes);
        assert_eq!(output.hosted_http_service_count, 0);
        assert_eq!(output.deterministic_service_count, 1);
        assert_eq!(output.services.len(), 1);
        let service = &output.services[0];
        assert_eq!(service.service_name, "travel-ops_api");
        assert!(
            service
                .container_manifest_path
                .ends_with("services/api/container_manifest.json")
        );
        assert!(
            service
                .service_manifest_path
                .ends_with("services/api/service_manifest.json")
        );
        assert!(service.workspace_dir.ends_with("services/api"));
        assert!(
            service
                .workspace_scripts
                .dev
                .as_deref()
                .is_some_and(|path| path.ends_with("services/api/dev.sh"))
        );
        assert!(
            service
                .workspace_scripts
                .build
                .as_deref()
                .is_some_and(|path| path.ends_with("services/api/build.sh"))
        );
        assert!(
            service
                .workspace_scripts
                .verify_build
                .as_deref()
                .is_some_and(|path| path.ends_with("services/api/verify-build.sh"))
        );
        assert_eq!(service.execution_plane, "DeterministicService");
        assert_eq!(service.runtime, "Ivm");
        assert_eq!(service.route_path_prefix.as_deref(), Some("/api"));
    }

    #[test]
    fn app_local_dev_split_app_dry_run_reports_manifest_adjacent_script() {
        let dir = temp_dir("split_app_local_dev_dry_run");
        AppInitArgs {
            output_dir: dir.clone(),
            app_name: "travel_ops".to_owned(),
            app_version: "1.0.0".to_owned(),
            template: AppInitTemplate::SplitApp,
            existing_repo: false,
            public_host: None,
            static_site_dist_dir: None,
            overwrite: false,
        }
        .run()
        .expect("split-app init should succeed");

        let output = AppLocalDevArgs {
            manifest: dir.join("app_manifest.json"),
            dry_run: true,
        }
        .run()
        .expect("dev dry-run should succeed");

        assert_eq!(output.mode, "dry_run");
        assert_eq!(output.hostname, "travel-ops.sora");
        assert!(output.manifest_path.ends_with("app_manifest.json"));
        assert!(output.workspace_dir.contains("split_app_local_dev_dry_run"));
        assert!(
            output
                .workspace_scripts
                .local_dev
                .as_deref()
                .is_some_and(|path| path.ends_with("dev.sh"))
        );
        assert!(
            output
                .workspace_scripts
                .build_and_sync
                .as_deref()
                .is_some_and(|path| path.ends_with("build-and-sync.sh"))
        );
        assert!(
            output
                .workspace_scripts
                .deploy
                .as_deref()
                .is_some_and(|path| path.ends_with("deploy.sh"))
        );
        assert!(
            output
                .workspace_scripts
                .upgrade
                .as_deref()
                .is_some_and(|path| path.ends_with("upgrade.sh"))
        );
        assert!(output.has_mixed_planes);
        assert_eq!(output.hosted_http_service_count, 1);
        assert_eq!(output.deterministic_service_count, 1);
        assert_eq!(output.command, vec!["./dev.sh".to_owned()]);
        assert!(output.script_path.ends_with("dev.sh"));
        assert!(output.working_dir.contains("split_app_local_dev_dry_run"));
        assert_eq!(output.services.len(), 2);
        assert!(
            output
                .services
                .iter()
                .any(|service| service.service_name == "travel-ops_live")
        );
        assert!(
            output
                .routes
                .iter()
                .any(|route| route.service_name == "travel-ops_live" && route.path == "/api/v1")
        );
        assert!(
            output.notes.iter().any(
                |note| note.contains("mixed app plan includes both hosted HttpService + Inrou")
            )
        );
    }

    #[test]
    fn app_local_dev_executes_manifest_adjacent_script() {
        if !bash_available() {
            return;
        }

        let dir = temp_dir("single_api_local_dev_run");
        AppInitArgs {
            output_dir: dir.clone(),
            app_name: "travel_ops".to_owned(),
            app_version: "1.0.0".to_owned(),
            template: AppInitTemplate::SingleApi,
            existing_repo: false,
            public_host: None,
            static_site_dist_dir: None,
            overwrite: false,
        }
        .run()
        .expect("single-api init should succeed");

        let local_dev_script = dir.join("dev.sh");
        fs::write(&local_dev_script, STATIC_ASSETS_V1[5]).expect("write test dev script");
        mark_template_file_executable(&local_dev_script).expect("mark dev executable");

        let output = AppLocalDevArgs {
            manifest: dir.join("app_manifest.json"),
            dry_run: false,
        }
        .run()
        .expect("dev execution should succeed");

        assert_eq!(output.mode, "completed");
        assert_eq!(output.hostname, "travel-ops.sora");
        assert!(output.workspace_dir.contains("single_api_local_dev_run"));
        assert!(
            output
                .workspace_scripts
                .local_dev
                .as_deref()
                .is_some_and(|path| path.ends_with("dev.sh"))
        );
        assert_eq!(output.exit_status, Some(0));
        assert_eq!(output.command, vec!["./dev.sh".to_owned()]);
        assert_eq!(output.services.len(), 1);
        assert!(output
            .routes
            .iter()
            .any(|route| route.service_name == "travel-ops_api" && route.path == "/api/healthz"));
        assert!(
            dir.join("dev-ran.txt").exists(),
            "dev command should run the manifest-adjacent script"
        );
    }

    #[test]
    fn app_local_dev_treats_interrupt_exit_as_successful_session_end() {
        if !bash_available() {
            return;
        }

        let dir = temp_dir("single_api_local_dev_interrupt");
        AppInitArgs {
            output_dir: dir.clone(),
            app_name: "travel_ops".to_owned(),
            app_version: "1.0.0".to_owned(),
            template: AppInitTemplate::SingleApi,
            existing_repo: false,
            public_host: None,
            static_site_dist_dir: None,
            overwrite: false,
        }
        .run()
        .expect("single-api init should succeed");

        let local_dev_script = dir.join("dev.sh");
        fs::write(&local_dev_script, STATIC_ASSETS_V1[6]).expect("write interrupting dev script");
        mark_template_file_executable(&local_dev_script).expect("mark dev executable");

        let output = AppLocalDevArgs {
            manifest: dir.join("app_manifest.json"),
            dry_run: false,
        }
        .run()
        .expect("interrupt status 130 should be treated as a successful dev stop");

        assert_eq!(output.mode, "interrupted");
        assert_eq!(output.hostname, "travel-ops.sora");
        assert!(
            output
                .workspace_dir
                .contains("single_api_local_dev_interrupt")
        );
        assert_eq!(output.exit_status, Some(130));
        assert_eq!(output.services.len(), 1);
        assert!(
            output
                .notes
                .iter()
                .any(|note| note.contains("interactive interrupt"))
        );
    }

    #[test]
    fn app_build_and_sync_split_app_dry_run_reports_manifest_adjacent_script() {
        let dir = temp_dir("split_app_build_and_sync_dry_run");
        AppInitArgs {
            output_dir: dir.clone(),
            app_name: "travel_ops".to_owned(),
            app_version: "1.0.0".to_owned(),
            template: AppInitTemplate::SplitApp,
            existing_repo: false,
            public_host: None,
            static_site_dist_dir: None,
            overwrite: false,
        }
        .run()
        .expect("split-app init should succeed");

        let output = AppBuildAndSyncArgs {
            manifest: dir.join("app_manifest.json"),
            dry_run: true,
        }
        .run()
        .expect("build-and-sync dry-run should succeed");

        assert_eq!(output.mode, "dry_run");
        assert_eq!(output.hostname, "travel-ops.sora");
        assert!(output.manifest_path.ends_with("app_manifest.json"));
        assert!(
            output
                .workspace_dir
                .contains("split_app_build_and_sync_dry_run")
        );
        assert!(
            output
                .workspace_scripts
                .local_dev
                .as_deref()
                .is_some_and(|path| path.ends_with("dev.sh"))
        );
        assert!(
            output
                .workspace_scripts
                .build_and_sync
                .as_deref()
                .is_some_and(|path| path.ends_with("build-and-sync.sh"))
        );
        assert!(
            output
                .workspace_scripts
                .deploy
                .as_deref()
                .is_some_and(|path| path.ends_with("deploy.sh"))
        );
        assert!(
            output
                .workspace_scripts
                .upgrade
                .as_deref()
                .is_some_and(|path| path.ends_with("upgrade.sh"))
        );
        assert!(output.has_mixed_planes);
        assert_eq!(output.hosted_http_service_count, 1);
        assert_eq!(output.deterministic_service_count, 1);
        assert_eq!(output.command, vec!["./build-and-sync.sh".to_owned()]);
        assert!(output.script_path.ends_with("build-and-sync.sh"));
        assert!(
            output
                .working_dir
                .contains("split_app_build_and_sync_dry_run")
        );
        assert_eq!(output.services.len(), 2);
        assert!(
            output
                .routes
                .iter()
                .any(|route| route.service_name == "travel-ops_vault"
                    && route.path == "/api/auth/challenge")
        );
    }

    #[test]
    fn app_build_and_sync_executes_manifest_adjacent_script() {
        if !bash_available() {
            return;
        }

        let dir = temp_dir("single_api_build_and_sync_run");
        AppInitArgs {
            output_dir: dir.clone(),
            app_name: "travel_ops".to_owned(),
            app_version: "1.0.0".to_owned(),
            template: AppInitTemplate::SingleApi,
            existing_repo: false,
            public_host: None,
            static_site_dist_dir: None,
            overwrite: false,
        }
        .run()
        .expect("single-api init should succeed");

        let build_and_sync_script = dir.join("build-and-sync.sh");
        fs::write(&build_and_sync_script, STATIC_ASSETS_V1[7])
            .expect("write test build-and-sync script");
        mark_template_file_executable(&build_and_sync_script)
            .expect("mark build-and-sync executable");

        let output = AppBuildAndSyncArgs {
            manifest: dir.join("app_manifest.json"),
            dry_run: false,
        }
        .run()
        .expect("build-and-sync execution should succeed");

        assert_eq!(output.mode, "completed");
        assert_eq!(output.hostname, "travel-ops.sora");
        assert!(
            output
                .workspace_dir
                .contains("single_api_build_and_sync_run")
        );
        assert!(
            output
                .workspace_scripts
                .build_and_sync
                .as_deref()
                .is_some_and(|path| path.ends_with("build-and-sync.sh"))
        );
        assert_eq!(output.exit_status, Some(0));
        assert_eq!(output.command, vec!["./build-and-sync.sh".to_owned()]);
        assert_eq!(output.services.len(), 1);
        assert!(
            dir.join("build-and-sync-ran.txt").exists(),
            "build-and-sync command should run the manifest-adjacent script"
        );
        assert!(
            output
                .notes
                .iter()
                .any(|note| note.contains("build-and-sync completed"))
        );
    }

    #[test]
    fn app_doctor_workspace_split_app_dry_run_reports_manifest_adjacent_script() {
        let dir = temp_dir("split_app_doctor_workspace_dry_run");
        AppInitArgs {
            output_dir: dir.clone(),
            app_name: "travel_ops".to_owned(),
            app_version: "1.0.0".to_owned(),
            template: AppInitTemplate::SplitApp,
            existing_repo: false,
            public_host: None,
            static_site_dist_dir: None,
            overwrite: false,
        }
        .run()
        .expect("split-app init should succeed");

        let output = AppDoctorWorkspaceArgs {
            manifest: dir.join("app_manifest.json"),
            dry_run: true,
        }
        .run()
        .expect("app doctor dry-run should succeed");

        assert_eq!(output.mode, "dry_run");
        assert_eq!(output.hostname, "travel-ops.sora");
        assert!(output.manifest_path.ends_with("app_manifest.json"));
        assert!(
            output
                .workspace_dir
                .contains("split_app_doctor_workspace_dry_run")
        );
        assert!(
            output
                .workspace_scripts
                .doctor
                .as_deref()
                .is_some_and(|path| path.ends_with("doctor.sh"))
        );
        assert!(
            output
                .workspace_scripts
                .release
                .as_deref()
                .is_some_and(|path| path.ends_with("release.sh"))
        );
        assert_eq!(output.script_name, "doctor.sh");
        assert_eq!(output.command, vec!["./doctor.sh".to_owned()]);
        assert!(output.script_path.ends_with("doctor.sh"));
        assert!(output.has_mixed_planes);
        assert_eq!(output.hosted_http_service_count, 1);
        assert_eq!(output.deterministic_service_count, 1);
        assert_eq!(output.services.len(), 2);
        assert!(output.notes.iter().any(|note| note.contains("doctor")));
    }

    #[test]
    fn app_release_workspace_executes_manifest_adjacent_script() {
        if !bash_available() {
            return;
        }

        let dir = temp_dir("single_api_release_workspace_run");
        AppInitArgs {
            output_dir: dir.clone(),
            app_name: "travel_ops".to_owned(),
            app_version: "1.0.0".to_owned(),
            template: AppInitTemplate::SingleApi,
            existing_repo: false,
            public_host: None,
            static_site_dist_dir: None,
            overwrite: false,
        }
        .run()
        .expect("single-api init should succeed");

        let release_script = dir.join("release.sh");
        fs::write(&release_script, STATIC_ASSETS_V1[8]).expect("write app release script");
        mark_template_file_executable(&release_script).expect("mark app release executable");

        let output = AppReleaseWorkspaceArgs {
            manifest: dir.join("app_manifest.json"),
            torii_url: Some("http://127.0.0.1:8080".to_owned()),
            api_token: Some("top-secret".to_owned()),
            timeout_secs: 29,
            dry_run: false,
        }
        .run()
        .expect("app release execution should succeed");

        assert_eq!(output.mode, "completed");
        assert_eq!(output.hostname, "travel-ops.sora");
        assert!(
            output
                .workspace_dir
                .contains("single_api_release_workspace_run")
        );
        assert!(
            output
                .workspace_scripts
                .doctor
                .as_deref()
                .is_some_and(|path| path.ends_with("doctor.sh"))
        );
        assert!(
            output
                .workspace_scripts
                .release
                .as_deref()
                .is_some_and(|path| path.ends_with("release.sh"))
        );
        assert_eq!(output.exit_status, Some(0));
        assert_eq!(output.script_name, "release.sh");
        assert_eq!(output.torii_url, "http://127.0.0.1:8080");
        assert!(output.uses_api_token);
        assert_eq!(output.services.len(), 1);
        assert_eq!(
            fs::read_to_string(dir.join("app-release-torii.txt")).expect("read app release torii"),
            "http://127.0.0.1:8080"
        );
        assert_eq!(
            fs::read_to_string(dir.join("app-release-token.txt")).expect("read app release token"),
            "top-secret"
        );
        let args =
            fs::read_to_string(dir.join("app-release-args.txt")).expect("read app release args");
        assert!(args.contains("--timeout-secs"));
        assert!(args.contains("29"));
        assert!(
            output
                .notes
                .iter()
                .any(|note| note.contains("release completed"))
        );
    }

    #[test]
    fn app_deploy_workspace_split_app_dry_run_reports_manifest_adjacent_script() {
        let dir = temp_dir("split_app_deploy_workspace_dry_run");
        AppInitArgs {
            output_dir: dir.clone(),
            app_name: "travel_ops".to_owned(),
            app_version: "1.0.0".to_owned(),
            template: AppInitTemplate::SplitApp,
            existing_repo: false,
            public_host: None,
            static_site_dist_dir: None,
            overwrite: false,
        }
        .run()
        .expect("split-app init should succeed");

        let output = AppWorkspaceMutationArgs {
            manifest: dir.join("app_manifest.json"),
            torii_url: Some("http://127.0.0.1:8080".to_owned()),
            api_token: Some("token".to_owned()),
            timeout_secs: 41,
            dry_run: true,
        }
        .run(MutationMode::Deploy)
        .expect("app deploy dry-run should succeed");

        assert_eq!(output.mode, "dry_run");
        assert_eq!(output.hostname, "travel-ops.sora");
        assert!(output.manifest_path.ends_with("app_manifest.json"));
        assert!(
            output
                .workspace_dir
                .contains("split_app_deploy_workspace_dry_run")
        );
        assert!(
            output
                .workspace_scripts
                .deploy
                .as_deref()
                .is_some_and(|path| path.ends_with("deploy.sh"))
        );
        assert!(
            output
                .workspace_scripts
                .upgrade
                .as_deref()
                .is_some_and(|path| path.ends_with("upgrade.sh"))
        );
        assert_eq!(output.script_name, "deploy.sh");
        assert_eq!(output.torii_url, "http://127.0.0.1:8080");
        assert!(output.uses_api_token);
        assert!(output.has_mixed_planes);
        assert_eq!(output.hosted_http_service_count, 1);
        assert_eq!(output.deterministic_service_count, 1);
        assert_eq!(
            output.command,
            vec![
                "./deploy.sh".to_owned(),
                "--timeout-secs".to_owned(),
                "41".to_owned(),
            ]
        );
        assert!(output.script_path.ends_with("deploy.sh"));
        assert_eq!(output.services.len(), 2);
        assert!(
            output
                .services
                .iter()
                .any(|service| service.service_name == "travel-ops_vault"
                    && service.workspace_dir.ends_with("services/vault"))
        );
        assert!(
            output
                .notes
                .iter()
                .any(|note| note.contains("exporting TORII_URL"))
        );
    }

    #[test]
    fn app_upgrade_workspace_executes_manifest_adjacent_script() {
        if !bash_available() {
            return;
        }

        let dir = temp_dir("single_api_upgrade_workspace_run");
        AppInitArgs {
            output_dir: dir.clone(),
            app_name: "travel_ops".to_owned(),
            app_version: "1.0.0".to_owned(),
            template: AppInitTemplate::SingleApi,
            existing_repo: false,
            public_host: None,
            static_site_dist_dir: None,
            overwrite: false,
        }
        .run()
        .expect("single-api init should succeed");

        let upgrade_script = dir.join("upgrade.sh");
        fs::write(&upgrade_script, STATIC_ASSETS_V1[9]).expect("write app upgrade script");
        mark_template_file_executable(&upgrade_script).expect("mark app upgrade executable");

        let output = AppWorkspaceMutationArgs {
            manifest: dir.join("app_manifest.json"),
            torii_url: Some("http://127.0.0.1:8080".to_owned()),
            api_token: Some("top-secret".to_owned()),
            timeout_secs: 23,
            dry_run: false,
        }
        .run(MutationMode::Upgrade)
        .expect("app upgrade execution should succeed");

        assert_eq!(output.mode, "completed");
        assert_eq!(output.hostname, "travel-ops.sora");
        assert!(
            output
                .workspace_dir
                .contains("single_api_upgrade_workspace_run")
        );
        assert!(
            output
                .workspace_scripts
                .deploy
                .as_deref()
                .is_some_and(|path| path.ends_with("deploy.sh"))
        );
        assert!(
            output
                .workspace_scripts
                .upgrade
                .as_deref()
                .is_some_and(|path| path.ends_with("upgrade.sh"))
        );
        assert_eq!(output.exit_status, Some(0));
        assert_eq!(output.script_name, "upgrade.sh");
        assert_eq!(output.torii_url, "http://127.0.0.1:8080");
        assert!(output.uses_api_token);
        assert_eq!(output.services.len(), 1);
        assert!(output
            .routes
            .iter()
            .any(|route| route.service_name == "travel-ops_api" && route.path == "/api/healthz"));
        assert_eq!(
            fs::read_to_string(dir.join("app-upgrade-torii.txt")).expect("read app upgrade torii"),
            "http://127.0.0.1:8080"
        );
        assert_eq!(
            fs::read_to_string(dir.join("app-upgrade-token.txt")).expect("read app upgrade token"),
            "top-secret"
        );
        let args =
            fs::read_to_string(dir.join("app-upgrade-args.txt")).expect("read app upgrade args");
        assert!(args.contains("--timeout-secs"));
        assert!(args.contains("23"));
        assert!(
            output
                .notes
                .iter()
                .any(|note| note.contains("upgrade completed"))
        );
    }

    #[test]
    fn app_doctor_validates_split_app_release_contract() {
        let dir = temp_dir("split_app_doctor");
        AppInitArgs {
            output_dir: dir.clone(),
            app_name: "travel_ops".to_owned(),
            app_version: "1.0.0".to_owned(),
            template: AppInitTemplate::SplitApp,
            existing_repo: false,
            public_host: None,
            static_site_dist_dir: None,
            overwrite: false,
        }
        .run()
        .expect("split-app init should succeed");

        fs::create_dir_all(dir.join("frontend/dist")).expect("create frontend dist");
        fs::write(
            dir.join("frontend/dist/index.html"),
            "<!doctype html><title>Travel Ops</title>",
        )
        .expect("write frontend index");
        fs::create_dir_all(dir.join("services/live/build")).expect("create live build dir");
        fs::create_dir_all(dir.join("services/vault/build")).expect("create vault build dir");
        fs::write(
            dir.join("services/live/build/live-api.tgz"),
            b"doctor-live-bundle",
        )
        .expect("write live bundle");
        fs::write(
            dir.join("services/vault/build/vault-api.to"),
            b"doctor-vault-bundle",
        )
        .expect("write vault bundle");

        let output = AppDoctorArgs {
            manifest: dir.join("app_manifest.json"),
        }
        .run()
        .expect("doctor should succeed");

        assert!(
            output.ok,
            "doctor should pass on the scaffolded split-app contract"
        );
        assert_eq!(output.hostname, "travel-ops.sora");
        assert!(output.has_mixed_planes);
        assert_eq!(output.hosted_http_service_count, 1);
        assert_eq!(output.deterministic_service_count, 1);
        assert!(
            output
                .checks
                .iter()
                .any(|check| check.name == "frontend_publish_mode" && check.status == "pass")
        );
        assert!(
            output
                .checks
                .iter()
                .any(|check| check.name == "live_storage_plane" && check.status == "pass")
        );
        assert!(
            output
                .checks
                .iter()
                .any(|check| check.name == "vault_surface" && check.status == "pass")
        );
        assert!(
            output
                .routes
                .iter()
                .any(|route| route.service_name == "travel-ops_vault"
                    && route.path == "/api/auth/challenge")
        );
    }

    #[test]
    fn app_doctor_rejects_any_hosted_live_route_outside_api_v1() {
        let dir = temp_dir("split_app_doctor_rejects_hosted_prefix");
        AppInitArgs {
            output_dir: dir.clone(),
            app_name: "travel_ops".to_owned(),
            app_version: "1.0.0".to_owned(),
            template: AppInitTemplate::SplitApp,
            existing_repo: false,
            public_host: None,
            static_site_dist_dir: None,
            overwrite: false,
        }
        .run()
        .expect("split-app init should succeed");

        fs::create_dir_all(dir.join("frontend/dist")).expect("create frontend dist");
        fs::write(
            dir.join("frontend/dist/index.html"),
            "<!doctype html><title>Travel Ops</title>",
        )
        .expect("write frontend index");
        fs::create_dir_all(dir.join("services/live/build")).expect("create live build dir");
        fs::create_dir_all(dir.join("services/vault/build")).expect("create vault build dir");
        fs::write(
            dir.join("services/live/build/live-api.tgz"),
            b"doctor-live-bundle",
        )
        .expect("write live bundle");
        fs::write(
            dir.join("services/vault/build/vault-api.to"),
            b"doctor-vault-bundle",
        )
        .expect("write vault bundle");

        let admin_dir = dir.join("services/admin");
        fs::create_dir_all(&admin_dir).expect("create admin service dir");
        let admin_container_path = admin_dir.join("container_manifest.json");
        let admin_service_path = admin_dir.join("service_manifest.json");
        let artifact_dir = dir.join("artifacts");
        let admin_bundle_path = artifact_dir.join("admin-api.tgz");
        fs::create_dir_all(&artifact_dir).expect("create artifact dir");
        fs::write(&admin_bundle_path, b"doctor-admin-bundle").expect("write admin bundle");

        let admin_container: SoraContainerManifestV1 =
            load_json(&dir.join("services/live/container_manifest.json")).expect("live container");
        let mut admin_service: SoraServiceManifestV1 =
            load_json(&dir.join("services/live/service_manifest.json")).expect("live service");
        admin_service.service_name = "travel-ops_admin".parse().expect("admin service name");
        admin_service
            .route
            .as_mut()
            .expect("hosted service route")
            .path_prefix = "/admin".to_owned();
        write_json(&admin_container_path, &admin_container).expect("write admin container");
        write_json(&admin_service_path, &admin_service).expect("write admin service");

        let manifest_path = dir.join("app_manifest.json");
        let mut manifest: SoracloudAppManifestV1 = load_json(&manifest_path).expect("app manifest");
        manifest.services.push(SoracloudAppServiceRefV1 {
            service_name: "travel-ops_admin".to_owned(),
            container_manifest: relative_path_string(&manifest_path, &admin_container_path),
            service_manifest: relative_path_string(&manifest_path, &admin_service_path),
            bundle_file: Some(relative_path_string(&manifest_path, &admin_bundle_path)),
            initial_configs: None,
            initial_secrets: None,
        });
        write_json(&manifest_path, &manifest).expect("write app manifest");

        let output = AppDoctorArgs {
            manifest: manifest_path,
        }
        .run()
        .expect("doctor should produce a report");

        assert!(
            !output.ok,
            "doctor must fail when any hosted Inrou route leaves /api/v1"
        );
        let failing_checks = output
            .checks
            .iter()
            .filter(|check| check.status == "fail")
            .map(|check| check.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(failing_checks, vec!["live_route_prefix"]);
        let live_route_prefix = output
            .checks
            .iter()
            .find(|check| check.name == "live_route_prefix")
            .expect("live route prefix check");
        assert_eq!(live_route_prefix.status, "fail");
        assert!(live_route_prefix.detail.contains("travel-ops_live:/api/v1"));
        assert!(live_route_prefix.detail.contains("travel-ops_admin:/admin"));
    }

    #[test]
    fn app_release_dry_run_reports_build_and_upsert_plan() {
        let dir = temp_dir("split_app_release_dry_run");
        AppInitArgs {
            output_dir: dir.clone(),
            app_name: "travel_ops".to_owned(),
            app_version: "1.0.0".to_owned(),
            template: AppInitTemplate::SplitApp,
            existing_repo: false,
            public_host: None,
            static_site_dist_dir: None,
            overwrite: false,
        }
        .run()
        .expect("split-app init should succeed");

        let key_pair = soracloud_fixture_key_pair(0x40);
        let authority = AccountId::new(key_pair.public_key().clone());
        let output = AppReleaseArgs {
            manifest: dir.join("app_manifest.json"),
            torii_url: Some("http://127.0.0.1:8080".to_owned()),
            api_token: Some("token".to_owned()),
            timeout_secs: 41,
            skip_build: false,
            dry_run: true,
        }
        .run(&authority, &key_pair)
        .expect("release dry-run should succeed");

        assert_eq!(output.mode, "dry_run");
        assert_eq!(output.release_mode, "deploy_or_upgrade_on_conflict");
        assert_eq!(output.torii_url, "http://127.0.0.1:8080");
        assert!(output.uses_api_token);
        assert!(!output.skip_build);
        assert!(output.release_response.is_none());
        assert_eq!(output.plan.hostname, "travel-ops.sora");
        assert!(output.plan.has_mixed_planes);
        assert!(
            output
                .build_and_sync
                .as_ref()
                .is_some_and(|build| build.mode == "dry_run")
        );
        assert!(
            output
                .notes
                .iter()
                .any(|note| note.contains("deploy-then-upgrade-on-conflict"))
        );
    }

    #[test]
    fn app_release_runs_build_and_then_deploys_split_app() {
        if !bash_available() {
            return;
        }

        let dir = temp_dir("split_app_release_run");
        AppInitArgs {
            output_dir: dir.clone(),
            app_name: "travel_ops".to_owned(),
            app_version: "1.0.0".to_owned(),
            template: AppInitTemplate::SplitApp,
            existing_repo: false,
            public_host: None,
            static_site_dist_dir: None,
            overwrite: false,
        }
        .run()
        .expect("split-app init should succeed");

        let build_script = dir.join("build-and-sync.sh");
        fs::write(&build_script, STATIC_ASSETS_V1[10]).expect("write release build script");
        mark_template_file_executable(&build_script).expect("mark release build script executable");

        let status_payload =
            mock_control_plane_status_payload(&["travel-ops_live", "travel-ops_vault"]);
        let draft_response = norito::json!({ "tx_instructions": [] });
        let server = MockHttpServer::start(BTreeMap::from([
            (
                "/v1/sorafs/pin/register".to_owned(),
                MockHttpResponse {
                    content_type: "application/json",
                    body: json::to_vec(&norito::json!({ "ok": true }))
                        .expect("encode pin register response"),
                },
            ),
            (
                "/v1/soracloud/deploy".to_owned(),
                MockHttpResponse {
                    content_type: "application/json",
                    body: json::to_vec(&draft_response).expect("encode deploy response"),
                },
            ),
            (
                "/v1/soracloud/status".to_owned(),
                MockHttpResponse {
                    content_type: "application/json",
                    body: json::to_vec(&status_payload).expect("encode status response"),
                },
            ),
        ]));

        let key_pair = soracloud_fixture_key_pair(0x41);
        let authority = AccountId::new(key_pair.public_key().clone());
        install_mock_submission_config(&authority, &key_pair);
        let output = AppReleaseArgs {
            manifest: dir.join("app_manifest.json"),
            torii_url: Some(server.base_url.clone()),
            api_token: None,
            timeout_secs: 5,
            skip_build: false,
            dry_run: false,
        }
        .run(&authority, &key_pair)
        .expect("release should succeed");

        assert_eq!(output.mode, "completed");
        assert_eq!(output.release_mode, "Deploy");
        assert_eq!(output.plan.hostname, "travel-ops.sora");
        assert!(
            output
                .build_and_sync
                .as_ref()
                .is_some_and(|build| build.mode == "completed")
        );
        let release_response = output
            .release_response
            .as_ref()
            .expect("release must include the mutation response");
        assert!(release_response.has_mixed_planes);
        assert_eq!(release_response.services.len(), 2);
        let live_service = release_response
            .services
            .iter()
            .find(|service| service.service_name == "travel-ops_live")
            .expect("live service output");
        assert!(live_service.published_bundle.is_some());
        assert_eq!(live_service.published_inrou_guest_images.len(), 2);
        let vault_service = release_response
            .services
            .iter()
            .find(|service| service.service_name == "travel-ops_vault")
            .expect("vault service output");
        assert!(vault_service.published_bundle.is_some());
        assert!(
            release_response
                .published_static_site
                .as_ref()
                .is_some_and(|publication| publication.manifest_id_hex.is_none())
        );
        let deploy_requests = server
            .requests()
            .into_iter()
            .filter(|request| request.method == "POST" && request.path == "/v1/soracloud/deploy")
            .count();
        assert_eq!(deploy_requests, 2);
    }

    #[test]
    fn app_release_reuses_published_inrou_guest_image_artifacts() {
        if !bash_available() {
            return;
        }

        let dir = temp_dir("split_app_release_reuse_guest_images");
        AppInitArgs {
            output_dir: dir.clone(),
            app_name: "travel_ops".to_owned(),
            app_version: "1.0.0".to_owned(),
            template: AppInitTemplate::SplitApp,
            existing_repo: false,
            public_host: None,
            static_site_dist_dir: None,
            overwrite: false,
        }
        .run()
        .expect("split-app init should succeed");

        let build_script = dir.join("build-and-sync.sh");
        fs::write(&build_script, STATIC_ASSETS_V1[11]).expect("write release build script");
        mark_template_file_executable(&build_script).expect("mark release build script executable");

        let live_container_path = dir.join("services/live/container_manifest.json");
        let mut live_container: SoraContainerManifestV1 =
            load_json(&live_container_path).expect("live container");
        let inrou = live_container.inrou.as_mut().expect("live inrou manifest");
        inrou
            .guest_images
            .get_mut(&iroha_data_model::soracloud::SoraInrouGuestIsaV1::X8664)
            .expect("x86_64 guest image")
            .published_artifact = Some(SoraPublishedInrouGuestImageArtifactV1 {
            manifest_digest_hex: "a".repeat(64),
            content_cid: encode_content_cid(&sorafs_manifest::canonical_manifest_root_cid(
                [0xAA; 32],
            )),
            manifest_id_hex: Some("a".repeat(64)),
            distribution: SoraArtifactDistributionPolicyV1::default(),
        });
        inrou
            .guest_images
            .get_mut(&iroha_data_model::soracloud::SoraInrouGuestIsaV1::Aarch64)
            .expect("aarch64 guest image")
            .published_artifact = Some(SoraPublishedInrouGuestImageArtifactV1 {
            manifest_digest_hex: "c".repeat(64),
            content_cid: encode_content_cid(&sorafs_manifest::canonical_manifest_root_cid(
                [0xCC; 32],
            )),
            manifest_id_hex: Some("c".repeat(64)),
            distribution: SoraArtifactDistributionPolicyV1::default(),
        });
        write_json(&live_container_path, &live_container).expect("write live container manifest");
        fs::create_dir_all(dir.join("services/live/build")).expect("create live build dir");
        fs::create_dir_all(dir.join("services/vault/build")).expect("create vault build dir");
        fs::write(
            dir.join("services/live/build/live-api.tgz"),
            b"release-live-bundle",
        )
        .expect("write live bundle");
        fs::write(
            dir.join("services/vault/build/vault-api.to"),
            b"release-vault-bundle",
        )
        .expect("write vault bundle");
        SyncManifestsArgs {
            app_manifest: Some(dir.join("app_manifest.json")),
            container: PathBuf::from(DEFAULT_CONTAINER_MANIFEST),
            service: PathBuf::from(DEFAULT_SERVICE_MANIFEST),
            bundle_file: None,
        }
        .run()
        .expect("sync app manifests after injecting published refs");
        fs::remove_dir_all(dir.join("services/live/inrou")).expect("remove local inrou staging");

        let status_payload =
            mock_control_plane_status_payload(&["travel-ops_live", "travel-ops_vault"]);
        let draft_response = norito::json!({ "tx_instructions": [] });
        let server = MockHttpServer::start(BTreeMap::from([
            (
                "/v1/sorafs/pin/register".to_owned(),
                MockHttpResponse {
                    content_type: "application/json",
                    body: json::to_vec(&norito::json!({ "ok": true }))
                        .expect("encode pin register response"),
                },
            ),
            (
                "/v1/soracloud/deploy".to_owned(),
                MockHttpResponse {
                    content_type: "application/json",
                    body: json::to_vec(&draft_response).expect("encode deploy response"),
                },
            ),
            (
                "/v1/soracloud/status".to_owned(),
                MockHttpResponse {
                    content_type: "application/json",
                    body: json::to_vec(&status_payload).expect("encode status response"),
                },
            ),
        ]));

        let key_pair = soracloud_fixture_key_pair(0x42);
        let authority = AccountId::new(key_pair.public_key().clone());
        install_mock_submission_config(&authority, &key_pair);
        let output = AppReleaseArgs {
            manifest: dir.join("app_manifest.json"),
            torii_url: Some(server.base_url.clone()),
            api_token: None,
            timeout_secs: 5,
            skip_build: false,
            dry_run: false,
        }
        .run(&authority, &key_pair)
        .expect("release should succeed with prepublished guest images");

        let release_response = output
            .release_response
            .as_ref()
            .expect("release must include the mutation response");
        let live_service = release_response
            .services
            .iter()
            .find(|service| service.service_name == "travel-ops_live")
            .expect("live service output");
        assert!(live_service.published_bundle.is_some());
        assert_eq!(live_service.published_inrou_guest_images.len(), 2);
        assert!(
            live_service
                .published_inrou_guest_images
                .iter()
                .all(|artifact| artifact
                    .note
                    .contains("reused a prepublished Inrou guest-image artifact"))
        );
    }

    #[test]
    fn app_local_plan_rejects_app_service_name_mismatch() {
        let dir = temp_dir("split_app_local_plan_service_name_mismatch");
        AppInitArgs {
            output_dir: dir.clone(),
            app_name: "travel_ops".to_owned(),
            app_version: "1.0.0".to_owned(),
            template: AppInitTemplate::SplitApp,
            existing_repo: false,
            public_host: None,
            static_site_dist_dir: None,
            overwrite: false,
        }
        .run()
        .expect("split-app init should succeed");

        let manifest_path = dir.join("app_manifest.json");
        let mut manifest: SoracloudAppManifestV1 = load_json(&manifest_path).expect("app manifest");
        manifest.services[0].service_name = "wrong_live_name".to_owned();
        write_json(&manifest_path, &manifest).expect("write mismatched app manifest");

        let error = AppLocalPlanArgs {
            manifest: manifest_path,
        }
        .run()
        .expect_err("plan should fail on service name mismatch");
        assert!(error.to_string().contains("wrong_live_name"));
        assert!(
            error
                .to_string()
                .contains("referenced service manifest declares")
        );
    }

    #[test]
    fn generated_split_app_live_server_smoke_serves_hayahi_routes() {
        let dir = temp_dir("split_app_live_smoke");
        AppInitArgs {
            output_dir: dir.clone(),
            app_name: "travel_ops".to_owned(),
            app_version: "1.0.0".to_owned(),
            template: AppInitTemplate::SplitApp,
            existing_repo: false,
            public_host: None,
            static_site_dist_dir: None,
            overwrite: false,
        }
        .run()
        .expect("split-app init should succeed");

        let server_path = dir.join("services/live/app/server.mjs");
        if !node_available() {
            let server = fs::read_to_string(&server_path).expect("read split live server");
            assert!(server.contains("/search"));
            assert!(server.contains("/airports/search"));
            assert!(server.contains("/filters/metadata"));
            assert!(server.contains("/luxury/catalog"));
            assert!(server.contains("/links/resolve"));
            return;
        }

        let harness_path = dir.join("split_app_live_smoke.mjs");
        let shared_cache_dir = dir.join("lease/shared-cache");
        let search_sessions_dir = dir.join("lease/search-sessions");
        let collector_state_dir = dir.join("lease/collector-state");
        let runtime_cache_dir = dir.join("lease/runtime-cache");
        let mut script = TEST_HARNESSES_V1[4].to_owned();
        script = script.replace("__SERVER_PATH__", &js_string_literal(&server_path));
        script = script.replace(
            "__SHARED_CACHE_DIR__",
            &js_string_literal(&shared_cache_dir),
        );
        script = script.replace(
            "__SEARCH_SESSIONS_DIR__",
            &js_string_literal(&search_sessions_dir),
        );
        script = script.replace(
            "__COLLECTOR_STATE_DIR__",
            &js_string_literal(&collector_state_dir),
        );
        script = script.replace(
            "__RUNTIME_CACHE_DIR__",
            &js_string_literal(&runtime_cache_dir),
        );
        fs::write(&harness_path, script).expect("write split live smoke harness");
        run_node_harness(&harness_path);
    }

    #[test]
    fn generated_split_app_vault_dev_server_smoke_serves_auth_and_user_state() {
        let dir = temp_dir("split_app_vault_dev_smoke");
        AppInitArgs {
            output_dir: dir.clone(),
            app_name: "travel_ops".to_owned(),
            app_version: "1.0.0".to_owned(),
            template: AppInitTemplate::SplitApp,
            existing_repo: false,
            public_host: None,
            static_site_dist_dir: None,
            overwrite: false,
        }
        .run()
        .expect("split-app init should succeed");

        let server_path = dir.join("services/vault/dev-server.mjs");
        if !node_available() {
            let server = fs::read_to_string(&server_path).expect("read split vault dev server");
            assert!(server.contains("/auth/challenge"));
            assert!(server.contains("/auth/me"));
            assert!(server.contains("/v1/user/preferences"));
            assert!(server.contains("/v1/user/saved-searches"));
            return;
        }

        let harness_path = dir.join("split_app_vault_dev_smoke.mjs");
        let state_file = dir.join("services/vault/tmp/vault-dev-state.json");
        let mut script = TEST_HARNESSES_V1[5].to_owned();
        script = script.replace("__SERVER_PATH__", &js_string_literal(&server_path));
        script = script.replace("__STATE_FILE__", &js_string_literal(&state_file));
        fs::write(&harness_path, script).expect("write split vault dev smoke harness");
        run_node_harness(&harness_path);
    }

    #[test]
    fn generated_split_app_frontend_build_guard_enforces_live_same_host_api() {
        let dir = temp_dir("split_app_frontend_guard");
        AppInitArgs {
            output_dir: dir.clone(),
            app_name: "travel_ops".to_owned(),
            app_version: "1.0.0".to_owned(),
            template: AppInitTemplate::SplitApp,
            existing_repo: false,
            public_host: None,
            static_site_dist_dir: None,
            overwrite: false,
        }
        .run()
        .expect("split-app init should succeed");

        let guard_path = dir.join("frontend/scripts/validate-production-env.mjs");
        if !node_available() {
            let guard = fs::read_to_string(&guard_path).expect("read build guard");
            assert!(guard.contains("VITE_PUBLIC_API_BASE must be exactly '/api'"));
            assert!(guard.contains("VITE_DATA_MODE must be exactly 'live'"));
            return;
        }

        let success = Command::new("node")
            .arg(&guard_path)
            .env("VITE_PUBLIC_API_BASE", "/api")
            .env("VITE_DATA_MODE", "live")
            .output()
            .expect("run build guard success case");
        assert!(
            success.status.success(),
            "expected build guard success\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&success.stdout),
            String::from_utf8_lossy(&success.stderr)
        );

        let missing_api = Command::new("node")
            .arg(&guard_path)
            .env_remove("VITE_PUBLIC_API_BASE")
            .env("VITE_DATA_MODE", "live")
            .output()
            .expect("run missing api guard case");
        assert!(!missing_api.status.success());
        assert!(
            String::from_utf8_lossy(&missing_api.stderr)
                .contains("VITE_PUBLIC_API_BASE must be exactly '/api'")
        );

        let absolute_api = Command::new("node")
            .arg(&guard_path)
            .env("VITE_PUBLIC_API_BASE", "https://example.com/api")
            .env("VITE_DATA_MODE", "live")
            .output()
            .expect("run absolute api guard case");
        assert!(!absolute_api.status.success());
        assert!(
            String::from_utf8_lossy(&absolute_api.stderr)
                .contains("VITE_PUBLIC_API_BASE must be exactly '/api'")
        );

        let missing_mode = Command::new("node")
            .arg(&guard_path)
            .env("VITE_PUBLIC_API_BASE", "/api")
            .env_remove("VITE_DATA_MODE")
            .output()
            .expect("run missing mode guard case");
        assert!(!missing_mode.status.success());
        assert!(
            String::from_utf8_lossy(&missing_mode.stderr)
                .contains("VITE_DATA_MODE must be exactly 'live'")
        );

        let demo_mode = Command::new("node")
            .arg(&guard_path)
            .env("VITE_PUBLIC_API_BASE", "/api")
            .env("VITE_DATA_MODE", "demo")
            .output()
            .expect("run demo mode guard case");
        assert!(!demo_mode.status.success());
        assert!(
            String::from_utf8_lossy(&demo_mode.stderr)
                .contains("VITE_DATA_MODE must be exactly 'live'")
        );
    }

    #[test]
    fn app_manifest_static_site_publish_mode_defaults_to_root_binding() {
        let manifest = json::from_str::<SoracloudAppManifestV1>(STATIC_ASSETS_V1[12])
            .expect("legacy manifest should parse");

        assert_eq!(
            manifest
                .static_site
                .as_ref()
                .map(|site| site.publish_mode.as_str()),
            Some(APP_STATIC_SITE_PUBLISH_MODE_ROOT_BINDING)
        );
    }

    #[test]
    fn app_static_site_root_binding_plan_targets_public_host_for_root_binding() {
        let static_site = SoracloudAppStaticSiteV1 {
            dist_dir: "frontend/dist".to_owned(),
            mount_path: "/".to_owned(),
            publish_mode: APP_STATIC_SITE_PUBLISH_MODE_ROOT_BINDING.to_owned(),
            api_base_path: Some("/api".to_owned()),
            publish_label: None,
        };
        let publication = AppStaticSitePublishOutput {
            hostname: "travel-ops.sora".to_owned(),
            public_url: "https://travel-ops.sora/".to_owned(),
            cid_gateway_url: "https://travel-ops.sora/sorafs/cid/bafytest".to_owned(),
            content_cid: "bafytest".to_owned(),
            manifest_digest_hex: "abcd".repeat(16),
            manifest_id_hex: None,
        };

        let plan = plan_app_static_site_root_binding(
            "travel_ops",
            "https://travel-ops.sora",
            Some(&static_site),
            Some(&publication),
        )
        .expect("root binding plan should build")
        .expect("root binding plan should exist");

        assert_eq!(plan.target_host, "travel-ops.sora");
    }

    #[test]
    fn app_static_site_root_binding_plan_skips_cid_only_sites() {
        let static_site = SoracloudAppStaticSiteV1 {
            dist_dir: "frontend/dist".to_owned(),
            mount_path: "/".to_owned(),
            publish_mode: APP_STATIC_SITE_PUBLISH_MODE_CID_ONLY.to_owned(),
            api_base_path: Some("/api".to_owned()),
            publish_label: None,
        };
        let publication = AppStaticSitePublishOutput {
            hostname: "travel-ops.sora".to_owned(),
            public_url: "https://travel-ops.sora/".to_owned(),
            cid_gateway_url: "https://travel-ops.sora/sorafs/cid/bafytest".to_owned(),
            content_cid: "bafytest".to_owned(),
            manifest_digest_hex: "abcd".repeat(16),
            manifest_id_hex: None,
        };

        let plan = plan_app_static_site_root_binding(
            "travel_ops",
            "https://travel-ops.sora",
            Some(&static_site),
            Some(&publication),
        )
        .expect("cid-only plan should build");

        assert!(
            plan.is_none(),
            "cid-only apps must not create root binding plans"
        );
    }

    #[test]
    fn apply_app_static_site_root_binding_attaches_reserved_config_once() {
        let static_site = SoracloudAppStaticSiteV1 {
            dist_dir: "frontend/dist".to_owned(),
            mount_path: "/".to_owned(),
            publish_mode: APP_STATIC_SITE_PUBLISH_MODE_ROOT_BINDING.to_owned(),
            api_base_path: Some("/api".to_owned()),
            publish_label: None,
        };
        let publication = AppStaticSitePublishOutput {
            hostname: "travel-ops.sora".to_owned(),
            public_url: "https://travel-ops.sora/".to_owned(),
            cid_gateway_url: "https://travel-ops.sora/sorafs/cid/bafytest".to_owned(),
            content_cid: "bafytest".to_owned(),
            manifest_digest_hex: "abcd".repeat(16),
            manifest_id_hex: None,
        };
        let plan = plan_app_static_site_root_binding(
            "travel_ops",
            "https://travel-ops.sora",
            Some(&static_site),
            Some(&publication),
        )
        .expect("root binding plan should build")
        .expect("root binding plan should exist");

        let mut service = fixture_service();
        service.route = Some(SoraRouteTargetV1 {
            host: "travel-ops.sora".to_owned(),
            path_prefix: "/api".to_owned(),
            service_port: NonZeroU16::new(8787).expect("nonzero literal"),
            visibility: SoraRouteVisibilityV1::Public,
            tls_mode: SoraTlsModeV1::Required,
        });
        let mut initial_configs = BTreeMap::new();

        let attached = apply_app_static_site_root_binding(
            "travel_ops_live",
            &service,
            &mut initial_configs,
            Some(&plan),
            false,
        )
        .expect("binding attachment should succeed");
        assert!(
            attached,
            "matching public route should receive root binding"
        );
        assert!(initial_configs.contains_key(APP_STATIC_SITE_CONFIG_NAME));

        let mut second_service_configs = BTreeMap::new();
        let second_attach = apply_app_static_site_root_binding(
            "travel_ops_live",
            &service,
            &mut second_service_configs,
            Some(&plan),
            true,
        )
        .expect("second attachment should be skipped");
        assert!(!second_attach, "binding must only attach once");
    }

    #[test]
    fn ensure_app_static_site_root_binding_attached_errors_when_required_route_is_missing() {
        let plan = AppStaticSiteRootBindingPlan {
            target_host: "travel-ops.sora".to_owned(),
            binding_value: Json::from(norito::json!({ "schema_version": 1 })),
        };

        let err = ensure_app_static_site_root_binding_attached(Some(&plan), false)
            .expect_err("missing matching route must fail");
        assert!(err.to_string().contains(
            "app static site host `travel-ops.sora` has no matching public service route"
        ));
    }

    #[test]
    fn init_hayahi_app_template_scaffolds_real_ivm_api_project() {
        let dir = temp_dir("hayahi_app_template");
        let output = InitArgs {
            output_dir: dir.clone(),
            service_name: "hayahi_api".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::HayahiApp,
            overwrite: false,
        }
        .run()
        .expect("hayahi-app init should succeed");

        assert_eq!(output.template, "hayahi-app");
        assert!(dir.join("hayahi-app/package.json").exists());
        assert!(dir.join("hayahi-app/build.sh").exists());
        assert!(dir.join("hayahi-app/contract/hayahi_api.ko").exists());

        let readme =
            fs::read_to_string(dir.join("hayahi-app/README.md")).expect("read hayahi readme");
        assert!(readme.contains("build/hayahi-app-api.to"));
        assert!(readme.contains("sync-manifests"));
        assert!(readme.contains("/api/v1/user/preferences"));
        assert!(readme.contains("/api/v1/user/saved-searches"));
        assert!(readme.contains("/api/auth/challenge"));
        assert!(readme.contains("/api/v1/search"));

        let contract = fs::read_to_string(dir.join("hayahi-app/contract/hayahi_api.ko"))
            .expect("read hayahi contract");
        assert!(contract.contains("view fn serve_health"));
        assert!(contract.contains("view fn serve_state_overview"));
        assert!(contract.contains("view fn serve_collector_status"));
        assert!(contract.contains("view fn issue_auth_challenge"));
        assert!(contract.contains("view fn complete_auth_login"));
        assert!(contract.contains("view fn store_user_preferences"));
        assert!(contract.contains("view fn store_saved_search"));
        assert!(
            !contract.contains("TODO"),
            "placeholder TODO markers must be removed from hayahi-app scaffold"
        );

        let service: SoraServiceManifestV1 =
            load_json(&dir.join("service_manifest.json")).expect("service manifest");
        assert_eq!(
            service
                .route
                .as_ref()
                .map(|route| route.path_prefix.as_str()),
            Some("/api")
        );
        assert!(
            service
                .state_bindings
                .iter()
                .any(|binding| binding.key_prefix == "/state/hayahi/search/sessions"),
            "search session shared binding missing from hayahi-app template"
        );
        assert!(
            service
                .state_bindings
                .iter()
                .any(|binding| binding.key_prefix == "/state/hayahi/search/cache"),
            "search cache shared binding missing from hayahi-app template"
        );
        assert!(
            service
                .state_bindings
                .iter()
                .any(|binding| binding.key_prefix == "/state/hayahi/collectors/jobs"),
            "collector jobs shared binding missing from hayahi-app template"
        );
        assert!(
            service.state_bindings.iter().any(|binding| {
                binding.binding_name.as_ref() == "user_saved_searches"
                    && binding.encryption == SoraStateEncryptionV1::FheCiphertext
                    && binding.key_prefix == "/state/hayahi/users/saved_searches"
            }),
            "user_saved_searches private binding missing from hayahi-app template"
        );
        assert!(
            service.state_bindings.iter().any(|binding| {
                binding.binding_name.as_ref() == "user_preferences"
                    && binding.encryption == SoraStateEncryptionV1::FheCiphertext
                    && binding.key_prefix == "/state/hayahi/users/preferences"
            }),
            "user_preferences private binding missing from hayahi-app template"
        );
        assert_eq!(service.handlers.len(), 12);
        assert_eq!(service.handlers[0].class, SoraServiceHandlerClassV1::Query);
        assert_eq!(
            service.handlers[0].route_path.as_deref(),
            Some("/v1/health")
        );
        assert_eq!(service.handlers[6].class, SoraServiceHandlerClassV1::Update);
        assert_eq!(
            service.handlers[6]
                .mailbox
                .as_ref()
                .map(|mailbox| mailbox.queue_name.as_ref()),
            Some("auth_updates")
        );
        assert_eq!(
            service.handlers[8].class,
            SoraServiceHandlerClassV1::PrivateUpdate
        );
        assert_eq!(
            service.handlers[8].route_path.as_deref(),
            Some("/auth/login")
        );
        assert_eq!(service.artifacts.len(), 2);
        assert_eq!(service.artifacts[0].kind, SoraArtifactKindV1::Journal);
        assert_eq!(service.artifacts[1].kind, SoraArtifactKindV1::Checkpoint);
    }

    #[test]
    fn generated_webapp_auth_module_contains_replay_and_signature_guards() {
        let dir = temp_dir("webapp_auth_markers");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "agent_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::Webapp,
            overwrite: false,
        }
        .run()
        .expect("webapp init should succeed");

        let api = fs::read_to_string(dir.join("webapp/api/server.mjs")).expect("read api file");
        assert!(api.contains("AUTH_CHALLENGE_REPLAYED"));
        assert!(api.contains("AUTH_CHALLENGE_EXPIRED"));
        assert!(api.contains("AUTH_CHALLENGE_NOT_FOUND"));
        assert!(api.contains("AUTH_SIGNATURE_INVALID"));
        assert!(api.contains("AUTH_MESSAGE_VERSION"));
        assert!(api.contains("AUTH_REQUIRE_EXTERNAL_SHARED_STATE"));
        assert!(api.contains("__soracloudSharedStateAdapter"));
        assert!(api.contains("putIfAbsent"));
        assert!(api.contains("/state/auth/challenges"));
        assert!(api.contains("/state/auth/sessions"));
        assert!(api.contains("AUTH_CHALLENGE_EXPIRED_PREFIX"));
        assert!(api.contains("AUTH_CHALLENGE_CONSUME_LOCK_PREFIX"));
        assert!(api.contains("withAuthStateFileLock"));
        assert!(api.contains("sendInternalError"));
        assert!(api.contains("server.address()"));
    }

    #[test]
    fn generated_pii_app_auth_module_contains_replay_and_signature_guards() {
        let dir = temp_dir("pii_auth_markers");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "clinic_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::PiiApp,
            overwrite: false,
        }
        .run()
        .expect("pii-app init should succeed");

        let api =
            fs::read_to_string(dir.join("pii-app/api/server.mjs")).expect("read pii api file");
        assert!(api.contains("AUTH_CHALLENGE_REPLAYED"));
        assert!(api.contains("AUTH_CHALLENGE_EXPIRED"));
        assert!(api.contains("AUTH_CHALLENGE_NOT_FOUND"));
        assert!(api.contains("AUTH_SIGNATURE_INVALID"));
        assert!(api.contains("AUTH_MESSAGE_VERSION"));
        assert!(api.contains("AUTH_REQUIRE_EXTERNAL_SHARED_STATE"));
        assert!(api.contains("__soracloudSharedStateAdapter"));
        assert!(api.contains("putIfAbsent"));
        assert!(api.contains("/state/auth/challenges"));
        assert!(api.contains("/state/auth/sessions"));
        assert!(api.contains("AUTH_CHALLENGE_EXPIRED_PREFIX"));
        assert!(api.contains("AUTH_CHALLENGE_CONSUME_LOCK_PREFIX"));
        assert!(api.contains("withAuthStateFileLock"));
        assert!(api.contains("sendInternalError"));
        assert!(api.contains("server.address()"));
    }

    #[test]
    fn generated_hayahi_app_contract_contains_real_route_entrypoints() {
        let dir = temp_dir("hayahi_auth_markers");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "hayahi_api".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::HayahiApp,
            overwrite: false,
        }
        .run()
        .expect("hayahi-app init should succeed");

        let contract = fs::read_to_string(dir.join("hayahi-app/contract/hayahi_api.ko"))
            .expect("read hayahi contract");
        assert!(contract.contains("route: \"/api/v1/health\""));
        assert!(contract.contains("route: \"/api/v1/state/overview\""));
        assert!(contract.contains("route: \"/api/v1/collector/status\""));
        assert!(contract.contains("route: \"/api/auth/challenge\""));
        assert!(contract.contains("route: \"/api/auth/login\""));
        assert!(contract.contains("route: \"/api/auth/logout\""));
        assert!(contract.contains("route: \"/api/v1/user/preferences\""));
        assert!(contract.contains("route: \"/api/v1/user/saved-searches\""));
    }

    #[test]
    fn sync_manifests_updates_bundle_and_container_hashes() {
        let dir = temp_dir("sync_manifests");
        let mut container = fixture_container();
        container.env.insert(
            "PUBLIC_BASE_URL".to_owned(),
            "https://taira.sora.org".to_owned(),
        );
        let mut service = fixture_service();
        service.container.manifest_hash = Hash::prehashed([0x11; Hash::LENGTH]);
        let container_path = dir.join("container_manifest.json");
        let service_path = dir.join("service_manifest.json");
        let bundle_path = dir.join("hayahi-app-api.to");
        write_json(&container_path, &container).expect("write container");
        write_json(&service_path, &service).expect("write service");
        fs::write(&bundle_path, b"hayahi-ivm-bundle").expect("write bundle");

        let output = SyncManifestsArgs {
            app_manifest: None,
            container: container_path.clone(),
            service: service_path.clone(),
            bundle_file: Some(bundle_path.clone()),
        }
        .run()
        .expect("sync manifests should succeed");

        let synced_container: SoraContainerManifestV1 =
            load_json(&container_path).expect("synced container");
        let synced_service: SoraServiceManifestV1 =
            load_json(&service_path).expect("synced service");
        assert_eq!(
            synced_container.bundle_hash,
            Hash::new(b"hayahi-ivm-bundle")
        );
        assert_eq!(
            synced_service.container.manifest_hash,
            Hash::new(Encode::encode(&synced_container))
        );
        assert_eq!(
            synced_service.container.expected_schema_version,
            synced_container.schema_version
        );
        assert_eq!(output.bundle_hash, Some(synced_container.bundle_hash));
        assert_eq!(
            output.container_manifest_hash,
            Some(Hash::new(Encode::encode(&synced_container)))
        );
    }

    #[test]
    fn sync_manifests_app_manifest_refreshes_every_service_pair() {
        let dir = temp_dir("sync_manifests_app");
        let manifest_path = dir.join("app_manifest.json");

        let live_bundle =
            build_split_app_live_service_bundle("travel_ops", "travel-ops.sora", "1.0.0")
                .expect("build live bundle");
        let vault_bundle =
            build_split_app_vault_service_bundle("travel_ops", "travel-ops.sora", "1.0.0")
                .expect("build vault bundle");

        let live_dir = dir.join("services/live");
        let vault_dir = dir.join("services/vault");
        fs::create_dir_all(live_dir.join("build")).expect("create live build dir");
        fs::create_dir_all(vault_dir.join("build")).expect("create vault build dir");
        write_json(
            &live_dir.join("container_manifest.json"),
            &live_bundle.container,
        )
        .expect("write live container");
        write_json(
            &live_dir.join("service_manifest.json"),
            &live_bundle.service,
        )
        .expect("write live service");
        write_json(
            &vault_dir.join("container_manifest.json"),
            &vault_bundle.container,
        )
        .expect("write vault container");
        write_json(
            &vault_dir.join("service_manifest.json"),
            &vault_bundle.service,
        )
        .expect("write vault service");
        fs::write(live_dir.join("build/live-api.tgz"), b"live-api-bundle")
            .expect("write live bundle");
        fs::write(vault_dir.join("build/vault-api.to"), b"vault-api-bundle")
            .expect("write vault bundle");

        let manifest = SoracloudAppManifestV1 {
            schema_version: SORACLOUD_APP_MANIFEST_VERSION_V1,
            app_name: "travel_ops".to_owned(),
            app_version: Some("1.0.0".to_owned()),
            public_url: "https://travel-ops.sora".to_owned(),
            static_site: Some(SoracloudAppStaticSiteV1 {
                dist_dir: "frontend/dist".to_owned(),
                mount_path: "/".to_owned(),
                publish_mode: APP_STATIC_SITE_PUBLISH_MODE_CID_ONLY.to_owned(),
                api_base_path: Some("/api".to_owned()),
                publish_label: None,
            }),
            services: vec![
                SoracloudAppServiceRefV1 {
                    service_name: live_bundle.service.service_name.to_string(),
                    container_manifest: "services/live/container_manifest.json".to_owned(),
                    service_manifest: "services/live/service_manifest.json".to_owned(),
                    bundle_file: Some("services/live/build/live-api.tgz".to_owned()),
                    initial_configs: None,
                    initial_secrets: None,
                },
                SoracloudAppServiceRefV1 {
                    service_name: vault_bundle.service.service_name.to_string(),
                    container_manifest: "services/vault/container_manifest.json".to_owned(),
                    service_manifest: "services/vault/service_manifest.json".to_owned(),
                    bundle_file: Some("services/vault/build/vault-api.to".to_owned()),
                    initial_configs: None,
                    initial_secrets: None,
                },
            ],
        };
        write_json(&manifest_path, &manifest).expect("write app manifest");

        let output = SyncManifestsArgs {
            app_manifest: Some(manifest_path.clone()),
            container: dir.join("unused-container.json"),
            service: dir.join("unused-service.json"),
            bundle_file: None,
        }
        .run()
        .expect("app sync should succeed");

        assert_eq!(
            output.app_manifest_path.as_deref(),
            Some(manifest_path.to_string_lossy().as_ref())
        );
        assert_eq!(output.services.len(), 2);
        assert!(
            output
                .services
                .iter()
                .any(|service| service.bundle_hash == Hash::new(b"live-api-bundle"))
        );
        assert!(
            output
                .services
                .iter()
                .any(|service| service.bundle_hash == Hash::new(b"vault-api-bundle"))
        );
    }

    #[test]
    fn sync_manifests_generated_split_app_scaffold_refreshes_service_refs() {
        let dir = temp_dir("sync_manifests_generated_split_app");
        AppInitArgs {
            output_dir: dir.clone(),
            app_name: "travel_ops".to_owned(),
            app_version: "1.0.0".to_owned(),
            template: AppInitTemplate::SplitApp,
            existing_repo: false,
            public_host: None,
            static_site_dist_dir: None,
            overwrite: false,
        }
        .run()
        .expect("split-app init should succeed");

        fs::create_dir_all(dir.join("services/live/build")).expect("create live build dir");
        fs::create_dir_all(dir.join("services/vault/build")).expect("create vault build dir");
        fs::write(
            dir.join("services/live/build/live-api.tgz"),
            b"scaffold-live-bundle",
        )
        .expect("write live bundle");
        fs::write(
            dir.join("services/vault/build/vault-api.to"),
            b"scaffold-vault-bundle",
        )
        .expect("write vault bundle");

        let manifest_path = dir.join("app_manifest.json");
        let output = SyncManifestsArgs {
            app_manifest: Some(manifest_path.clone()),
            container: dir.join("unused-container.json"),
            service: dir.join("unused-service.json"),
            bundle_file: None,
        }
        .run()
        .expect("app sync should succeed");

        assert_eq!(
            output.app_manifest_path.as_deref(),
            Some(manifest_path.to_string_lossy().as_ref())
        );
        assert_eq!(output.services.len(), 2);
        assert!(
            output
                .services
                .iter()
                .any(|service| service.bundle_hash == Hash::new(b"scaffold-live-bundle"))
        );
        assert!(
            output
                .services
                .iter()
                .any(|service| service.bundle_hash == Hash::new(b"scaffold-vault-bundle"))
        );

        let live_container: SoraContainerManifestV1 =
            load_json(&dir.join("services/live/container_manifest.json")).expect("live container");
        let live_service: SoraServiceManifestV1 =
            load_json(&dir.join("services/live/service_manifest.json")).expect("live service");
        assert_eq!(
            live_container.bundle_hash,
            Hash::new(b"scaffold-live-bundle")
        );
        assert_eq!(
            live_service.container.manifest_hash,
            Hash::new(Encode::encode(&live_container))
        );

        let vault_container: SoraContainerManifestV1 =
            load_json(&dir.join("services/vault/container_manifest.json"))
                .expect("vault container");
        let vault_service: SoraServiceManifestV1 =
            load_json(&dir.join("services/vault/service_manifest.json")).expect("vault service");
        assert_eq!(
            vault_container.bundle_hash,
            Hash::new(b"scaffold-vault-bundle")
        );
        assert_eq!(
            vault_service.container.manifest_hash,
            Hash::new(Encode::encode(&vault_container))
        );
    }

    #[test]
    fn sync_manifests_generated_single_api_scaffold_refreshes_service_refs() {
        let dir = temp_dir("sync_manifests_generated_single_api");
        AppInitArgs {
            output_dir: dir.clone(),
            app_name: "travel_ops".to_owned(),
            app_version: "1.0.0".to_owned(),
            template: AppInitTemplate::SingleApi,
            existing_repo: false,
            public_host: None,
            static_site_dist_dir: None,
            overwrite: false,
        }
        .run()
        .expect("single-api init should succeed");

        fs::create_dir_all(dir.join("services/api/build")).expect("create api build dir");
        fs::write(
            dir.join("services/api/build/api-service.to"),
            b"scaffold-api-bundle",
        )
        .expect("write api bundle");

        let manifest_path = dir.join("app_manifest.json");
        let output = SyncManifestsArgs {
            app_manifest: Some(manifest_path.clone()),
            container: dir.join("unused-container.json"),
            service: dir.join("unused-service.json"),
            bundle_file: None,
        }
        .run()
        .expect("app sync should succeed");

        assert_eq!(
            output.app_manifest_path.as_deref(),
            Some(manifest_path.to_string_lossy().as_ref())
        );
        assert_eq!(output.services.len(), 1);
        assert_eq!(
            output.services[0].bundle_hash,
            Hash::new(b"scaffold-api-bundle")
        );

        let container: SoraContainerManifestV1 =
            load_json(&dir.join("services/api/container_manifest.json")).expect("container");
        let service: SoraServiceManifestV1 =
            load_json(&dir.join("services/api/service_manifest.json")).expect("service");
        assert_eq!(container.bundle_hash, Hash::new(b"scaffold-api-bundle"));
        assert_eq!(
            service.container.manifest_hash,
            Hash::new(Encode::encode(&container))
        );
    }

    #[test]
    fn app_status_filters_control_plane_status_to_split_app_services() {
        install_mock_protected_read_signer();
        let dir = temp_dir("split_app_status");
        AppInitArgs {
            output_dir: dir.clone(),
            app_name: "travel_ops".to_owned(),
            app_version: "1.0.0".to_owned(),
            template: AppInitTemplate::SplitApp,
            existing_repo: false,
            public_host: None,
            static_site_dist_dir: None,
            overwrite: false,
        }
        .run()
        .expect("split-app init should succeed");

        let payload = norito::json!({
            "schema_version": 1,
            "control_plane": {
                "service_count": 3,
                "services": [
                    {
                        "service_name": "travel-ops_live",
                        "current_version": "1.0.0",
                        "execution_plane": "HttpService"
                    },
                    {
                        "service_name": "travel-ops_vault",
                        "current_version": "1.0.0",
                        "execution_plane": "DeterministicService"
                    },
                    {
                        "service_name": "unrelated_service",
                        "current_version": "9.9.9",
                        "execution_plane": "HttpService"
                    }
                ]
            }
        });
        let server = MockHttpServer::start(BTreeMap::from([(
            "/v1/soracloud/status".to_owned(),
            MockHttpResponse {
                content_type: "application/json",
                body: json::to_vec(&payload).expect("encode status payload"),
            },
        )]));

        let output = AppStatusArgs {
            manifest: dir.join("app_manifest.json"),
            torii_url: Some(server.base_url.clone()),
            api_token: None,
            timeout_secs: 5,
        }
        .run()
        .expect("app status should succeed");

        assert_eq!(output.app_name, "travel_ops");
        assert_eq!(output.hostname, "travel-ops.sora");
        assert_eq!(output.public_url, "https://travel-ops.sora");
        assert!(output.manifest_path.ends_with("app_manifest.json"));
        assert!(output.workspace_dir.contains("split_app_status"));
        assert!(
            output
                .workspace_scripts
                .local_dev
                .as_deref()
                .is_some_and(|path| path.ends_with("dev.sh"))
        );
        assert!(
            output
                .workspace_scripts
                .build_and_sync
                .as_deref()
                .is_some_and(|path| path.ends_with("build-and-sync.sh"))
        );
        assert!(
            output
                .workspace_scripts
                .deploy
                .as_deref()
                .is_some_and(|path| path.ends_with("deploy.sh"))
        );
        assert!(
            output
                .workspace_scripts
                .upgrade
                .as_deref()
                .is_some_and(|path| path.ends_with("upgrade.sh"))
        );
        assert_eq!(
            output
                .static_site
                .as_ref()
                .map(|site| site.publish_mode.as_str()),
            Some(APP_STATIC_SITE_PUBLISH_MODE_CID_ONLY)
        );
        assert_eq!(
            output
                .frontend
                .as_ref()
                .map(|frontend| frontend.publish_mode.as_str()),
            Some(APP_STATIC_SITE_PUBLISH_MODE_CID_ONLY)
        );
        assert_eq!(
            output
                .frontend
                .as_ref()
                .and_then(|frontend| frontend.cid_gateway_url_template.as_deref()),
            Some("https://travel-ops.sora/sorafs/cid/<cid>")
        );
        assert_eq!(
            output
                .frontend
                .as_ref()
                .and_then(|frontend| frontend.root_binding_url.as_deref()),
            None
        );
        assert!(output.has_mixed_planes);
        assert_eq!(output.hosted_http_service_count, 1);
        assert_eq!(output.deterministic_service_count, 1);
        assert_eq!(output.services.len(), 2);
        assert!(output.routes.iter().any(|route| {
            route.service_name == "travel-ops_live"
                && route.route_kind == "hosted_http_prefix"
                && route.path == "/api/v1"
        }));
        assert!(output.routes.iter().any(|route| {
            route.service_name == "travel-ops_vault"
                && route.route_kind == "handler"
                && route.handler_name.as_deref() == Some("auth_me")
                && route.path == "/api/auth/me"
        }));
        let live = output
            .services
            .iter()
            .find(|service| service.service_name == "travel-ops_live")
            .expect("app status should retain the live service entry");
        assert!(live.present_in_control_plane);
        assert_eq!(live.execution_plane, "HttpService");
        assert_eq!(live.runtime, "Inrou");
        assert_eq!(live.route_path_prefix.as_deref(), Some("/api/v1"));
        assert!(
            live.container_manifest_path
                .ends_with("services/live/container_manifest.json")
        );
        assert!(
            live.service_manifest_path
                .ends_with("services/live/service_manifest.json")
        );
        assert!(live.workspace_dir.ends_with("services/live"));
        assert!(
            live.workspace_scripts
                .dev
                .as_deref()
                .is_some_and(|path| path.ends_with("services/live/dev.sh"))
        );
        assert!(
            live.workspace_scripts
                .build
                .as_deref()
                .is_some_and(|path| path.ends_with("services/live/build.sh"))
        );
        assert!(live.workspace_scripts.verify_build.is_none());
        assert_eq!(
            live.status
                .as_ref()
                .and_then(|status| status.get("current_version"))
                .and_then(norito::json::Value::as_str),
            Some("1.0.0")
        );

        let vault = output
            .services
            .iter()
            .find(|service| service.service_name == "travel-ops_vault")
            .expect("app status should retain the vault service entry");
        assert!(vault.present_in_control_plane);
        assert_eq!(vault.execution_plane, "DeterministicService");
        assert_eq!(vault.runtime, "Ivm");
        assert_eq!(vault.route_path_prefix.as_deref(), Some("/api"));
        assert!(
            vault
                .container_manifest_path
                .ends_with("services/vault/container_manifest.json")
        );
        assert!(
            vault
                .service_manifest_path
                .ends_with("services/vault/service_manifest.json")
        );
        assert!(vault.workspace_dir.ends_with("services/vault"));
        assert!(
            vault
                .workspace_scripts
                .dev
                .as_deref()
                .is_some_and(|path| path.ends_with("services/vault/dev.sh"))
        );
        assert!(
            vault
                .workspace_scripts
                .build
                .as_deref()
                .is_some_and(|path| path.ends_with("services/vault/build.sh"))
        );
        assert!(
            vault
                .workspace_scripts
                .verify_build
                .as_deref()
                .is_some_and(|path| path.ends_with("services/vault/verify-build.sh"))
        );
        assert_eq!(
            vault
                .status
                .as_ref()
                .and_then(|status| status.get("current_version"))
                .and_then(norito::json::Value::as_str),
            Some("1.0.0")
        );
    }

    #[test]
    fn app_status_keeps_missing_manifest_services_visible() {
        install_mock_protected_read_signer();
        let dir = temp_dir("split_app_status_missing_service");
        AppInitArgs {
            output_dir: dir.clone(),
            app_name: "travel_ops".to_owned(),
            app_version: "1.0.0".to_owned(),
            template: AppInitTemplate::SplitApp,
            existing_repo: false,
            public_host: None,
            static_site_dist_dir: None,
            overwrite: false,
        }
        .run()
        .expect("split-app init should succeed");

        let payload = norito::json!({
            "schema_version": 1,
            "control_plane": {
                "service_count": 1,
                "services": [
                    {
                        "service_name": "travel-ops_live",
                        "current_version": "1.0.0",
                        "execution_plane": "HttpService"
                    }
                ]
            }
        });
        let server = MockHttpServer::start(BTreeMap::from([(
            "/v1/soracloud/status".to_owned(),
            MockHttpResponse {
                content_type: "application/json",
                body: json::to_vec(&payload).expect("encode status payload"),
            },
        )]));

        let output = AppStatusArgs {
            manifest: dir.join("app_manifest.json"),
            torii_url: Some(server.base_url.clone()),
            api_token: None,
            timeout_secs: 5,
        }
        .run()
        .expect("app status should succeed");

        assert!(output.manifest_path.ends_with("app_manifest.json"));
        assert_eq!(output.hostname, "travel-ops.sora");
        assert!(
            output
                .workspace_dir
                .contains("split_app_status_missing_service")
        );
        assert!(
            output
                .workspace_scripts
                .deploy
                .as_deref()
                .is_some_and(|path| path.ends_with("deploy.sh"))
        );
        assert!(
            output
                .workspace_scripts
                .upgrade
                .as_deref()
                .is_some_and(|path| path.ends_with("upgrade.sh"))
        );
        assert_eq!(output.services.len(), 2);
        let live = output
            .services
            .iter()
            .find(|service| service.service_name == "travel-ops_live")
            .expect("live service should remain present");
        assert!(live.present_in_control_plane);
        assert!(live.status.is_some());

        let vault = output
            .services
            .iter()
            .find(|service| service.service_name == "travel-ops_vault")
            .expect("vault service should remain visible even when absent");
        assert!(!vault.present_in_control_plane);
        assert!(vault.status.is_none());
        assert!(output.routes.iter().any(|route| {
            route.service_name == "travel-ops_live"
                && route.route_kind == "hosted_http_prefix"
                && route.path == "/api/v1"
        }));
        assert!(output.routes.iter().any(|route| {
            route.service_name == "travel-ops_vault"
                && route.route_kind == "handler"
                && route.handler_name.as_deref() == Some("auth_me")
                && route.path == "/api/auth/me"
        }));
        assert!(
            vault.notes.iter().any(|note| {
                note.contains("no matching Torii control-plane entry was returned")
            })
        );
    }

    #[test]
    fn app_status_projects_single_api_frontend_root_binding_url() {
        install_mock_protected_read_signer();
        let dir = temp_dir("single_api_status_root_binding");
        AppInitArgs {
            output_dir: dir.clone(),
            app_name: "travel_ops".to_owned(),
            app_version: "1.0.0".to_owned(),
            template: AppInitTemplate::SingleApi,
            existing_repo: false,
            public_host: None,
            static_site_dist_dir: None,
            overwrite: false,
        }
        .run()
        .expect("single-api init should succeed");

        let payload = norito::json!({
            "schema_version": 1,
            "control_plane": {
                "service_count": 1,
                "services": [
                    {
                        "service_name": "travel-ops_api",
                        "current_version": "1.0.0",
                        "execution_plane": "DeterministicService"
                    }
                ]
            }
        });
        let server = MockHttpServer::start(BTreeMap::from([(
            "/v1/soracloud/status".to_owned(),
            MockHttpResponse {
                content_type: "application/json",
                body: json::to_vec(&payload).expect("encode status payload"),
            },
        )]));

        let output = AppStatusArgs {
            manifest: dir.join("app_manifest.json"),
            torii_url: Some(server.base_url.clone()),
            api_token: None,
            timeout_secs: 5,
        }
        .run()
        .expect("app status should succeed");

        assert!(output.manifest_path.ends_with("app_manifest.json"));
        assert_eq!(output.hostname, "travel-ops.sora");
        assert!(
            output
                .workspace_dir
                .contains("single_api_status_root_binding")
        );
        assert!(
            output
                .workspace_scripts
                .deploy
                .as_deref()
                .is_some_and(|path| path.ends_with("deploy.sh"))
        );
        assert!(
            output
                .workspace_scripts
                .upgrade
                .as_deref()
                .is_some_and(|path| path.ends_with("upgrade.sh"))
        );
        assert!(!output.has_mixed_planes);
        assert_eq!(output.hosted_http_service_count, 0);
        assert_eq!(output.deterministic_service_count, 1);
        assert_eq!(
            output
                .frontend
                .as_ref()
                .map(|frontend| frontend.publish_mode.as_str()),
            Some(APP_STATIC_SITE_PUBLISH_MODE_ROOT_BINDING)
        );
        assert_eq!(
            output
                .frontend
                .as_ref()
                .and_then(|frontend| frontend.root_binding_url.as_deref()),
            Some("https://travel-ops.sora/")
        );
        assert_eq!(
            output
                .frontend
                .as_ref()
                .and_then(|frontend| frontend.cid_gateway_url_template.as_deref()),
            None
        );
        assert!(output
            .routes
            .iter()
            .any(|route| route.service_name == "travel-ops_api" && route.path == "/api/healthz"));
    }

    #[test]
    fn app_deploy_single_api_root_binding_injects_reserved_static_site_config() {
        let dir = temp_dir("single_api_root_binding_deploy");
        AppInitArgs {
            output_dir: dir.clone(),
            app_name: "travel_ops".to_owned(),
            app_version: "1.0.0".to_owned(),
            template: AppInitTemplate::SingleApi,
            existing_repo: false,
            public_host: None,
            static_site_dist_dir: None,
            overwrite: false,
        }
        .run()
        .expect("single-api init should succeed");

        fs::create_dir_all(dir.join("web/dist")).expect("create web dist dir");
        fs::write(
            dir.join("web/dist/index.html"),
            "<!doctype html><title>Travel Ops</title>",
        )
        .expect("write web index");
        fs::create_dir_all(dir.join("services/api/build")).expect("create api build dir");
        fs::write(
            dir.join("services/api/build/api-service.to"),
            b"deploy-single-api-bundle",
        )
        .expect("write api bundle");

        let status_payload = mock_control_plane_status_payload(&["travel-ops_api"]);
        let draft_response = norito::json!({ "tx_instructions": [] });
        let server = MockHttpServer::start(BTreeMap::from([
            (
                "/v1/sorafs/pin/register".to_owned(),
                MockHttpResponse {
                    content_type: "application/json",
                    body: json::to_vec(&norito::json!({ "ok": true }))
                        .expect("encode pin register response"),
                },
            ),
            (
                "/v1/soracloud/deploy".to_owned(),
                MockHttpResponse {
                    content_type: "application/json",
                    body: json::to_vec(&draft_response).expect("encode deploy draft response"),
                },
            ),
            (
                "/v1/soracloud/status".to_owned(),
                MockHttpResponse {
                    content_type: "application/json",
                    body: json::to_vec(&status_payload).expect("encode status response"),
                },
            ),
        ]));

        let key_pair = soracloud_fixture_key_pair(0x43);
        let authority = AccountId::new(key_pair.public_key().clone());
        install_mock_submission_config(&authority, &key_pair);
        let output = AppDeployArgs {
            manifest: dir.join("app_manifest.json"),
            torii_url: Some(server.base_url.clone()),
            api_token: None,
            timeout_secs: 5,
        }
        .run(MutationMode::Deploy, &authority, &key_pair)
        .expect("app deploy should succeed");

        assert_eq!(output.hostname, "travel-ops.sora");
        assert!(output.manifest_path.ends_with("app_manifest.json"));
        assert!(
            output
                .workspace_dir
                .contains("single_api_root_binding_deploy")
        );
        assert!(
            output
                .workspace_scripts
                .deploy
                .as_deref()
                .is_some_and(|path| path.ends_with("deploy.sh"))
        );
        assert!(
            output
                .workspace_scripts
                .upgrade
                .as_deref()
                .is_some_and(|path| path.ends_with("upgrade.sh"))
        );
        assert!(!output.has_mixed_planes);
        assert_eq!(output.hosted_http_service_count, 0);
        assert_eq!(output.deterministic_service_count, 1);
        assert_eq!(output.services.len(), 1);
        assert!(output
            .routes
            .iter()
            .any(|route| route.service_name == "travel-ops_api" && route.path == "/api/healthz"));
        assert_eq!(
            output
                .frontend
                .as_ref()
                .map(|frontend| frontend.publish_mode.as_str()),
            Some(APP_STATIC_SITE_PUBLISH_MODE_ROOT_BINDING)
        );
        assert_eq!(
            output
                .frontend
                .as_ref()
                .and_then(|frontend| frontend.root_binding_url.as_deref()),
            Some("https://travel-ops.sora/")
        );
        let api_service = output
            .services
            .iter()
            .find(|service| service.service_name == "travel-ops_api")
            .expect("single-api deploy should retain the API manifest entry");
        assert_eq!(api_service.execution_plane, "DeterministicService");
        assert_eq!(api_service.runtime, "Ivm");
        assert_eq!(api_service.route_path_prefix.as_deref(), Some("/api"));
        assert!(api_service.workspace_dir.ends_with("services/api"));
        assert!(
            api_service
                .workspace_scripts
                .dev
                .as_deref()
                .is_some_and(|path| path.ends_with("services/api/dev.sh"))
        );
        assert!(
            api_service
                .workspace_scripts
                .build
                .as_deref()
                .is_some_and(|path| path.ends_with("services/api/build.sh"))
        );
        assert!(
            api_service
                .workspace_scripts
                .verify_build
                .as_deref()
                .is_some_and(|path| path.ends_with("services/api/verify-build.sh"))
        );
        assert!(
            api_service
                .notes
                .iter()
                .any(|note| note.contains("deterministic IVM"))
        );
        let publication = output
            .published_static_site
            .as_ref()
            .expect("root-binding app should publish a static site");
        assert_eq!(publication.public_url, "https://travel-ops.sora/");
        assert_eq!(publication.manifest_id_hex, None);
        assert!(publication.content_cid.starts_with('b'));
        assert_eq!(
            publication.cid_gateway_url,
            format!(
                "https://travel-ops.sora/sorafs/cid/{}",
                publication.content_cid
            )
        );
        assert!(server.requests().iter().any(|request| {
            request.method == "POST" && request.path == "/v1/sorafs/pin/register"
        }));
        let deploy_request = server
            .requests()
            .into_iter()
            .find(|request| request.method == "POST" && request.path == "/v1/soracloud/deploy")
            .expect("deploy request should be captured");
        let deploy_body: norito::json::Value =
            json::from_slice(&deploy_request.body).expect("decode deploy request");
        let initial_configs = deploy_body
            .get("initial_service_configs")
            .and_then(norito::json::Value::as_object)
            .expect("deploy request must include initial service configs");
        let binding = initial_configs
            .get(APP_STATIC_SITE_CONFIG_NAME)
            .expect("root-binding deploy must attach reserved static-site config");
        assert_eq!(
            binding
                .get("hostname")
                .and_then(norito::json::Value::as_str),
            Some("travel-ops.sora")
        );
        assert_eq!(
            binding
                .get("mount_path")
                .and_then(norito::json::Value::as_str),
            Some("/")
        );
        assert_eq!(
            binding
                .get("api_base_path")
                .and_then(norito::json::Value::as_str),
            Some("/api")
        );
    }

    #[test]
    fn app_deploy_rejects_app_service_name_mismatch_before_network_mutation() {
        let dir = temp_dir("app_deploy_service_name_mismatch");
        AppInitArgs {
            output_dir: dir.clone(),
            app_name: "travel_ops".to_owned(),
            app_version: "1.0.0".to_owned(),
            template: AppInitTemplate::SplitApp,
            existing_repo: false,
            public_host: None,
            static_site_dist_dir: None,
            overwrite: false,
        }
        .run()
        .expect("split-app init should succeed");

        let manifest_path = dir.join("app_manifest.json");
        let mut manifest: SoracloudAppManifestV1 = load_json(&manifest_path).expect("app manifest");
        manifest.services[0].service_name = "wrong_live_name".to_owned();
        write_json(&manifest_path, &manifest).expect("write mismatched app manifest");

        let server = MockHttpServer::start(BTreeMap::new());
        let key_pair = soracloud_fixture_key_pair(0x44);
        let authority = AccountId::new(key_pair.public_key().clone());
        install_mock_submission_config(&authority, &key_pair);
        let error = AppDeployArgs {
            manifest: manifest_path,
            torii_url: Some(server.base_url.clone()),
            api_token: None,
            timeout_secs: 5,
        }
        .run(MutationMode::Deploy, &authority, &key_pair)
        .expect_err("app deploy should fail on mismatched service name");

        assert!(error.to_string().contains("wrong_live_name"));
        assert!(
            server.requests().is_empty(),
            "preflight mismatch should fail before any Soracloud or Sorafs network mutation"
        );
    }

    #[test]
    fn app_deploy_uses_app_level_infra_endpoint_when_available() {
        let dir = temp_dir("app_deploy_app_infra_endpoint");
        AppInitArgs {
            output_dir: dir.clone(),
            app_name: "travel_ops".to_owned(),
            app_version: "1.0.0".to_owned(),
            template: AppInitTemplate::SingleApi,
            existing_repo: false,
            public_host: None,
            static_site_dist_dir: None,
            overwrite: false,
        }
        .run()
        .expect("single-api init should succeed");

        let manifest_path = dir.join("app_manifest.json");
        let mut manifest: SoracloudAppManifestV1 = load_json(&manifest_path).expect("app manifest");
        manifest.static_site = None;
        write_json(&manifest_path, &manifest).expect("write app manifest without static site");
        fs::create_dir_all(dir.join("services/api/build")).expect("create api build dir");
        fs::write(
            dir.join("services/api/build/api-service.to"),
            b"app-infra-deploy-bundle",
        )
        .expect("write api bundle");

        let draft_response = norito::json!({ "tx_instructions": [] });
        let server = MockHttpServer::start(BTreeMap::from([
            (
                "/v1/sorafs/pin/register".to_owned(),
                MockHttpResponse {
                    content_type: "application/json",
                    body: json::to_vec(&norito::json!({ "ok": true }))
                        .expect("encode public discovery pin register response"),
                },
            ),
            (
                "/v1/soracloud/apps/deploy".to_owned(),
                MockHttpResponse {
                    content_type: "application/json",
                    body: json::to_vec(&draft_response).expect("encode app deploy draft response"),
                },
            ),
        ]));

        let key_pair = soracloud_fixture_key_pair(0x45);
        let authority = AccountId::new(key_pair.public_key().clone());
        install_mock_submission_config(&authority, &key_pair);
        let output = AppDeployArgs {
            manifest: manifest_path,
            torii_url: Some(server.base_url.clone()),
            api_token: None,
            timeout_secs: 5,
        }
        .run(MutationMode::Deploy, &authority, &key_pair)
        .expect("app deploy should use app infra endpoint");

        assert!(output.app_infra_manifest_hash.is_some());
        assert!(output.app_infra_response.is_some());
        assert!(
            output
                .notes
                .iter()
                .any(|note| { note.contains("canonical app-level Soracloud infra request") })
        );
        let requests = server.requests();
        assert!(requests.iter().any(|request| {
            request.method == "POST" && request.path == "/v1/soracloud/apps/deploy"
        }));
        assert!(
            !requests.iter().any(|request| {
                request.method == "POST" && request.path == "/v1/soracloud/deploy"
            })
        );
        let app_request = requests
            .iter()
            .find(|request| request.path == "/v1/soracloud/apps/deploy")
            .expect("app infra deploy request should be captured");
        let body: norito::json::Value =
            json::from_slice(&app_request.body).expect("decode app deploy request");
        assert_eq!(
            body.get("deploy_services")
                .and_then(norito::json::Value::as_array)
                .map(Vec::len),
            Some(1)
        );
        assert_eq!(
            body.get("manifest")
                .and_then(|manifest| manifest.get("app_version"))
                .and_then(norito::json::Value::as_str),
            Some("1.0.0")
        );
    }

    #[test]
    fn app_deploy_split_app_cid_only_skips_reserved_static_site_config() {
        let dir = temp_dir("split_app_cid_only_deploy");
        AppInitArgs {
            output_dir: dir.clone(),
            app_name: "travel_ops".to_owned(),
            app_version: "1.0.0".to_owned(),
            template: AppInitTemplate::SplitApp,
            existing_repo: false,
            public_host: None,
            static_site_dist_dir: None,
            overwrite: false,
        }
        .run()
        .expect("split-app init should succeed");

        fs::create_dir_all(dir.join("frontend/dist")).expect("create frontend dist dir");
        fs::write(
            dir.join("frontend/dist/index.html"),
            "<!doctype html><title>Travel Ops Split</title>",
        )
        .expect("write frontend index");
        fs::create_dir_all(dir.join("services/live/build")).expect("create live build dir");
        fs::create_dir_all(dir.join("services/vault/build")).expect("create vault build dir");
        write_test_inrou_guest_images(&dir.join("services/live/inrou"), "deploy");
        fs::write(
            dir.join("services/live/build/live-api.tgz"),
            b"deploy-live-bundle",
        )
        .expect("write live bundle");
        fs::write(
            dir.join("services/vault/build/vault-api.to"),
            b"deploy-vault-bundle",
        )
        .expect("write vault bundle");

        let status_payload =
            mock_control_plane_status_payload(&["travel-ops_live", "travel-ops_vault"]);
        let draft_response = norito::json!({ "tx_instructions": [] });
        let server = MockHttpServer::start(BTreeMap::from([
            (
                "/v1/sorafs/pin/register".to_owned(),
                MockHttpResponse {
                    content_type: "application/json",
                    body: json::to_vec(&norito::json!({ "ok": true }))
                        .expect("encode pin register response"),
                },
            ),
            (
                "/v1/soracloud/deploy".to_owned(),
                MockHttpResponse {
                    content_type: "application/json",
                    body: json::to_vec(&draft_response).expect("encode deploy draft response"),
                },
            ),
            (
                "/v1/soracloud/status".to_owned(),
                MockHttpResponse {
                    content_type: "application/json",
                    body: json::to_vec(&status_payload).expect("encode status response"),
                },
            ),
        ]));

        let key_pair = soracloud_fixture_key_pair(0x46);
        let authority = AccountId::new(key_pair.public_key().clone());
        install_mock_submission_config(&authority, &key_pair);
        let output = AppDeployArgs {
            manifest: dir.join("app_manifest.json"),
            torii_url: Some(server.base_url.clone()),
            api_token: None,
            timeout_secs: 5,
        }
        .run(MutationMode::Deploy, &authority, &key_pair)
        .expect("split-app deploy should succeed");

        assert_eq!(output.hostname, "travel-ops.sora");
        assert!(output.manifest_path.ends_with("app_manifest.json"));
        assert!(output.workspace_dir.contains("split_app_cid_only_deploy"));
        assert!(
            output
                .workspace_scripts
                .deploy
                .as_deref()
                .is_some_and(|path| path.ends_with("deploy.sh"))
        );
        assert!(
            output
                .workspace_scripts
                .upgrade
                .as_deref()
                .is_some_and(|path| path.ends_with("upgrade.sh"))
        );
        assert!(output.has_mixed_planes);
        assert_eq!(output.hosted_http_service_count, 1);
        assert_eq!(output.deterministic_service_count, 1);
        assert_eq!(output.services.len(), 2);
        assert!(
            output
                .routes
                .iter()
                .any(|route| route.service_name == "travel-ops_live"
                    && route.route_kind == "hosted_http_prefix"
                    && route.path == "/api/v1")
        );
        assert!(
            output
                .routes
                .iter()
                .any(|route| route.service_name == "travel-ops_vault"
                    && route.route_kind == "handler"
                    && route.handler_name.as_deref() == Some("auth_me")
                    && route.path == "/api/auth/me")
        );
        assert_eq!(
            output
                .static_site
                .as_ref()
                .map(|site| site.publish_mode.as_str()),
            Some(APP_STATIC_SITE_PUBLISH_MODE_CID_ONLY)
        );
        assert_eq!(
            output
                .frontend
                .as_ref()
                .map(|frontend| frontend.publish_mode.as_str()),
            Some(APP_STATIC_SITE_PUBLISH_MODE_CID_ONLY)
        );
        assert_eq!(
            output
                .frontend
                .as_ref()
                .and_then(|frontend| frontend.cid_gateway_url_template.as_deref()),
            Some("https://travel-ops.sora/sorafs/cid/<cid>")
        );
        let live = output
            .services
            .iter()
            .find(|service| service.service_name == "travel-ops_live")
            .expect("split-app deploy should retain the live service entry");
        assert_eq!(live.execution_plane, "HttpService");
        assert_eq!(live.runtime, "Inrou");
        assert_eq!(live.route_path_prefix.as_deref(), Some("/api/v1"));
        assert!(live.workspace_dir.ends_with("services/live"));
        assert!(
            live.workspace_scripts
                .dev
                .as_deref()
                .is_some_and(|path| path.ends_with("services/live/dev.sh"))
        );
        assert!(
            live.workspace_scripts
                .build
                .as_deref()
                .is_some_and(|path| path.ends_with("services/live/build.sh"))
        );
        assert!(live.workspace_scripts.verify_build.is_none());
        assert!(
            live.notes
                .iter()
                .any(|note| note.contains("hosted HttpService + Inrou"))
        );
        let vault = output
            .services
            .iter()
            .find(|service| service.service_name == "travel-ops_vault")
            .expect("split-app deploy should retain the vault service entry");
        assert_eq!(vault.execution_plane, "DeterministicService");
        assert_eq!(vault.runtime, "Ivm");
        assert_eq!(vault.route_path_prefix.as_deref(), Some("/api"));
        assert!(vault.workspace_dir.ends_with("services/vault"));
        assert!(
            vault
                .workspace_scripts
                .verify_build
                .as_deref()
                .is_some_and(|path| path.ends_with("services/vault/verify-build.sh"))
        );
        let publication = output
            .published_static_site
            .as_ref()
            .expect("cid-only app should publish a static site");
        assert_eq!(publication.public_url, "https://travel-ops.sora/");
        assert_eq!(publication.manifest_id_hex, None);
        assert!(publication.content_cid.starts_with('b'));
        assert_eq!(
            publication.cid_gateway_url,
            format!(
                "https://travel-ops.sora/sorafs/cid/{}",
                publication.content_cid
            )
        );
        assert_ne!(
            publication.cid_gateway_url, publication.public_url,
            "cid-only apps must publish the frontend under the CID gateway path instead of the host root"
        );

        let deploy_requests = server
            .requests()
            .into_iter()
            .filter(|request| request.method == "POST" && request.path == "/v1/soracloud/deploy")
            .collect::<Vec<_>>();
        assert_eq!(deploy_requests.len(), 2);
        for request in deploy_requests {
            let deploy_body: norito::json::Value =
                json::from_slice(&request.body).expect("decode deploy request");
            let initial_configs = deploy_body
                .get("initial_service_configs")
                .and_then(norito::json::Value::as_object)
                .expect("deploy request must include initial service configs");
            assert!(
                !initial_configs.contains_key(APP_STATIC_SITE_CONFIG_NAME),
                "cid-only app deploy must not inject the reserved static-site config"
            );
        }
    }

    #[test]
    fn app_upgrade_split_app_cid_only_keeps_route_projection() {
        let dir = temp_dir("split_app_cid_only_upgrade");
        AppInitArgs {
            output_dir: dir.clone(),
            app_name: "travel_ops".to_owned(),
            app_version: "1.0.0".to_owned(),
            template: AppInitTemplate::SplitApp,
            existing_repo: false,
            public_host: None,
            static_site_dist_dir: None,
            overwrite: false,
        }
        .run()
        .expect("split-app init should succeed");

        fs::create_dir_all(dir.join("frontend/dist")).expect("create frontend dist dir");
        fs::write(
            dir.join("frontend/dist/index.html"),
            "<!doctype html><title>Travel Ops Split</title>",
        )
        .expect("write frontend index");
        fs::create_dir_all(dir.join("services/live/build")).expect("create live build dir");
        fs::create_dir_all(dir.join("services/vault/build")).expect("create vault build dir");
        write_test_inrou_guest_images(&dir.join("services/live/inrou"), "upgrade");
        fs::write(
            dir.join("services/live/build/live-api.tgz"),
            b"upgrade-live-bundle",
        )
        .expect("write live bundle");
        fs::write(
            dir.join("services/vault/build/vault-api.to"),
            b"upgrade-vault-bundle",
        )
        .expect("write vault bundle");

        let status_payload =
            mock_control_plane_status_payload(&["travel-ops_live", "travel-ops_vault"]);
        let draft_response = norito::json!({ "tx_instructions": [] });
        let server = MockHttpServer::start(BTreeMap::from([
            (
                "/v1/sorafs/pin/register".to_owned(),
                MockHttpResponse {
                    content_type: "application/json",
                    body: json::to_vec(&norito::json!({ "ok": true }))
                        .expect("encode pin register response"),
                },
            ),
            (
                "/v1/soracloud/upgrade".to_owned(),
                MockHttpResponse {
                    content_type: "application/json",
                    body: json::to_vec(&draft_response).expect("encode upgrade draft response"),
                },
            ),
            (
                "/v1/soracloud/status".to_owned(),
                MockHttpResponse {
                    content_type: "application/json",
                    body: json::to_vec(&status_payload).expect("encode status response"),
                },
            ),
        ]));

        let key_pair = soracloud_fixture_key_pair(0x47);
        let authority = AccountId::new(key_pair.public_key().clone());
        install_mock_submission_config(&authority, &key_pair);
        let output = AppDeployArgs {
            manifest: dir.join("app_manifest.json"),
            torii_url: Some(server.base_url.clone()),
            api_token: None,
            timeout_secs: 5,
        }
        .run(MutationMode::Upgrade, &authority, &key_pair)
        .expect("split-app upgrade should succeed");

        assert_eq!(output.hostname, "travel-ops.sora");
        assert!(output.manifest_path.ends_with("app_manifest.json"));
        assert!(output.workspace_dir.contains("split_app_cid_only_upgrade"));
        assert!(
            output
                .workspace_scripts
                .deploy
                .as_deref()
                .is_some_and(|path| path.ends_with("deploy.sh"))
        );
        assert!(
            output
                .workspace_scripts
                .upgrade
                .as_deref()
                .is_some_and(|path| path.ends_with("upgrade.sh"))
        );
        assert_eq!(output.mode, "upgrade");
        assert!(output.has_mixed_planes);
        assert_eq!(output.hosted_http_service_count, 1);
        assert_eq!(output.deterministic_service_count, 1);
        assert_eq!(output.services.len(), 2);
        assert!(output.routes.iter().any(|route| {
            route.service_name == "travel-ops_live"
                && route.route_kind == "hosted_http_prefix"
                && route.path == "/api/v1"
        }));
        assert!(output.routes.iter().any(|route| {
            route.service_name == "travel-ops_vault"
                && route.route_kind == "handler"
                && route.handler_name.as_deref() == Some("auth_me")
                && route.path == "/api/auth/me"
        }));
        assert_eq!(
            output
                .frontend
                .as_ref()
                .map(|frontend| frontend.publish_mode.as_str()),
            Some(APP_STATIC_SITE_PUBLISH_MODE_CID_ONLY)
        );
        assert_eq!(
            output
                .frontend
                .as_ref()
                .and_then(|frontend| frontend.cid_gateway_url_template.as_deref()),
            Some("https://travel-ops.sora/sorafs/cid/<cid>")
        );
        let publication = output
            .published_static_site
            .as_ref()
            .expect("cid-only app should publish a static site");
        assert_eq!(publication.manifest_id_hex, None);
        assert!(publication.content_cid.starts_with('b'));

        let upgrade_requests = server
            .requests()
            .into_iter()
            .filter(|request| request.method == "POST" && request.path == "/v1/soracloud/upgrade")
            .collect::<Vec<_>>();
        assert_eq!(upgrade_requests.len(), 2);
        for request in upgrade_requests {
            let upgrade_body: norito::json::Value =
                json::from_slice(&request.body).expect("decode upgrade request");
            let initial_configs = upgrade_body
                .get("initial_service_configs")
                .and_then(norito::json::Value::as_object)
                .expect("upgrade request must include initial service configs");
            assert!(
                !initial_configs.contains_key(APP_STATIC_SITE_CONFIG_NAME),
                "cid-only app upgrade must not inject the reserved static-site config"
            );
        }
    }

    #[test]
    fn generated_webapp_auth_startup_fails_on_weak_session_key_in_strict_mode() {
        let dir = temp_dir("webapp_auth_strict_key");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "agent_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::Webapp,
            overwrite: false,
        }
        .run()
        .expect("webapp init should succeed");

        let server_path = dir.join("webapp/api/server.mjs");
        if !node_available() {
            eprintln!(
                "node unavailable; validating static strict-session-key guard markers in scaffold"
            );
            let api = fs::read_to_string(&server_path).expect("read webapp api");
            assert!(api.contains("SESSION_HMAC_KEY must be set to at least 32 characters"));
            assert!(api.contains("resolveSessionHmacKey"));
            return;
        }

        let harness_path = dir.join("webapp_auth_strict_key_fail.mjs");
        let mut script = TEST_HARNESSES_V1[6].to_owned();
        script = script.replace("__SERVER_PATH__", &js_string_literal(&server_path));
        fs::write(&harness_path, script).expect("write node harness");
        run_node_harness(&harness_path);
    }

    #[test]
    fn generated_webapp_auth_startup_fails_on_invalid_auth_mode() {
        let dir = temp_dir("webapp_auth_invalid_mode");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "agent_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::Webapp,
            overwrite: false,
        }
        .run()
        .expect("webapp init should succeed");

        let server_path = dir.join("webapp/api/server.mjs");
        if !node_available() {
            eprintln!("node unavailable; validating static auth-mode guard markers in scaffold");
            let api = fs::read_to_string(&server_path).expect("read webapp api");
            assert!(api.contains("normalizeAuthMode"));
            assert!(api.contains("AUTH_MODE must be strict or dev"));
            return;
        }

        let harness_path = dir.join("webapp_auth_invalid_mode_fail.mjs");
        let mut script = TEST_HARNESSES_V1[7].to_owned();
        script = script.replace("__SERVER_PATH__", &js_string_literal(&server_path));
        fs::write(&harness_path, script).expect("write node harness");
        run_node_harness(&harness_path);
    }

    #[test]
    fn generated_pii_app_auth_startup_fails_on_weak_session_key_in_strict_mode() {
        assert_generated_pii_app_startup_import_fails(
            "pii_auth_strict_key",
            "pii_auth_strict_key_fail.mjs",
            &[("SESSION_HMAC_KEY", "too-short")],
            "SESSION_HMAC_KEY must be set to at least 32 characters in strict/production mode",
            &[
                "SESSION_HMAC_KEY must be set to at least 32 characters",
                "resolveSessionHmacKey",
            ],
        );
    }

    #[test]
    fn generated_pii_app_auth_startup_fails_on_invalid_auth_mode() {
        assert_generated_pii_app_startup_import_fails(
            "pii_auth_invalid_mode",
            "pii_auth_invalid_mode_fail.mjs",
            &[("AUTH_MODE", "permissive")],
            "AUTH_MODE must be strict or dev, got: permissive",
            &["normalizeAuthMode", "AUTH_MODE must be strict or dev"],
        );
    }

    #[test]
    fn generated_webapp_auth_startup_fails_when_external_state_is_required_without_adapter() {
        let dir = temp_dir("webapp_auth_missing_external_adapter");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "agent_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::Webapp,
            overwrite: false,
        }
        .run()
        .expect("webapp init should succeed");

        let server_path = dir.join("webapp/api/server.mjs");
        if !node_available() {
            eprintln!(
                "node unavailable; validating static external-state requirement guard markers in scaffold"
            );
            let api = fs::read_to_string(&server_path).expect("read webapp api");
            assert!(api.contains("AUTH_REQUIRE_EXTERNAL_SHARED_STATE"));
            assert!(api.contains("__soracloudSharedStateAdapter"));
            assert!(api.contains("AUTH_REQUIRE_EXTERNAL_SHARED_STATE is enabled"));
            return;
        }

        let harness_path = dir.join("webapp_auth_external_state_required_fail.mjs");
        let mut script = TEST_HARNESSES_V1[8].to_owned();
        script = script.replace("__SERVER_PATH__", &js_string_literal(&server_path));
        fs::write(&harness_path, script).expect("write node harness");
        run_node_harness(&harness_path);
    }

    #[test]
    fn generated_webapp_auth_startup_fails_when_external_state_is_defaulted_without_adapter() {
        let dir = temp_dir("webapp_auth_default_external_adapter_required");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "agent_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::Webapp,
            overwrite: false,
        }
        .run()
        .expect("webapp init should succeed");

        let server_path = dir.join("webapp/api/server.mjs");
        if !node_available() {
            eprintln!(
                "node unavailable; validating static default external-state requirement markers in scaffold"
            );
            let api = fs::read_to_string(&server_path).expect("read webapp api");
            assert!(api.contains("AUTH_MODE === \"strict\" || IS_PRODUCTION"));
            assert!(api.contains("AUTH_REQUIRE_EXTERNAL_SHARED_STATE is enabled"));
            return;
        }

        let harness_path = dir.join("webapp_auth_external_state_default_required_fail.mjs");
        let mut script = TEST_HARNESSES_V1[9].to_owned();
        script = script.replace("__SERVER_PATH__", &js_string_literal(&server_path));
        fs::write(&harness_path, script).expect("write node harness");
        run_node_harness(&harness_path);
    }

    #[test]
    fn generated_webapp_auth_startup_fails_when_production_disables_external_state_requirement() {
        let dir = temp_dir("webapp_auth_production_disables_external_state");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "agent_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::Webapp,
            overwrite: false,
        }
        .run()
        .expect("webapp init should succeed");

        let server_path = dir.join("webapp/api/server.mjs");
        if !node_available() {
            eprintln!(
                "node unavailable; validating static production external-state disable guard markers in scaffold"
            );
            let api = fs::read_to_string(&server_path).expect("read webapp api");
            assert!(api.contains("AUTH_REQUIRE_EXTERNAL_SHARED_STATE cannot be disabled"));
            return;
        }

        let harness_path = dir.join("webapp_auth_external_state_production_disable_fail.mjs");
        let mut script = TEST_HARNESSES_V1[10].to_owned();
        script = script.replace("__SERVER_PATH__", &js_string_literal(&server_path));
        fs::write(&harness_path, script).expect("write node harness");
        run_node_harness(&harness_path);
    }

    #[test]
    fn generated_webapp_auth_startup_fails_with_invalid_external_state_adapter_shape() {
        let dir = temp_dir("webapp_auth_invalid_external_adapter_shape");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "agent_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::Webapp,
            overwrite: false,
        }
        .run()
        .expect("webapp init should succeed");

        let server_path = dir.join("webapp/api/server.mjs");
        if !node_available() {
            eprintln!(
                "node unavailable; validating static invalid-external-adapter guard markers in scaffold"
            );
            let api = fs::read_to_string(&server_path).expect("read webapp api");
            assert!(api.contains("__soracloudSharedStateAdapter"));
            assert!(api.contains("must be a function"));
            return;
        }

        let harness_path = dir.join("webapp_auth_invalid_external_adapter_shape_fail.mjs");
        let mut script = TEST_HARNESSES_V1[11].to_owned();
        script = script.replace("__SERVER_PATH__", &js_string_literal(&server_path));
        fs::write(&harness_path, script).expect("write node harness");
        run_node_harness(&harness_path);
    }

    #[test]
    fn generated_webapp_auth_external_state_adapter_path_mints_sessions_without_file_fallback() {
        let dir = temp_dir("webapp_auth_external_adapter");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "agent_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::Webapp,
            overwrite: false,
        }
        .run()
        .expect("webapp init should succeed");

        let server_path = dir.join("webapp/api/server.mjs");
        if !node_available() {
            eprintln!(
                "node unavailable; validating static external-state-adapter markers in scaffold"
            );
            let api = fs::read_to_string(&server_path).expect("read webapp api");
            assert!(api.contains("__soracloudSharedStateAdapter"));
            assert!(api.contains("AUTH_REQUIRE_EXTERNAL_SHARED_STATE"));
            assert!(
                api.contains("shared state adapter entries(prefix) must return [key, value][]")
            );
            return;
        }

        let harness_path = dir.join("webapp_auth_external_adapter_smoke.mjs");
        let mut script = TEST_HARNESSES_V1[12].to_owned();
        script = script.replace("__SERVER_PATH__", &js_string_literal(&server_path));
        fs::write(&harness_path, script).expect("write node harness");
        run_node_harness(&harness_path);
    }

    #[test]
    fn generated_pii_app_auth_startup_fails_when_external_state_is_required_without_adapter() {
        let dir = temp_dir("pii_auth_missing_external_adapter");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "clinic_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::PiiApp,
            overwrite: false,
        }
        .run()
        .expect("pii-app init should succeed");

        let server_path = dir.join("pii-app/api/server.mjs");
        if !node_available() {
            eprintln!(
                "node unavailable; validating static pii external-state requirement markers in scaffold"
            );
            let api = fs::read_to_string(&server_path).expect("read pii api");
            assert!(api.contains("AUTH_REQUIRE_EXTERNAL_SHARED_STATE"));
            assert!(api.contains("__soracloudSharedStateAdapter"));
            assert!(api.contains("AUTH_REQUIRE_EXTERNAL_SHARED_STATE is enabled"));
            return;
        }

        let harness_path = dir.join("pii_auth_external_state_required_fail.mjs");
        let mut script = TEST_HARNESSES_V1[13].to_owned();
        script = script.replace("__SERVER_PATH__", &js_string_literal(&server_path));
        fs::write(&harness_path, script).expect("write node harness");
        run_node_harness(&harness_path);
    }

    #[test]
    fn generated_pii_app_auth_startup_fails_when_external_state_is_defaulted_without_adapter() {
        let dir = temp_dir("pii_auth_default_external_adapter_required");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "clinic_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::PiiApp,
            overwrite: false,
        }
        .run()
        .expect("pii-app init should succeed");

        let server_path = dir.join("pii-app/api/server.mjs");
        if !node_available() {
            eprintln!(
                "node unavailable; validating static pii default external-state requirement markers in scaffold"
            );
            let api = fs::read_to_string(&server_path).expect("read pii api");
            assert!(api.contains("AUTH_MODE === \"strict\" || IS_PRODUCTION"));
            assert!(api.contains("AUTH_REQUIRE_EXTERNAL_SHARED_STATE is enabled"));
            return;
        }

        let harness_path = dir.join("pii_auth_external_state_default_required_fail.mjs");
        let mut script = TEST_HARNESSES_V1[14].to_owned();
        script = script.replace("__SERVER_PATH__", &js_string_literal(&server_path));
        fs::write(&harness_path, script).expect("write node harness");
        run_node_harness(&harness_path);
    }

    #[test]
    fn generated_pii_app_auth_startup_fails_when_production_disables_external_state_requirement() {
        let dir = temp_dir("pii_auth_production_disables_external_state");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "clinic_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::PiiApp,
            overwrite: false,
        }
        .run()
        .expect("pii-app init should succeed");

        let server_path = dir.join("pii-app/api/server.mjs");
        if !node_available() {
            eprintln!(
                "node unavailable; validating static pii production external-state disable guard markers in scaffold"
            );
            let api = fs::read_to_string(&server_path).expect("read pii api");
            assert!(api.contains("AUTH_REQUIRE_EXTERNAL_SHARED_STATE cannot be disabled"));
            return;
        }

        let harness_path = dir.join("pii_auth_external_state_production_disable_fail.mjs");
        let mut script = TEST_HARNESSES_V1[15].to_owned();
        script = script.replace("__SERVER_PATH__", &js_string_literal(&server_path));
        fs::write(&harness_path, script).expect("write node harness");
        run_node_harness(&harness_path);
    }

    #[test]
    fn generated_pii_app_auth_startup_fails_with_invalid_external_state_adapter_shape() {
        let dir = temp_dir("pii_auth_invalid_external_adapter_shape");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "clinic_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::PiiApp,
            overwrite: false,
        }
        .run()
        .expect("pii-app init should succeed");

        let server_path = dir.join("pii-app/api/server.mjs");
        if !node_available() {
            eprintln!(
                "node unavailable; validating static pii invalid-external-adapter guard markers in scaffold"
            );
            let api = fs::read_to_string(&server_path).expect("read pii api");
            assert!(api.contains("__soracloudSharedStateAdapter"));
            assert!(api.contains("must be a function"));
            return;
        }

        let harness_path = dir.join("pii_auth_invalid_external_adapter_shape_fail.mjs");
        let mut script = TEST_HARNESSES_V1[16].to_owned();
        script = script.replace("__SERVER_PATH__", &js_string_literal(&server_path));
        fs::write(&harness_path, script).expect("write node harness");
        run_node_harness(&harness_path);
    }

    #[test]
    fn generated_pii_app_auth_external_state_adapter_path_mints_sessions_without_file_fallback() {
        let dir = temp_dir("pii_auth_external_adapter");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "clinic_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::PiiApp,
            overwrite: false,
        }
        .run()
        .expect("pii-app init should succeed");

        let server_path = dir.join("pii-app/api/server.mjs");
        if !node_available() {
            eprintln!(
                "node unavailable; validating static pii external-state-adapter markers in scaffold"
            );
            let api = fs::read_to_string(&server_path).expect("read pii api");
            assert!(api.contains("__soracloudSharedStateAdapter"));
            assert!(api.contains("AUTH_REQUIRE_EXTERNAL_SHARED_STATE"));
            assert!(
                api.contains("shared state adapter entries(prefix) must return [key, value][]")
            );
            return;
        }

        let harness_path = dir.join("pii_auth_external_adapter_smoke.mjs");
        let mut script = TEST_HARNESSES_V1[17].to_owned();
        script = script.replace("__SERVER_PATH__", &js_string_literal(&server_path));
        fs::write(&harness_path, script).expect("write node harness");
        run_node_harness(&harness_path);
    }

    #[test]
    fn generated_pii_app_auth_startup_fails_without_capability_map() {
        assert_generated_pii_app_startup_import_fails(
            "pii_auth_missing_capability_map",
            "pii_auth_missing_capability_map_fail.mjs",
            &[("AUTH_CAPABILITY_MAP_JSON", "")],
            "AUTH_CAPABILITY_MAP_JSON must be provided for private endpoints",
            &[
                "AUTH_CAPABILITY_MAP_JSON must be provided for private endpoints",
                r#"parseCapabilityMap(process.env.AUTH_CAPABILITY_MAP_JSON ?? "", true)"#,
            ],
        );
    }

    #[test]
    fn generated_pii_app_auth_startup_fails_on_invalid_capability_map_json() {
        assert_generated_pii_app_startup_import_fails(
            "pii_auth_invalid_capability_map",
            "pii_auth_invalid_capability_map_fail.mjs",
            &[("AUTH_CAPABILITY_MAP_JSON", "{not-json")],
            "AUTH_CAPABILITY_MAP_JSON is invalid JSON",
            &["AUTH_CAPABILITY_MAP_JSON is invalid JSON"],
        );
    }

    #[test]
    fn generated_pii_app_auth_startup_fails_on_empty_capability_map_object() {
        assert_generated_pii_app_startup_import_fails(
            "pii_auth_empty_capability_map_object",
            "pii_auth_empty_capability_map_object_fail.mjs",
            &[("AUTH_CAPABILITY_MAP_JSON", "{}")],
            "AUTH_CAPABILITY_MAP_JSON must define at least one principal",
            &["AUTH_CAPABILITY_MAP_JSON must define at least one principal"],
        );
    }

    #[test]
    fn generated_pii_app_auth_startup_fails_on_non_object_capability_map() {
        assert_generated_pii_app_startup_import_fails(
            "pii_auth_non_object_capability_map",
            "pii_auth_non_object_capability_map_fail.mjs",
            &[("AUTH_CAPABILITY_MAP_JSON", "[]")],
            "AUTH_CAPABILITY_MAP_JSON must be an object",
            &["AUTH_CAPABILITY_MAP_JSON must be an object"],
        );
    }

    #[test]
    fn generated_pii_app_auth_startup_fails_on_invalid_capability_map_principal() {
        assert_generated_pii_app_startup_import_fails(
            "pii_auth_invalid_capability_map_principal",
            "pii_auth_invalid_capability_map_principal_fail.mjs",
            &[(
                "AUTH_CAPABILITY_MAP_JSON",
                r#"{"not-a-public-key":["pii.records.read"]}"#,
            )],
            "AUTH_CAPABILITY_MAP_JSON principal must be 32 bytes of hex",
            &["AUTH_CAPABILITY_MAP_JSON principal"],
        );
    }

    #[test]
    fn generated_pii_app_auth_startup_fails_on_empty_capability_array() {
        assert_generated_pii_app_startup_import_fails(
            "pii_auth_empty_capability_array",
            "pii_auth_empty_capability_array_fail.mjs",
            &[(
                "AUTH_CAPABILITY_MAP_JSON",
                r#"{"1111111111111111111111111111111111111111111111111111111111111111":[]}"#,
            )],
            "AUTH_CAPABILITY_MAP_JSON values must be non-empty string arrays",
            &["AUTH_CAPABILITY_MAP_JSON values must be non-empty string arrays"],
        );
    }

    #[test]
    fn generated_pii_app_auth_startup_fails_on_non_array_capability_value() {
        assert_generated_pii_app_startup_import_fails(
            "pii_auth_non_array_capability_value",
            "pii_auth_non_array_capability_value_fail.mjs",
            &[(
                "AUTH_CAPABILITY_MAP_JSON",
                r#"{"1111111111111111111111111111111111111111111111111111111111111111":"pii.records.read"}"#,
            )],
            "AUTH_CAPABILITY_MAP_JSON values must be non-empty string arrays",
            &["AUTH_CAPABILITY_MAP_JSON values must be non-empty string arrays"],
        );
    }

    #[test]
    fn generated_pii_app_auth_startup_fails_on_non_string_capability() {
        assert_generated_pii_app_startup_import_fails(
            "pii_auth_non_string_capability",
            "pii_auth_non_string_capability_fail.mjs",
            &[(
                "AUTH_CAPABILITY_MAP_JSON",
                r#"{"1111111111111111111111111111111111111111111111111111111111111111":[42]}"#,
            )],
            "AUTH_CAPABILITY_MAP_JSON capability must be a string",
            &["AUTH_CAPABILITY_MAP_JSON capability"],
        );
    }

    #[test]
    fn generated_pii_app_auth_startup_fails_on_blank_capability() {
        assert_generated_pii_app_startup_import_fails(
            "pii_auth_blank_capability",
            "pii_auth_blank_capability_fail.mjs",
            &[(
                "AUTH_CAPABILITY_MAP_JSON",
                r#"{"1111111111111111111111111111111111111111111111111111111111111111":[" "]}"#,
            )],
            "AUTH_CAPABILITY_MAP_JSON capability must not be empty",
            &["AUTH_CAPABILITY_MAP_JSON capability"],
        );
    }

    #[test]
    fn generated_pii_app_auth_startup_fails_on_invalid_public_base_url() {
        assert_generated_pii_app_startup_import_fails(
            "pii_auth_invalid_public_base_url",
            "pii_auth_invalid_public_base_url_fail.mjs",
            &[("PUBLIC_BASE_URL", "http://")],
            "PUBLIC_BASE_URL is invalid",
            &["PUBLIC_BASE_URL is invalid"],
        );
    }

    #[test]
    fn generated_pii_app_auth_startup_fails_on_invalid_session_ttl() {
        assert_generated_pii_app_startup_import_fails(
            "pii_auth_invalid_session_ttl",
            "pii_auth_invalid_session_ttl_fail.mjs",
            &[("AUTH_SESSION_TTL_SECS", "59")],
            "AUTH_SESSION_TTL_SECS must be an integer in [60, 86400]",
            &["AUTH_SESSION_TTL_SECS"],
        );
    }

    #[test]
    fn generated_pii_app_auth_startup_fails_on_non_numeric_session_ttl() {
        assert_generated_pii_app_startup_import_fails(
            "pii_auth_non_numeric_session_ttl",
            "pii_auth_non_numeric_session_ttl_fail.mjs",
            &[("AUTH_SESSION_TTL_SECS", "not-a-number")],
            "AUTH_SESSION_TTL_SECS must be an integer in [60, 86400]",
            &["AUTH_SESSION_TTL_SECS"],
        );
    }

    #[test]
    fn generated_pii_app_auth_startup_fails_on_invalid_challenge_ttl() {
        assert_generated_pii_app_startup_import_fails(
            "pii_auth_invalid_challenge_ttl",
            "pii_auth_invalid_challenge_ttl_fail.mjs",
            &[("AUTH_CHALLENGE_TTL_SECS", "4")],
            "AUTH_CHALLENGE_TTL_SECS must be an integer in [5, 900]",
            &["AUTH_CHALLENGE_TTL_SECS"],
        );
    }

    #[test]
    fn generated_pii_app_auth_startup_fails_on_challenge_ttl_above_max() {
        assert_generated_pii_app_startup_import_fails(
            "pii_auth_challenge_ttl_above_max",
            "pii_auth_challenge_ttl_above_max_fail.mjs",
            &[("AUTH_CHALLENGE_TTL_SECS", "901")],
            "AUTH_CHALLENGE_TTL_SECS must be an integer in [5, 900]",
            &["AUTH_CHALLENGE_TTL_SECS"],
        );
    }

    #[test]
    fn generated_pii_app_auth_startup_fails_on_invalid_external_state_boolean() {
        assert_generated_pii_app_startup_import_fails(
            "pii_auth_invalid_external_state_boolean",
            "pii_auth_invalid_external_state_boolean_fail.mjs",
            &[("AUTH_REQUIRE_EXTERNAL_SHARED_STATE", "maybe")],
            "AUTH_REQUIRE_EXTERNAL_SHARED_STATE must be boolean (true/false/1/0)",
            &["AUTH_REQUIRE_EXTERNAL_SHARED_STATE", "must be boolean"],
        );
    }

    #[test]
    fn generated_webapp_private_route_requires_non_empty_capability_map() {
        let dir = temp_dir("webapp_auth_capability_map_required");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "agent_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::Webapp,
            overwrite: false,
        }
        .run()
        .expect("webapp init should succeed");

        let server_path = dir.join("webapp/api/server.mjs");
        if !node_available() {
            eprintln!(
                "node unavailable; validating static capability-map-required markers in webapp scaffold"
            );
            let api = fs::read_to_string(&server_path).expect("read webapp api");
            assert!(api.contains("AUTH_CAPABILITY_MAP_REQUIRED"));
            assert!(api.contains("capability map is required"));
            return;
        }

        let harness_path = dir.join("webapp_auth_capability_map_required.mjs");
        let mut script = TEST_HARNESSES_V1[18].to_owned();
        script = script.replace("__SERVER_PATH__", &js_string_literal(&server_path));
        fs::write(&harness_path, script).expect("write node harness");
        run_node_harness(&harness_path);
    }

    #[test]
    fn generated_webapp_auth_smoke_rejects_replay_and_supports_shared_sessions() {
        let dir = temp_dir("webapp_auth_smoke");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "agent_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::Webapp,
            overwrite: false,
        }
        .run()
        .expect("webapp init should succeed");

        let server_path = dir.join("webapp/api/server.mjs");
        if !node_available() {
            eprintln!(
                "node unavailable; validating static webapp replay/session markers in scaffold"
            );
            let api = fs::read_to_string(&server_path).expect("read webapp api");
            assert!(api.contains("AUTH_CHALLENGE_REPLAYED"));
            assert!(api.contains("AUTH_CHALLENGE_EXPIRED"));
            assert!(api.contains("AUTH_CHALLENGE_NOT_FOUND"));
            assert!(api.contains("AUTH_CHALLENGE_PRINCIPAL_MISMATCH"));
            assert!(api.contains("AUTH_SIGNATURE_INVALID"));
            assert!(api.contains("SameSite=Strict"));
            assert!(api.contains("/api/private/state"));
            return;
        }

        let state_file = dir.join(".shared_auth_state.json");
        let harness_path = dir.join("webapp_auth_smoke.mjs");
        let mut script = TEST_HARNESSES_V1[19].to_owned();
        script = script.replace("__SERVER_PATH__", &js_string_literal(&server_path));
        script = script.replace("__STATE_FILE__", &js_string_literal(&state_file));
        fs::write(&harness_path, script).expect("write node harness");
        run_node_harness(&harness_path);
    }

    #[test]
    fn generated_webapp_auth_replay_lock_contention_is_fail_closed() {
        let dir = temp_dir("webapp_auth_replay_lock_contention");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "agent_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::Webapp,
            overwrite: false,
        }
        .run()
        .expect("webapp init should succeed");

        let server_path = dir.join("webapp/api/server.mjs");
        if !node_available() {
            eprintln!(
                "node unavailable; validating static replay-lock contention markers in webapp scaffold"
            );
            let api = fs::read_to_string(&server_path).expect("read webapp api");
            assert!(api.contains("acquireChallengeConsumeLock"));
            assert!(api.contains("statePutIfAbsent"));
            assert!(api.contains("AUTH_CHALLENGE_REPLAYED"));
            return;
        }

        let harness_path = dir.join("webapp_auth_replay_lock_contention.mjs");
        let mut script = TEST_HARNESSES_V1[20].to_owned();
        script = script.replace("__SERVER_PATH__", &js_string_literal(&server_path));
        fs::write(&harness_path, script).expect("write node harness");
        run_node_harness(&harness_path);
    }

    #[test]
    fn generated_pii_app_auth_replay_lock_contention_is_fail_closed() {
        let dir = temp_dir("pii_auth_replay_lock_contention");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "clinic_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::PiiApp,
            overwrite: false,
        }
        .run()
        .expect("pii-app init should succeed");

        let server_path = dir.join("pii-app/api/server.mjs");
        if !node_available() {
            eprintln!(
                "node unavailable; validating static replay-lock contention markers in pii scaffold"
            );
            let api = fs::read_to_string(&server_path).expect("read pii api");
            assert!(api.contains("acquireChallengeConsumeLock"));
            assert!(api.contains("statePutIfAbsent"));
            assert!(api.contains("AUTH_CHALLENGE_REPLAYED"));
            return;
        }

        let harness_path = dir.join("pii_auth_replay_lock_contention.mjs");
        let mut script = TEST_HARNESSES_V1[21].to_owned();
        script = script.replace("__SERVER_PATH__", &js_string_literal(&server_path));
        fs::write(&harness_path, script).expect("write node harness");
        run_node_harness(&harness_path);
    }

    #[test]
    fn generated_webapp_auth_smoke_rejects_origin_mismatch() {
        let dir = temp_dir("webapp_auth_origin_mismatch");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "agent_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::Webapp,
            overwrite: false,
        }
        .run()
        .expect("webapp init should succeed");

        let server_path = dir.join("webapp/api/server.mjs");
        if !node_available() {
            eprintln!(
                "node unavailable; validating static origin-mismatch markers in webapp scaffold"
            );
            let api = fs::read_to_string(&server_path).expect("read webapp api");
            assert!(api.contains("AUTH_ORIGIN_MISMATCH"));
            assert!(api.contains("requestOrigin(req)"));
            assert!(api.contains("shouldUseSecureCookie"));
            return;
        }

        let harness_path = dir.join("webapp_auth_origin_mismatch.mjs");
        let mut script = TEST_HARNESSES_V1[22].to_owned();
        script = script.replace("__SERVER_PATH__", &js_string_literal(&server_path));
        fs::write(&harness_path, script).expect("write node harness");
        run_node_harness(&harness_path);
    }

    #[test]
    fn generated_pii_app_auth_smoke_rejects_origin_mismatch() {
        let dir = temp_dir("pii_auth_origin_mismatch");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "clinic_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::PiiApp,
            overwrite: false,
        }
        .run()
        .expect("pii-app init should succeed");

        let server_path = dir.join("pii-app/api/server.mjs");
        if !node_available() {
            eprintln!(
                "node unavailable; validating static origin-mismatch markers in pii scaffold"
            );
            let api = fs::read_to_string(&server_path).expect("read pii api");
            assert!(api.contains("AUTH_ORIGIN_MISMATCH"));
            assert!(api.contains("requestOrigin(req)"));
            assert!(api.contains("shouldUseSecureCookie"));
            return;
        }

        let harness_path = dir.join("pii_auth_origin_mismatch.mjs");
        let mut script = TEST_HARNESSES_V1[23].to_owned();
        script = script.replace("__SERVER_PATH__", &js_string_literal(&server_path));
        fs::write(&harness_path, script).expect("write node harness");
        run_node_harness(&harness_path);
    }

    #[test]
    fn generated_pii_app_auth_smoke_enforces_capability_authorization() {
        let dir = temp_dir("pii_auth_smoke");
        InitArgs {
            output_dir: dir.clone(),
            service_name: "clinic_console".to_owned(),
            service_version: "1.0.0".to_owned(),
            template: InitTemplate::PiiApp,
            overwrite: false,
        }
        .run()
        .expect("pii-app init should succeed");

        let server_path = dir.join("pii-app/api/server.mjs");
        if !node_available() {
            eprintln!("node unavailable; validating static pii-app capability markers in scaffold");
            let api = fs::read_to_string(&server_path).expect("read pii api");
            assert!(api.contains("AUTH_FORBIDDEN"));
            assert!(api.contains("required_capability"));
            assert!(api.contains("pii.consent.grant"));
            assert!(api.contains("pii.consent.revoke"));
            assert!(api.contains("pii.records.retention.sweep"));
            assert!(api.contains("pii.records.delete"));
            assert!(api.contains("pii.records.read"));
            return;
        }

        let state_file = dir.join(".shared_auth_state.json");
        let harness_path = dir.join("pii_auth_smoke.mjs");
        let mut script = TEST_HARNESSES_V1[24].to_owned();
        script = script.replace("__SERVER_PATH__", &js_string_literal(&server_path));
        script = script.replace("__STATE_FILE__", &js_string_literal(&state_file));
        fs::write(&harness_path, script).expect("write node harness");
        run_node_harness(&harness_path);
    }

    #[test]
    fn generated_pii_app_auth_core_normalizes_capabilities_and_parses_success_values() {
        run_generated_pii_app_auth_core_harness(
            "pii_auth_core_success_values",
            "pii_auth_core_success_values.mjs",
            &[
                ("AUTH_CHALLENGE_TTL_SECS", "5"),
                ("AUTH_REQUIRE_EXTERNAL_SHARED_STATE", "off"),
                ("AUTH_SESSION_TTL_SECS", "86400"),
                ("PUBLIC_BASE_URL", ""),
            ],
            &[
                "normalizedCapabilities.sort()",
                "Array.from(new Set(normalizedCapabilities))",
                "parseBooleanEnv",
                "parsePositiveIntEnv",
                "parsePublicOrigin",
            ],
            STATIC_ASSETS_V1[13],
        );
    }

    #[test]
    fn generated_pii_app_auth_core_persists_file_state_canonically() {
        run_generated_pii_app_auth_core_harness(
            "pii_auth_core_file_state",
            "pii_auth_core_file_state.mjs",
            &[],
            &[
                "stableJsonStringify",
                "readAuthStateSnapshot",
                "statePutIfAbsent",
                "stateEntries",
            ],
            STATIC_ASSETS_V1[14],
        );
    }

    #[test]
    fn generated_pii_app_auth_core_uses_and_validates_shared_state_adapter() {
        run_generated_pii_app_auth_core_harness_with_setup(
            "pii_auth_core_shared_adapter",
            "pii_auth_core_shared_adapter.mjs",
            &[("AUTH_REQUIRE_EXTERNAL_SHARED_STATE", "1")],
            &[
                "SHARED_STATE_ADAPTER",
                "shared state adapter putIfAbsent(key, value) must return boolean",
                "shared state adapter entries(prefix) must return [key, value][]",
            ],
            STATIC_ASSETS_V1[15],
            STATIC_ASSETS_V1[16],
        );
    }

    #[test]
    fn generated_pii_app_auth_core_handles_session_tokens_cookies_and_origins() {
        run_generated_pii_app_auth_core_harness(
            "pii_auth_core_session_cookie",
            "pii_auth_core_session_cookie.mjs",
            &[("PUBLIC_BASE_URL", "")],
            &[
                "parseCookies",
                "requestOrigin",
                "buildSetCookieHeader",
                "getSessionFromRequest",
            ],
            STATIC_ASSETS_V1[17],
        );
    }

    #[test]
    fn generated_pii_app_auth_core_cleans_expired_records_and_manages_consume_locks() {
        run_generated_pii_app_auth_core_harness(
            "pii_auth_core_cleanup_locks",
            "pii_auth_core_cleanup_locks.mjs",
            &[],
            &[
                "cleanupExpiredAuthRecords",
                "acquireChallengeConsumeLock",
                "releaseChallengeConsumeLock",
                "challengeExpiredStateKey",
            ],
            STATIC_ASSETS_V1[18],
        );
    }

    #[test]
    fn generated_pii_app_auth_core_handlers_reject_login_auth_failures() {
        run_generated_pii_app_auth_core_harness(
            "pii_auth_core_login_failures",
            "pii_auth_core_login_failures.mjs",
            &[("PUBLIC_BASE_URL", "")],
            &[
                "AUTH_CHALLENGE_EXPIRED",
                "AUTH_CHALLENGE_NOT_FOUND",
                "AUTH_CHALLENGE_PRINCIPAL_MISMATCH",
                "AUTH_ORIGIN_MISMATCH",
                "AUTH_SIGNATURE_INVALID",
            ],
            STATIC_ASSETS_V1[19],
        );
    }

    #[test]
    fn generated_pii_app_auth_core_handlers_complete_login_me_and_logout() {
        run_generated_pii_app_auth_core_harness(
            "pii_auth_core_handlers_success",
            "pii_auth_core_handlers_success.mjs",
            &[("PUBLIC_BASE_URL", "")],
            &[
                "handleAuthChallenge",
                "handleAuthLogin",
                "handleAuthMe",
                "handleAuthLogout",
            ],
            STATIC_ASSETS_V1[20],
        );
    }

    #[test]
    fn generated_pii_app_auth_core_handlers_reject_bad_request_bodies() {
        run_generated_pii_app_auth_core_harness(
            "pii_auth_core_handlers_bad_requests",
            "pii_auth_core_handlers_bad_requests.mjs",
            &[],
            &["readJson", "sendAuthError", "INVALID_REQUEST"],
            STATIC_ASSETS_V1[21],
        );
    }

    #[test]
    fn static_asset_bytes_order_and_reconstruction_are_stable() {
        use sha2::Digest as _;

        let mut digest = Sha256::new();
        for asset in [WEBAPP_API_TAIL_V1, PII_API_TAIL_V1] {
            digest.update(Sha256::digest(asset.as_bytes()));
            digest.update([u8::from(asset.ends_with('\n'))]);
        }
        for asset in STATIC_ASSETS_V1.into_iter().chain(TEST_HARNESSES_V1) {
            digest.update(Sha256::digest(asset.as_bytes()));
            digest.update([u8::from(asset.ends_with('\n'))]);
        }
        assert_eq!(
            hex::encode(digest.finalize()),
            "4d61fd4094ec8dc4a815d7933c4b040baa664665d3afad38c87f551858ac323c"
        );
        assert_eq!(
            webapp_api_server_mjs().strip_prefix(soracloud_auth_core_mjs()),
            Some(WEBAPP_API_TAIL_V1)
        );
        assert_eq!(
            pii_app_api_server_mjs().strip_prefix(soracloud_auth_core_mjs()),
            Some(PII_API_TAIL_V1)
        );
    }

    include!("soracloud/generated_auth_tail_tests.rs");
}
