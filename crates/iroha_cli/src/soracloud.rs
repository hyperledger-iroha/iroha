//! Soracloud deployment helpers (`init/deploy/status/upgrade/rollback/rollout`).
//!
//! Offline helpers scaffold manifests, plan workspaces, and produce canonical
//! deployment artifacts. Mutation and status commands validate request inputs
//! locally and then call the authoritative Soracloud control plane through
//! Torii. Model-training, Hugging Face shared-lease, and weight-lifecycle
//! helpers also execute through live Torii endpoints. Outbound mutation DTOs
//! carry signed provenance only; account identity is authenticated by the HTTP
//! signature/witness headers and private keys never enter request JSON.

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

use base64::Engine as _;
use eyre::{Report, Result, WrapErr, eyre};
use iroha::{
    client::Client,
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
use norito::{
    json::{self, JsonDeserialize, JsonSerialize},
    to_bytes,
};
use rand::{
    rand_core::{TryCryptoRng, TryRngCore as _},
    rngs::OsRng,
};
use reqwest::{
    blocking::Client as BlockingHttpClient,
    header::{self, HeaderValue},
};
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
use iroha::data_model::soracloud::{
    SORA_UPLOADED_MODEL_BUNDLE_VERSION_V1, SORA_UPLOADED_MODEL_ENCRYPTION_RECIPIENT_VERSION_V1,
    SORA_UPLOADED_MODEL_WRAPPED_KEY_VERSION_V1, SoraUploadedModelEncryptionRecipientV1,
    SoraUploadedModelKeyEncapsulationV1, SoraUploadedModelKeyWrapAeadV1,
    SoraUploadedModelRuntimeFormatV1, SoraUploadedModelWrappedKeyV1,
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
    Deploy(DeployArgs),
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
    Upgrade(UpgradeArgs),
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
pub struct DeployArgs {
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

impl DeployArgs {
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
pub type UpgradeArgs = DeployArgs;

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

type HfLeaseRenewPayload = HfDeployPayload;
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
    let timeout = Duration::from_secs(timeout_secs.max(1));
    let client = BlockingHttpClient::builder()
        .timeout(timeout)
        .build()
        .wrap_err("failed to build HTTP client for public service discovery config status")?;
    let mut request = client.get(endpoint.clone());
    request = request.header(header::ACCEPT, HeaderValue::from_static("application/json"));
    if let Some(token) = api_token {
        request = request.header("x-api-token", token);
    }
    let response = request
        .send()
        .wrap_err_with(|| format!("failed to fetch `{}`", endpoint.as_str()))?;
    let status = response.status();
    let body = response
        .bytes()
        .wrap_err("failed to read Torii public discovery config status response body")?;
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

fn sorafs_pin_epoch_window() -> Result<(u64, u64)> {
    let submitted_epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .wrap_err("system clock is before the Unix epoch")?
        .as_secs();
    let retention_epoch = submitted_epoch
        .checked_add(SORAFS_DEFAULT_PIN_RETENTION_EPOCHS)
        .ok_or_else(|| eyre!("SoraFS pin retention epoch overflow"))?;
    Ok((submitted_epoch, retention_epoch))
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
    let published = prepare_sorafs_artifact(
        &plan,
        &payload,
        "public discovery",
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
    let published = prepare_sorafs_artifact(&plan, &payload, "site", "app static site", key_pair)?;
    register_prepared_sorafs_artifact(
        &published,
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
    let published = publish_sorafs_artifact_plan(
        plan,
        payload,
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
    let published = publish_sorafs_artifact_plan(
        plan,
        payload,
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

fn encode_hf_lease_renew_signature_payload(payload: &HfLeaseRenewPayload) -> Result<Vec<u8>> {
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

fn canonical_query_string(raw: Option<&str>) -> String {
    let Some(raw) = raw else {
        return String::new();
    };
    if raw.is_empty() {
        return String::new();
    }
    let mut pairs: Vec<(String, String)> = url::form_urlencoded::parse(raw.as_bytes())
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    pairs.sort_by(|left, right| left.0.cmp(&right.0).then(left.1.cmp(&right.1)));

    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    for (key, value) in pairs {
        serializer.append_pair(&key, &value);
    }
    serializer.finish()
}

fn canonical_request_message(method: &str, endpoint: &reqwest::Url, body: &[u8]) -> Vec<u8> {
    let body_hash = Sha256::digest(body);
    format!(
        "{}\n{}\n{}\n{}",
        method.to_ascii_uppercase(),
        endpoint.path(),
        canonical_query_string(endpoint.query()),
        hex::encode(body_hash)
    )
    .into_bytes()
}

fn canonical_request_hash(method: &str, endpoint: &reqwest::Url, body: &[u8]) -> Hash {
    Hash::new(canonical_request_message(method, endpoint, body))
}

fn canonical_request_signature_message(
    method: &str,
    endpoint: &reqwest::Url,
    body: &[u8],
    timestamp_ms: u64,
    nonce: &str,
) -> Vec<u8> {
    let mut message = canonical_request_message(method, endpoint, body);
    message.push(b'\n');
    message.extend_from_slice(timestamp_ms.to_string().as_bytes());
    message.push(b'\n');
    message.extend_from_slice(nonce.as_bytes());
    message
}

fn load_soracloud_http_witness(path: &Path) -> Result<CanonicalRequestWitnessV1> {
    let bytes = fs::read(path)
        .wrap_err_with(|| format!("failed to read Soracloud witness file `{}`", path.display()))?;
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
        let expected_hash = canonical_request_hash("POST", endpoint, body);
        if witness.canonical_request_hash != expected_hash {
            return Err(eyre!(
                "Soracloud witness canonical_request_hash does not match the POST {} request",
                endpoint.path()
            ));
        }
        return Ok(vec![
            (HEADER_IROHA_ACCOUNT, submission_config.account.to_string()),
            (
                HEADER_IROHA_WITNESS,
                base64::engine::general_purpose::STANDARD
                    .encode(to_bytes(&witness).wrap_err("failed to encode Soracloud witness")?),
            ),
        ]);
    }

    let timestamp_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX);
    let mut nonce_bytes = [0_u8; 16];
    rng.try_fill_bytes(&mut nonce_bytes)
        .map_err(|error| eyre!("Soracloud mutation signature nonce OS RNG failed: {error}"))?;
    let nonce = hex::encode(nonce_bytes);
    let message = canonical_request_signature_message("POST", endpoint, body, timestamp_ms, &nonce);
    let signature = sign_soracloud_payload(&submission_config.key_pair, &message)?;

    Ok(vec![
        (HEADER_IROHA_ACCOUNT, submission_config.account.to_string()),
        (
            HEADER_IROHA_SIGNATURE,
            base64::engine::general_purpose::STANDARD.encode(signature.payload()),
        ),
        (HEADER_IROHA_TIMESTAMP_MS, timestamp_ms.to_string()),
        (HEADER_IROHA_NONCE, nonce),
    ])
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

fn fetch_torii_soracloud_json(
    endpoint: reqwest::Url,
    api_token: Option<&str>,
    timeout_secs: u64,
    client_error: &'static str,
    body_error: &'static str,
    route_label: &str,
    decode_error: &'static str,
) -> Result<(String, norito::json::Value)> {
    let client = BlockingHttpClient::builder()
        .timeout(Duration::from_secs(timeout_secs.max(1)))
        .build()
        .wrap_err(client_error)?;
    let mut request = client
        .get(endpoint.clone())
        .header(header::ACCEPT, HeaderValue::from_static("application/json"));
    if let Some(token) = api_token {
        request = request.header("x-api-token", token);
    }
    let response = request
        .send()
        .wrap_err_with(|| format!("failed to fetch `{}`", endpoint.as_str()))?;
    let status = response.status();
    let body = response.bytes().wrap_err(body_error)?;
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

const SITE_TSCONFIG_JSON: &str = include_str!("soracloud/templates/site_tsconfig_json.json");
const SITE_VITE_CONFIG: &str = include_str!("soracloud/templates/site_vite_config.ts");
const SINGLE_API_FRONTEND_VITE_CONFIG: &str =
    include_str!("soracloud/templates/single_api_frontend_vite_config.ts");
const WEBAPP_FRONTEND_VITE_CONFIG: &str =
    include_str!("soracloud/templates/webapp_frontend_vite_config.ts");
const PII_APP_FRONTEND_VITE_CONFIG: &str =
    include_str!("soracloud/templates/pii_app_frontend_vite_config.ts");
const SITE_INDEX_HTML: &str = include_str!("soracloud/templates/site_index_html.html");
const SITE_MAIN_TS: &str = include_str!("soracloud/templates/site_main_ts.ts");

fn site_app_vue(service_name: &str) -> String {
    render_soracloud_template(
        include_str!("soracloud/templates/site_app_vue.vue"),
        &[("__SORACLOUD_TEMPLATE_SERVICE_NAME_DISPLAY__", service_name)],
    )
}

fn single_api_frontend_app_vue(app_name: &str) -> String {
    include_str!("soracloud/templates/single_api_frontend_app_vue.vue")
        .replace("__APP_NAME__", app_name)
}

fn webapp_frontend_app_vue(service_name: &str) -> String {
    include_str!("soracloud/templates/webapp_frontend_app_vue.vue")
        .replace("__SERVICE_NAME__", service_name)
}

fn single_api_contract_ko(app_name: &str) -> String {
    let seiyaku_name = format!("{}_api_service", normalized_contract_identifier(app_name));
    include_str!("soracloud/templates/single_api_contract_ko.ko")
        .replace("__CONTRACT_NAME__", &seiyaku_name)
        .replace("__APP_NAME__", app_name)
}

fn pii_app_frontend_app_vue(service_name: &str) -> String {
    include_str!("soracloud/templates/pii_app_frontend_app_vue.vue")
        .replace("__SERVICE_NAME__", service_name)
}

fn hayahi_app_contract_ko(service_name: &str) -> String {
    include_str!("soracloud/templates/hayahi_app_contract_ko.ko")
        .replace("__CONTRACT_NAME__", "HayahiSoracloudCore")
        .replace("__SERVICE_NAME__", service_name)
}

const SORACLOUD_AUTH_CORE_MJS: &str =
    include_str!("soracloud/templates/soracloud_auth_core_mjs.mjs");

fn webapp_api_server_mjs() -> String {
    let mut script = String::from(SORACLOUD_AUTH_CORE_MJS);
    script.push_str(include_str!(
        "soracloud/templates/webapp_api_server_mjs.mjs"
    ));
    script
}

fn pii_app_api_server_mjs() -> String {
    let mut script = String::from(SORACLOUD_AUTH_CORE_MJS);
    script.push_str(include_str!(
        "soracloud/templates/pii_app_api_server_mjs.mjs"
    ));
    script
}

fn single_api_api_build_sh() -> String {
    include_str!("soracloud/templates/single_api_api_build_sh.sh").to_owned()
}

const SINGLE_API_API_DEV_SH: &str = include_str!("soracloud/templates/single_api_api_dev_sh.sh");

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
    include_str!("soracloud/templates/single_api_api_verify_build_sh.sh").to_owned()
}

fn hayahi_app_build_sh() -> String {
    include_str!("soracloud/templates/hayahi_app_build_sh.sh").to_owned()
}

fn http_service_build_sh(bundle_name: &str) -> String {
    render_soracloud_template(
        include_str!("soracloud/templates/http_service_build_sh.sh"),
        &[
            ("__SORACLOUD_TEMPLATE_BUNDLE_NAME_DISPLAY__", bundle_name),
            (
                "__SORACLOUD_TEMPLATE_PRELUDE_DISPLAY__",
                IROHA_SHELL_COMMAND_PRELUDE,
            ),
        ],
    )
}

const HTTP_SERVICE_DEV_SH: &str = include_str!("soracloud/templates/http_service_dev_sh.sh");
const HTTP_SERVICE_LOCAL_DEV_SH: &str =
    include_str!("soracloud/templates/http_service_local_dev_sh.sh");
const IROHA_SHELL_COMMAND_PRELUDE: &str =
    include_str!("soracloud/templates/iroha_shell_command_prelude.sh");

fn http_service_build_and_sync_sh(bundle_name: &str) -> String {
    render_soracloud_template(
        include_str!("soracloud/templates/http_service_build_and_sync_sh.sh"),
        &[
            (
                "__SORACLOUD_TEMPLATE_PRELUDE_DISPLAY__",
                IROHA_SHELL_COMMAND_PRELUDE,
            ),
            ("__SORACLOUD_TEMPLATE_BUNDLE_NAME_DISPLAY__", bundle_name),
        ],
    )
}

fn http_service_doctor_sh() -> String {
    include_str!("soracloud/templates/http_service_doctor_sh.sh")
        .replace("{prelude}", IROHA_SHELL_COMMAND_PRELUDE)
}

fn http_service_release_sh() -> String {
    include_str!("soracloud/templates/http_service_release_sh.sh")
        .replace("{prelude}", IROHA_SHELL_COMMAND_PRELUDE)
}

fn http_service_deploy_sh() -> String {
    include_str!("soracloud/templates/http_service_deploy_sh.sh")
        .replace("{prelude}", IROHA_SHELL_COMMAND_PRELUDE)
}

fn http_service_upgrade_sh() -> String {
    include_str!("soracloud/templates/http_service_upgrade_sh.sh")
        .replace("{prelude}", IROHA_SHELL_COMMAND_PRELUDE)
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

fn http_service_inrou_assets_readme() -> String {
    include_str!("soracloud/templates/http_service_inrou_assets_readme.md").to_owned()
}

fn split_app_frontend_package_json(package_name: &str) -> String {
    render_soracloud_template(
        include_str!("soracloud/templates/split_app_frontend_package_json.json"),
        &[("__SORACLOUD_TEMPLATE_PACKAGE_NAME_DISPLAY__", package_name)],
    )
}

const SPLIT_APP_FRONTEND_VALIDATE_PRODUCTION_ENV_MJS: &str =
    include_str!("soracloud/templates/split_app_frontend_validate_production_env_mjs.mjs");
const SPLIT_APP_FRONTEND_VITE_CONFIG: &str =
    include_str!("soracloud/templates/split_app_frontend_vite_config.ts");

fn split_app_frontend_app_vue(app_name: &str) -> String {
    render_soracloud_template(
        include_str!("soracloud/templates/split_app_frontend_app_vue.vue"),
        &[("__SORACLOUD_TEMPLATE_APP_NAME_DISPLAY__", app_name)],
    )
}

fn split_app_vault_build_sh() -> String {
    include_str!("soracloud/templates/split_app_vault_build_sh.sh").to_owned()
}

const SPLIT_APP_VAULT_DEV_SH: &str = include_str!("soracloud/templates/split_app_vault_dev_sh.sh");

fn split_app_vault_verify_build_sh() -> String {
    include_str!("soracloud/templates/split_app_vault_verify_build_sh.sh").to_owned()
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

const SPLIT_APP_LOCAL_DEV_SH: &str = include_str!("soracloud/templates/split_app_local_dev_sh.sh");

fn split_app_build_and_sync_sh() -> String {
    include_str!("soracloud/templates/split_app_build_and_sync_sh.sh")
        .replace("{prelude}", IROHA_SHELL_COMMAND_PRELUDE)
}

fn split_app_existing_repo_build_and_sync_sh() -> String {
    include_str!("soracloud/templates/split_app_existing_repo_build_and_sync_sh.sh")
        .replace("{prelude}", IROHA_SHELL_COMMAND_PRELUDE)
}

fn split_app_doctor_sh() -> String {
    include_str!("soracloud/templates/split_app_doctor_sh.sh")
        .replace("{prelude}", IROHA_SHELL_COMMAND_PRELUDE)
}

fn split_app_release_sh() -> String {
    include_str!("soracloud/templates/split_app_release_sh.sh")
        .replace("{prelude}", IROHA_SHELL_COMMAND_PRELUDE)
}

fn split_app_deploy_sh() -> String {
    include_str!("soracloud/templates/split_app_deploy_sh.sh").to_owned()
}

fn split_app_upgrade_sh() -> String {
    include_str!("soracloud/templates/split_app_upgrade_sh.sh")
        .replace("{prelude}", IROHA_SHELL_COMMAND_PRELUDE)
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
    include_str!("soracloud/templates/pii_app_consent_policy_template.json").to_owned()
}

fn pii_app_retention_policy_template() -> String {
    include_str!("soracloud/templates/pii_app_retention_policy_template.json").to_owned()
}

fn pii_app_deletion_workflow_template() -> String {
    include_str!("soracloud/templates/pii_app_deletion_workflow_template.json").to_owned()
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

const SINGLE_API_LOCAL_DEV_SH: &str =
    include_str!("soracloud/templates/single_api_local_dev_sh.sh");

fn single_api_build_and_sync_sh() -> String {
    include_str!("soracloud/templates/single_api_build_and_sync_sh.sh")
        .replace("{prelude}", IROHA_SHELL_COMMAND_PRELUDE)
}

fn single_api_doctor_sh() -> String {
    include_str!("soracloud/templates/single_api_doctor_sh.sh")
        .replace("{prelude}", IROHA_SHELL_COMMAND_PRELUDE)
}

fn single_api_release_sh() -> String {
    include_str!("soracloud/templates/single_api_release_sh.sh")
        .replace("{prelude}", IROHA_SHELL_COMMAND_PRELUDE)
}

fn single_api_deploy_sh() -> String {
    include_str!("soracloud/templates/single_api_deploy_sh.sh")
        .replace("{prelude}", IROHA_SHELL_COMMAND_PRELUDE)
}

fn single_api_upgrade_sh() -> String {
    include_str!("soracloud/templates/single_api_upgrade_sh.sh")
        .replace("{prelude}", IROHA_SHELL_COMMAND_PRELUDE)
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
mod tests;
