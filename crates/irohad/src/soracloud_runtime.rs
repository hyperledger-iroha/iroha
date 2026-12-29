//! Embedded Soracloud runtime-manager reconciliation for `irohad`.
//!
//! This subsystem continuously projects authoritative Soracloud world state
//! into a node-local materialization plan and now serves deterministic local
//! reads/apartment observations directly from the committed snapshot plus the
//! hydrated artifact cache. Soracloud runtime v1 runs IVM handlers directly
//! and supervises hosted HTTP revisions (`Inrou`) as loopback services.
//!
//! Ordered mailbox execution and public query local reads now run admitted IVM
//! bundles directly through the Soracloud host surface while asset local reads
//! still resolve from the committed snapshot plus hydrated artifact cache.
//! The Soracloud host has no ledger world-state snapshot, so it rejects the
//! complete state-backed AXT syscall family instead of delegating it to the
//! standalone core-host shim.

#[cfg(unix)]
use std::os::unix::fs::{MetadataExt as _, PermissionsExt};
use std::{
    cmp::{Ordering, Reverse},
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Read as _, Seek as _, Write as _},
    net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs},
    num::NonZeroUsize,
    ops::{Deref, DerefMut},
    path::{Path, PathBuf},
    process::{ChildStdin, Command, Stdio},
    str::FromStr,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering as AtomicOrdering},
        mpsc,
    },
    thread,
    time::Duration,
};

use eyre::WrapErr;
use iroha_core::soracloud_runtime::{
    SORACLOUD_APARTMENT_AUTONOMY_EXECUTION_SUMMARY_VERSION_V1,
    SORACLOUD_HOSTED_HTTP_RUNTIME_STATE_FILE_V1, SORACLOUD_HOSTED_HTTP_RUNTIME_STATE_VERSION_V1,
    SoracloudApartmentAutonomyExecutionSummaryV1, SoracloudApartmentAutonomyWorkflowStepSummaryV1,
    SoracloudApartmentExecutionRequest, SoracloudApartmentExecutionResult,
    SoracloudHostedHttpReplicaRuntimeStateV1, SoracloudHostedHttpRuntimeStateV1,
    SoracloudLocalReadRequest, SoracloudLocalReadResponse, SoracloudOrderedMailboxExecutionRequest,
    SoracloudOrderedMailboxExecutionResult, SoracloudRuntime, SoracloudRuntimeApartmentPlan,
    SoracloudRuntimeArtifactPlan, SoracloudRuntimeExecutionError,
    SoracloudRuntimeExecutionErrorKind, SoracloudRuntimeHfSourcePlan,
    SoracloudRuntimeHfSourceStatus, SoracloudRuntimeInrouPlan, SoracloudRuntimeLeaseVolumePlan,
    SoracloudRuntimeMailboxPlan, SoracloudRuntimeReadHandle, SoracloudRuntimeReplicaPlan,
    SoracloudRuntimeRevisionRole, SoracloudRuntimeServicePlan, SoracloudRuntimeSnapshot,
    SoracloudUploadedModelEncryptionRecipient, soracloud_hf_generated_bundle_payload_if_applicable,
    soracloud_hf_generated_source_binding,
};
use iroha_core::state::{State, StateView, WorldReadOnly};
use iroha_core::{
    executor::quote_nexus_fee_admission_draft, queue::Queue, tx::AcceptedTransaction,
};
use iroha_crypto::Hash;
#[cfg(test)]
use iroha_crypto::KeyPair;
#[cfg(test)]
use iroha_data_model::soracloud::SoraNetworkAllowlistEntryV1;
#[cfg(test)]
use iroha_data_model::transaction::SignedTransaction;
use iroha_data_model::{
    ChainId, Encode,
    account::AccountId,
    isi::{self, InstructionBox},
    name::Name,
    smart_contract::manifest::ManifestProvenance,
    soracloud::{
        SORA_INROU_HOST_CAPABILITY_RECORD_VERSION_V1, SORA_INROU_REPLICA_RUNTIME_STATE_VERSION_V1,
        SORA_RUNTIME_RECEIPT_VERSION_V1, SORA_SERVICE_MAILBOX_MESSAGE_VERSION_V1,
        SORA_UPLOADED_MODEL_ENCRYPTION_RECIPIENT_VERSION_V1, SORACLOUD_HOST_RESPONSE_VERSION_V1,
        SoraAgentApartmentRecordV1, SoraAgentRuntimeStatusV1, SoraArtifactKindV1,
        SoraCapabilityPolicyV1, SoraCertifiedResponsePolicyV1, SoraConfigExportTargetV1,
        SoraContainerRuntimeV1, SoraDeploymentBundleV1, SoraHfPlacementHostAssignmentV1,
        SoraHfPlacementHostRoleV1, SoraHfPlacementHostStatusV1, SoraHfPlacementRecordV1,
        SoraHfSharedLeaseMemberStatusV1, SoraHfSharedLeaseStatusV1, SoraHfSourceStatusV1,
        SoraInrouGuestIsaV1, SoraInrouHostCapabilityRecordV1, SoraInrouReplicaPlacementV1,
        SoraInrouReplicaRuntimeStateV1, SoraInrouRuntimeBackendV1, SoraLeaseVolumeKindV1,
        SoraModelHostViolationKindV1, SoraNetworkPolicyV1, SoraRouteVisibilityV1,
        SoraRuntimeReceiptV1, SoraServiceDeploymentStateV1, SoraServiceHandlerClassV1,
        SoraServiceHandlerV1, SoraServiceHealthStatusV1, SoraServiceLeaseStatusV1,
        SoraServiceLifecycleActionV1, SoraServiceMailboxMessageV1, SoraServiceRuntimeStateV1,
        SoraServiceStateEntryV1, SoraStateBindingV1, SoraStateMutationOperationV1,
        SoraUploadedModelKeyEncapsulationV1, SoraUploadedModelKeyWrapAeadV1,
        SoracloudAppendJournalResponseV1, SoracloudEgressFetchRequestV1,
        SoracloudEgressFetchResponseV1, SoracloudEmitMailboxMessageRequestV1,
        SoracloudEmitMailboxMessageResponseV1, SoracloudEmitStateMutationRequestV1,
        SoracloudEmitStateMutationResponseV1, SoracloudHostOperationV1,
        SoracloudHostRequestEnvelopeV1, SoracloudHostRequestPayloadV1,
        SoracloudHostResponseEnvelopeV1, SoracloudHostResponsePayloadV1,
        SoracloudPublishCheckpointResponseV1, SoracloudReadCommittedStateResponseV1,
        SoracloudReadConfigResponseV1, SoracloudReadCredentialResponseV1,
        SoracloudReadSecretEnvelopeResponseV1, SoracloudReadSecretResponseV1,
        encode_inrou_host_advertise_provenance_payload,
        encode_model_host_heartbeat_provenance_payload,
    },
    sorafs::pin_registry::ManifestDigest,
    transaction::{TransactionBuilder, TransactionPayload},
};
use iroha_futures::supervisor::{Child, OnShutdown, ShutdownSignal};
use iroha_primitives::{json::Json, numeric::NumericOperationError};
#[cfg(test)]
use iroha_torii::sorafs::api::StorageStoredFileDto;
use iroha_torii::sorafs::{
    EndpointKind, ProviderAdvertCache, ReplicationOrderV1, TransportProtocol,
    api::StorageManifestResponseDto,
    site::{decode_content_cid, encode_content_cid},
};
use ivm::{
    CoreHost, IVM, IVMHost, Memory, PointerType, PreparedContract, RuntimeTemplate, VMError,
    prepare_contract,
    syscalls::{
        self as ivm_syscalls, SYSCALL_SORACLOUD_APPEND_JOURNAL, SYSCALL_SORACLOUD_EGRESS_FETCH,
        SYSCALL_SORACLOUD_EMIT_MAILBOX_MESSAGE, SYSCALL_SORACLOUD_EMIT_STATE_MUTATION,
        SYSCALL_SORACLOUD_PUBLISH_CHECKPOINT, SYSCALL_SORACLOUD_READ_COMMITTED_STATE,
        SYSCALL_SORACLOUD_READ_CONFIG, SYSCALL_SORACLOUD_READ_CREDENTIAL,
        SYSCALL_SORACLOUD_READ_SECRET, SYSCALL_SORACLOUD_READ_SECRET_ENVELOPE,
    },
};
use mv::storage::StorageReadOnly;
use parking_lot::{Mutex, RwLock};
use rand::{
    rand_core::{TryCryptoRng, TryRngCore as _},
    rngs::OsRng,
};
use sorafs_car::{
    CarBuildPlan, CarChunk, CarWriter, FilePlan,
    bundle_archive::{
        BundleArchiveEntry, BundleArchiveEntryKind, BundleArchiveLimits, visit_gzip_ustar,
    },
    compute_chunk_plan_digest_sha3, compute_por_root,
};
use sorafs_node::store::StoredManifest;
use tokio::{sync::RwLock as AsyncRwLock, task::JoinHandle};
use x25519_dalek::{PublicKey as X25519PublicKey, StaticSecret as X25519StaticSecret};

const SORACLOUD_UPLOADED_MODEL_UPLOAD_KEY_VERSION_V1: u32 = 1;
const SORACLOUD_UPLOADED_MODEL_UPLOAD_KEY_DIR: &str = "uploaded_model_keys";
const SORACLOUD_UPLOADED_MODEL_UPLOAD_KEY_FILE: &str = "x25519_v1.bin";
const MODEL_HOST_VIOLATION_REPORT_COOLDOWN_MS: u64 = 30_000;
const GENERATED_HF_RECONCILE_REQUEST_COOLDOWN_MS: u64 = 30_000;
const SORACLOUD_COOLDOWN_TRACKER_MAX_ENTRIES: usize = 4_096;
const INROU_HOST_ADVERT_ATTEMPT_COOLDOWN_MS: u64 = 10_000;
const INROU_HOST_HEARTBEAT_TTL_FLOOR_MS: u64 = 300_000;
// Avoid rewriting authoritative adverts just to push the same heartbeat expiry forward.
const INROU_HOST_HEARTBEAT_REFRESH_MARGIN_FLOOR_MS: u64 = 60_000;
const INROU_PLACEMENT_RECONCILE_ATTEMPT_COOLDOWN_MS: u64 = 10_000;
const SORACLOUD_LOCAL_READ_MAX_SNAPSHOT_LAG_BLOCKS: u64 = 64;
const INROU_PORTABLE_START_GRACE_FLOOR: Duration = Duration::from_secs(180);
const INROU_PORTABLE_BUNDLE_BLOCK_MEMBER: &str = "inrou_bundle.raw";
const INROU_PORTABLE_BUNDLE_DEVICE_SERIAL: &str = "sora_bundle";
const INROU_PORTABLE_BLOCK_SECTOR_BYTES: usize = 512;
const INROU_PORTABLE_BUNDLE_GUEST_ROOT: &str = "/var/lib/soracloud/materialization/bundle";
/// Largest variable response body a Soracloud syscall may materialize.
///
/// Host-produced TLVs spill from INPUT into HEAP. Accepting a body larger than
/// the maximum spill region could never succeed and would make pre-syscall gas
/// reservation unbounded.
const SORACLOUD_HOST_VARIABLE_RESPONSE_MAX_BYTES: usize = Memory::HEAP_MAX_SIZE as usize;
/// Largest HTTP content-type value copied into an IVM egress response.
const SORACLOUD_EGRESS_CONTENT_TYPE_MAX_BYTES: usize = 1_024;
const SORACLOUD_HTTP_RESPONSE_READ_BUFFER_BYTES: usize = 64 * 1024;
const SORACLOUD_HTTP_RESPONSE_INITIAL_ALLOCATION_BYTES: usize = 8 * 1024;
const SORACLOUD_REMOTE_MANIFEST_MAX_RESPONSE_BYTES: u64 = 1024 * 1024;
const SORACLOUD_REMOTE_HYDRATION_PLAN_MAX_RESPONSE_BYTES: u64 = 16 * 1024 * 1024;
const SORACLOUD_REMOTE_STREAM_TOKEN_MAX_RESPONSE_BYTES: u64 = 64 * 1024;
const SORACLOUD_REMOTE_CHUNK_MAX_RESPONSE_BYTES: u64 = 64 * 1024 * 1024;
const SORACLOUD_REMOTE_HYDRATION_PAGE_LIMIT: usize = 500;

fn build_remote_hydration_http_client() -> eyre::Result<reqwest::blocking::Client> {
    reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .wrap_err("build Soracloud remote hydration HTTP client")
}

fn read_soracloud_http_response_body_bounded(
    reader: &mut impl io::Read,
    declared_length: Option<u64>,
    maximum_bytes: u64,
) -> eyre::Result<Vec<u8>> {
    if maximum_bytes == 0 {
        eyre::bail!("Soracloud HTTP response byte limit must be positive");
    }
    if let Some(length) = declared_length
        && length > maximum_bytes
    {
        eyre::bail!(
            "Soracloud HTTP response Content-Length {length} exceeds the {maximum_bytes}-byte limit"
        );
    }

    let maximum = usize::try_from(maximum_bytes)
        .wrap_err("Soracloud HTTP response byte limit does not fit this host")?;
    let initial_capacity = declared_length
        .and_then(|length| usize::try_from(length).ok())
        .unwrap_or(SORACLOUD_HTTP_RESPONSE_INITIAL_ALLOCATION_BYTES)
        .min(SORACLOUD_HTTP_RESPONSE_INITIAL_ALLOCATION_BYTES)
        .min(maximum);
    let mut body = Vec::new();
    body.try_reserve_exact(initial_capacity)
        .wrap_err("reserve initial Soracloud HTTP response buffer")?;
    let mut buffer = [0_u8; SORACLOUD_HTTP_RESPONSE_READ_BUFFER_BYTES];

    loop {
        let remaining = maximum
            .checked_sub(body.len())
            .ok_or_else(|| eyre::eyre!("Soracloud HTTP response body length overflow"))?;
        let read_capacity = remaining.min(buffer.len());
        if read_capacity == 0 {
            let read = read_soracloud_http_response_chunk(reader, &mut buffer[..1])?;
            if read == 0 {
                break;
            }
            eyre::bail!("Soracloud HTTP response body exceeds the {maximum_bytes}-byte limit");
        }

        let read = read_soracloud_http_response_chunk(reader, &mut buffer[..read_capacity])?;
        if read == 0 {
            break;
        }
        let required_len = body
            .len()
            .checked_add(read)
            .ok_or_else(|| eyre::eyre!("Soracloud HTTP response body length overflow"))?;
        reserve_soracloud_http_response_capacity(&mut body, required_len, maximum)?;
        body.extend_from_slice(&buffer[..read]);
    }

    let actual_length = u64::try_from(body.len()).unwrap_or(u64::MAX);
    if let Some(length) = declared_length
        && length != actual_length
    {
        eyre::bail!(
            "Soracloud HTTP response body length {actual_length} does not match Content-Length {length}"
        );
    }
    Ok(body)
}

fn reserve_soracloud_http_response_capacity(
    body: &mut Vec<u8>,
    required_len: usize,
    maximum: usize,
) -> eyre::Result<()> {
    if required_len > maximum {
        eyre::bail!("Soracloud HTTP response reservation exceeds its byte limit");
    }
    if body.capacity() >= required_len {
        return Ok(());
    }
    let growth_target = body
        .capacity()
        .max(1)
        .saturating_mul(2)
        .max(required_len)
        .min(maximum);
    body.try_reserve_exact(growth_target.saturating_sub(body.len()))
        .wrap_err("reserve Soracloud HTTP response buffer")
}

fn read_soracloud_http_response_chunk(
    reader: &mut impl io::Read,
    buffer: &mut [u8],
) -> eyre::Result<usize> {
    loop {
        match reader.read(buffer) {
            Ok(read) if read <= buffer.len() => return Ok(read),
            Ok(read) => {
                eyre::bail!(
                    "Soracloud HTTP response reader reported {read} bytes for a {}-byte buffer",
                    buffer.len()
                );
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error).wrap_err("read Soracloud HTTP response body"),
        }
    }
}

fn read_soracloud_http_response_bounded(
    mut response: reqwest::blocking::Response,
    maximum_bytes: u64,
    label: &str,
) -> eyre::Result<Vec<u8>> {
    let declared_length = response.content_length();
    read_soracloud_http_response_body_bounded(&mut response, declared_length, maximum_bytes)
        .wrap_err_with(|| format!("read bounded {label} response"))
}

/// Runtime-manager configuration derived from the explicit Soracloud runtime settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SoracloudRuntimeManagerConfig {
    /// Whether runtime production posture checks are enabled.
    pub production_mode: bool,
    /// Root directory for local runtime materialization state.
    pub state_dir: PathBuf,
    /// Reconciliation cadence against authoritative state.
    pub reconcile_interval: Duration,
    /// Reserved concurrency budget for future hydration workers.
    pub hydration_concurrency: NonZeroUsize,
    /// Configured artifact-cache budgets for the embedded runtime manager.
    pub cache_budgets: iroha_config::parameters::actual::SoracloudRuntimeCacheBudgets,
    /// Mutable `Inrou` microVM hosting limits.
    pub inrou: iroha_config::parameters::actual::SoracloudRuntimeInrou,
    /// Runtime-originated transaction submission settings.
    pub submission: iroha_config::parameters::actual::SoracloudRuntimeSubmission,
    /// Outbound egress policy for embedded runtimes.
    pub egress: iroha_config::parameters::actual::SoracloudRuntimeEgress,
    /// Hugging Face importer and inference bridge settings.
    pub hf: iroha_config::parameters::actual::SoracloudRuntimeHuggingFace,
    /// Local validator account used to enforce authoritative HF placement assignments.
    pub local_validator_account_id: Option<AccountId>,
    /// Local peer identifier used to confirm authoritative HF placement assignments.
    pub local_peer_id: Option<String>,
}

/// Internal sink used by the runtime manager to enqueue authoritative Soracloud mutations.
pub(crate) trait SoracloudRuntimeMutationSink: Send + Sync {
    /// Revalidate the production signer boundary before manager startup.
    ///
    /// Non-production recording and test sinks deliberately fail this check.
    fn ensure_production_qualified(&self) -> eyre::Result<()> {
        eyre::bail!("mutation sink is not backed by a qualified production signer")
    }

    /// Submit one authoritative Soracloud instruction through the normal transaction pipeline.
    fn submit_instruction(
        &self,
        instruction: InstructionBox,
        endpoint: &'static str,
    ) -> eyre::Result<()>;

    /// Submit an authoritative model-host heartbeat using the sink's configured validator authority.
    fn submit_model_host_heartbeat(
        &self,
        validator_account_id: &AccountId,
        heartbeat_expires_at_ms: u64,
    ) -> eyre::Result<()>;

    /// Submit or refresh the authoritative Inrou host advert using the sink's configured validator authority.
    fn submit_inrou_host_capability(
        &self,
        capability: &SoraInrouHostCapabilityRecordV1,
    ) -> eyre::Result<()>;

    /// Submit an authoritative Inrou placement reconciliation request.
    fn submit_inrou_placement_reconcile(&self) -> eyre::Result<()> {
        self.submit_instruction(
            InstructionBox::from(isi::soracloud::ReconcileSoracloudInrouPlacements),
            "/internal/soracloud/runtime/inrou-placement-reconcile",
        )
    }
}

/// Queue-backed mutation sink used by `irohad` to report runtime-originated Soracloud health events.
#[derive(Clone)]
pub(crate) struct QueuedSoracloudRuntimeMutationSink {
    chain_id: Arc<ChainId>,
    queue: Arc<Queue>,
    state: Arc<State>,
    authority: AccountId,
    binding: crate::soracloud_runtime_signer::SoracloudRuntimeSignerBindingV1,
    signer: Arc<dyn crate::soracloud_runtime_signer::SoracloudRuntimeMutationSignerV1>,
    submission: iroha_config::parameters::actual::SoracloudRuntimeSubmission,
}

impl QueuedSoracloudRuntimeMutationSink {
    /// Construct a queue-backed sink using the exact configured external authority.
    ///
    /// # Errors
    ///
    /// Returns an error when the public binding is missing or invalid, or when
    /// the injected provider is unavailable, substituted, stale, revoked, or
    /// test-marked.
    pub(crate) fn new(
        chain_id: Arc<ChainId>,
        queue: Arc<Queue>,
        state: Arc<State>,
        signer: Arc<dyn crate::soracloud_runtime_signer::SoracloudRuntimeMutationSignerV1>,
        submission: iroha_config::parameters::actual::SoracloudRuntimeSubmission,
    ) -> eyre::Result<Self> {
        let configured = submission.signer.as_ref().ok_or_else(|| {
            eyre::eyre!("queue-backed mutation sink requires a configured signer binding")
        })?;
        let binding =
            crate::soracloud_runtime_signer::SoracloudRuntimeSignerBindingV1::try_from_config(
                configured,
            )
            .map_err(|error| eyre::eyre!("invalid configured signer binding: {error:?}"))?;
        let signer = crate::soracloud_runtime_signer::qualify_soracloud_runtime_mutation_signer_v1(
            binding.clone(),
            signer,
        )
        .map_err(|error| eyre::eyre!("runtime signer qualification failed: {error:?}"))?;
        let authority = binding.authority().clone();
        Ok(Self {
            chain_id,
            queue,
            state,
            authority,
            binding,
            signer,
            submission,
        })
    }
}

impl SoracloudRuntimeMutationSink for QueuedSoracloudRuntimeMutationSink {
    fn ensure_production_qualified(&self) -> eyre::Result<()> {
        crate::soracloud_runtime_signer::qualify_soracloud_runtime_mutation_signer_v1(
            self.binding.clone(),
            Arc::clone(&self.signer),
        )
        .map(|_| ())
        .map_err(|error| eyre::eyre!("runtime signer is no longer production-qualified: {error:?}"))
    }

    fn submit_instruction(
        &self,
        instruction: InstructionBox,
        endpoint: &'static str,
    ) -> eyre::Result<()> {
        let mut payload = build_soracloud_runtime_submission_payload(
            (*self.chain_id).clone(),
            self.authority.clone(),
            instruction,
            self.submission.fee_payment_intent(),
            endpoint,
        )?;
        let route = self
            .queue
            .route_payload_with_state(&payload, self.state.as_ref())
            .wrap_err_with(|| {
                format!("route internal Soracloud runtime mutation at `{endpoint}`")
            })?;
        let latest_header = self.state.latest_block_header_fast();
        let observation_time_ms = latest_header
            .as_ref()
            .map_or(0, |header| header.creation_time_ms);
        let next_block_height = latest_header
            .as_ref()
            .map_or(1, |header| header.height().get().saturating_add(1));
        let nexus = self.state.nexus_snapshot();
        let pipeline = self.state.pipeline_snapshot();
        let quote = {
            let world = self.state.world_view();
            quote_nexus_fee_admission_draft(
                &world,
                &nexus,
                &pipeline,
                &payload,
                observation_time_ms,
                next_block_height,
                Some(route.dataspace_id),
            )
        }
        .map_err(|error| {
            eyre::eyre!("quote internal Soracloud runtime mutation at `{endpoint}`: {error:?}")
        })?;
        payload.fee_payment = quote.recommended_intent;
        let tx = self
            .signer
            .sign_transaction(payload)
            .map_err(|error| {
                eyre::eyre!(
                    "external signer refused internal Soracloud runtime mutation at `{endpoint}`: {error:?}"
                )
            })?;
        let (max_clock_drift, transaction_params, crypto) = {
            let world = self.state.world_view();
            let params = world.parameters();
            (
                params.sumeragi().max_clock_drift(),
                params.transaction(),
                self.state.crypto(),
            )
        };
        let accepted = AcceptedTransaction::accept(
            tx,
            &self.chain_id,
            max_clock_drift,
            transaction_params,
            crypto.as_ref(),
        )
        .wrap_err_with(|| format!("accept internal Soracloud runtime mutation at `{endpoint}`"))?;
        self.queue
            .push_with_lane_with_state(accepted, self.state.as_ref())
            .map(|_| ())
            .map_err(|failure| {
                eyre::eyre!(
                    "enqueue internal Soracloud runtime mutation at `{endpoint}`: {}",
                    failure.err
                )
            })
    }

    fn submit_model_host_heartbeat(
        &self,
        validator_account_id: &AccountId,
        heartbeat_expires_at_ms: u64,
    ) -> eyre::Result<()> {
        if *validator_account_id != self.authority {
            eyre::bail!(
                "runtime model-host heartbeat validator `{validator_account_id}` does not match sink authority `{}`",
                self.authority
            );
        }
        let provenance_preimage = encode_model_host_heartbeat_provenance_payload(
            validator_account_id,
            heartbeat_expires_at_ms,
        )
        .wrap_err("encode runtime model-host heartbeat provenance payload")?;
        let instruction = InstructionBox::from(isi::soracloud::HeartbeatSoracloudModelHost {
            validator_account_id: validator_account_id.clone(),
            heartbeat_expires_at_ms,
            provenance: ManifestProvenance {
                signer: self
                    .signer
                    .public_key()
                    .map_err(|error| eyre::eyre!("probe runtime signer key: {error:?}"))?,
                signature: self
                    .signer
                    .sign_provenance(
                        iroha_data_model::soracloud::SoracloudRuntimeProvenancePurposeV1::ModelHostHeartbeat,
                        &provenance_preimage,
                    )
                    .map_err(|error| {
                        eyre::eyre!(
                            "external signer refused model-host heartbeat provenance: {error:?}"
                        )
                    })?,
            },
        });
        self.submit_instruction(
            instruction,
            "/internal/soracloud/runtime/model-host-heartbeat",
        )
    }

    fn submit_inrou_host_capability(
        &self,
        capability: &SoraInrouHostCapabilityRecordV1,
    ) -> eyre::Result<()> {
        if capability.validator_account_id != self.authority {
            eyre::bail!(
                "runtime Inrou host advert validator `{}` does not match sink authority `{}`",
                capability.validator_account_id,
                self.authority
            );
        }
        let provenance_preimage = encode_inrou_host_advertise_provenance_payload(capability)
            .wrap_err("encode runtime Inrou host advert provenance payload")?;
        let instruction = InstructionBox::from(isi::soracloud::AdvertiseSoracloudInrouHost {
            capability: capability.clone(),
            provenance: ManifestProvenance {
                signer: self
                    .signer
                    .public_key()
                    .map_err(|error| eyre::eyre!("probe runtime signer key: {error:?}"))?,
                signature: self
                    .signer
                    .sign_provenance(
                        iroha_data_model::soracloud::SoracloudRuntimeProvenancePurposeV1::InrouHostAdvert,
                        &provenance_preimage,
                    )
                    .map_err(|error| {
                        eyre::eyre!(
                            "external signer refused Inrou host-advert provenance: {error:?}"
                        )
                    })?,
            },
        });
        self.submit_instruction(instruction, "/internal/soracloud/runtime/inrou-host-advert")
    }
}

fn build_soracloud_runtime_submission_payload(
    chain_id: ChainId,
    authority: AccountId,
    instruction: InstructionBox,
    fee_payment: iroha_data_model::transaction::FeePaymentIntent,
    endpoint: &'static str,
) -> eyre::Result<TransactionPayload> {
    TransactionBuilder::new(chain_id, authority, fee_payment)
        .with_instructions([instruction])
        .into_payload()
        .wrap_err_with(|| format!("build internal Soracloud runtime mutation at `{endpoint}`"))
}

#[cfg(test)]
fn sign_soracloud_runtime_submission_payload(
    payload: TransactionPayload,
    key_pair: &KeyPair,
    endpoint: &'static str,
) -> eyre::Result<SignedTransaction> {
    TransactionBuilder::from_payload(payload)
        .wrap_err_with(|| {
            format!("rebuild quoted internal Soracloud runtime mutation at `{endpoint}`")
        })?
        .try_sign(key_pair.private_key())
        .wrap_err_with(|| format!("sign internal Soracloud runtime mutation at `{endpoint}`"))
}

#[cfg(test)]
fn sign_soracloud_runtime_provenance(
    key_pair: &KeyPair,
    payload: &[u8],
    context: &'static str,
) -> eyre::Result<iroha_crypto::Signature> {
    iroha_crypto::Signature::try_new(key_pair.private_key(), payload).wrap_err(context)
}

fn current_host_inrou_guest_isa() -> SoraInrouGuestIsaV1 {
    #[cfg(target_arch = "x86_64")]
    {
        return SoraInrouGuestIsaV1::X8664;
    }

    #[cfg(target_arch = "aarch64")]
    {
        return SoraInrouGuestIsaV1::Aarch64;
    }

    #[allow(unreachable_code)]
    SoraInrouGuestIsaV1::Aarch64
}

fn portable_vm_guest_machine_profile(
    guest_isa: SoraInrouGuestIsaV1,
) -> PortableVmGuestMachineProfile {
    match guest_isa {
        SoraInrouGuestIsaV1::X8664 => PortableVmGuestMachineProfile {
            emulator_candidates: &["qemu-system-x86_64"],
            machine_type: "q35",
            serial_console: "ttyS0",
            root_label: "rootfs-x86_64",
            block_device: "virtio-blk-pci",
            net_device: "virtio-net-pci",
        },
        SoraInrouGuestIsaV1::Aarch64 => PortableVmGuestMachineProfile {
            emulator_candidates: &["qemu-system-aarch64"],
            machine_type: "virt",
            serial_console: "ttyAMA0",
            root_label: "rootfs-aarch64",
            block_device: "virtio-blk-device",
            net_device: "virtio-net-device",
        },
    }
}

fn default_portable_vm_accel() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "hvf"
    }
    #[cfg(target_os = "windows")]
    {
        "whpx"
    }
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    {
        #[cfg(target_os = "linux")]
        if Path::new("/dev/kvm").exists() {
            return "kvm";
        }
        "tcg"
    }
}

fn portable_vm_accel() -> eyre::Result<String> {
    portable_vm_accel_from(std::env::var("IROHA_INROU_PORTABLE_ACCEL").ok().as_deref())
}

fn portable_vm_accel_from(configured: Option<&str>) -> eyre::Result<String> {
    let configured = configured.unwrap_or("auto").trim().to_owned();
    match configured.as_str() {
        "" | "auto" => Ok(default_portable_vm_accel().to_owned()),
        "tcg" | "kvm" | "hvf" | "whpx" => Ok(configured),
        other => eyre::bail!(
            "unsupported IROHA_INROU_PORTABLE_ACCEL `{other}`; expected one of auto, tcg, kvm, hvf, whpx"
        ),
    }
}

fn portable_vm_backend_is_available() -> bool {
    let profile = portable_vm_guest_machine_profile(current_host_inrou_guest_isa());
    resolve_executable_candidates(profile.emulator_candidates).is_some()
        && resolve_inrou_qemu_img_executable().is_some()
}

fn firecracker_kvm_backend_is_available() -> bool {
    #[cfg(target_os = "linux")]
    {
        Path::new("/dev/kvm").exists()
            && resolve_executable_on_path("firecracker").is_some()
            && resolve_executable_on_path("ip").is_some()
            && resolve_executable_on_path("iptables").is_some()
            && resolve_inrou_mke2fs_executable().is_some()
    }

    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

fn supported_inrou_backends_for_host() -> BTreeSet<SoraInrouRuntimeBackendV1> {
    let mut backends = BTreeSet::new();
    if portable_vm_backend_is_available() {
        backends.insert(SoraInrouRuntimeBackendV1::PortableVm);
    }
    if firecracker_kvm_backend_is_available() {
        backends.insert(SoraInrouRuntimeBackendV1::FirecrackerKvm);
    }
    backends
}

fn default_zero_capacity_inrou_backends() -> BTreeSet<SoraInrouRuntimeBackendV1> {
    BTreeSet::from([SoraInrouRuntimeBackendV1::PortableVm])
}

#[cfg(test)]
fn inrou_host_platform_supports_local_materialization() -> bool {
    !supported_inrou_backends_for_host().is_empty()
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ModelHostViolationReportKey {
    validator_account_id: AccountId,
    kind: SoraModelHostViolationKindV1,
    placement_id: Option<Hash>,
}

impl ModelHostViolationReportKey {
    fn kind_sort_key(kind: SoraModelHostViolationKindV1) -> u8 {
        match kind {
            SoraModelHostViolationKindV1::WarmupNoShow => 0,
            SoraModelHostViolationKindV1::AssignedHeartbeatMiss => 1,
            SoraModelHostViolationKindV1::AdvertContradiction => 2,
        }
    }
}

impl PartialOrd for ModelHostViolationReportKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for ModelHostViolationReportKey {
    fn cmp(&self, other: &Self) -> Ordering {
        self.validator_account_id
            .cmp(&other.validator_account_id)
            .then_with(|| Self::kind_sort_key(self.kind).cmp(&Self::kind_sort_key(other.kind)))
            .then_with(|| self.placement_id.cmp(&other.placement_id))
    }
}

fn bounded_cooldown_allows_attempt<K: Clone + Ord>(
    attempts_ms: &mut BTreeMap<K, u64>,
    key: &K,
    now_ms: u64,
    cooldown_ms: u64,
    max_entries: usize,
) -> bool {
    attempts_ms.retain(|_, attempted_at_ms| now_ms.saturating_sub(*attempted_at_ms) < cooldown_ms);
    if attempts_ms.contains_key(key) || attempts_ms.len() >= max_entries {
        return false;
    }
    attempts_ms.insert(key.clone(), now_ms);
    true
}

struct SoracloudModelHostViolationReporter {
    mutation_sink: Option<Arc<dyn SoracloudRuntimeMutationSink>>,
    recent_attempts_ms: Mutex<BTreeMap<ModelHostViolationReportKey, u64>>,
}

impl SoracloudModelHostViolationReporter {
    fn disabled() -> Arc<Self> {
        Arc::new(Self {
            mutation_sink: None,
            recent_attempts_ms: Mutex::new(BTreeMap::new()),
        })
    }

    fn with_mutation_sink(mutation_sink: Arc<dyn SoracloudRuntimeMutationSink>) -> Arc<Self> {
        Arc::new(Self {
            mutation_sink: Some(mutation_sink),
            recent_attempts_ms: Mutex::new(BTreeMap::new()),
        })
    }

    fn report(
        &self,
        view: &StateView<'_>,
        validator_account_id: &AccountId,
        kind: SoraModelHostViolationKindV1,
        placement_id: Option<Hash>,
        detail: Option<String>,
    ) {
        let Some(mutation_sink) = self.mutation_sink.as_ref() else {
            return;
        };
        let key = ModelHostViolationReportKey {
            validator_account_id: validator_account_id.clone(),
            kind,
            placement_id,
        };
        if self.authoritative_evidence_exists(view, &key) || !self.cooldown_allows_attempt(&key) {
            return;
        }
        let log_key = key.clone();
        let instruction = InstructionBox::from(isi::soracloud::ReportSoracloudModelHostViolation {
            validator_account_id: key.validator_account_id.clone(),
            kind: key.kind,
            placement_id: key.placement_id,
            detail,
        });
        if let Err(error) = mutation_sink.submit_instruction(
            instruction,
            "/internal/soracloud/runtime/model-host-violation",
        ) {
            iroha_logger::warn!(
                ?error,
                validator_account_id = %log_key.validator_account_id,
                kind = ?log_key.kind,
                placement_id = ?log_key.placement_id,
                "failed to submit Soracloud model-host violation from runtime health"
            );
            return;
        }
        if let Err(error) = mutation_sink.submit_instruction(
            InstructionBox::from(isi::soracloud::ReconcileSoracloudModelHosts),
            "/internal/soracloud/runtime/model-host-reconcile",
        ) {
            iroha_logger::warn!(
                ?error,
                validator_account_id = %log_key.validator_account_id,
                kind = ?log_key.kind,
                placement_id = ?log_key.placement_id,
                "failed to submit Soracloud model-host reconcile after runtime health report"
            );
        }
    }

    fn authoritative_evidence_exists(
        &self,
        view: &StateView<'_>,
        key: &ModelHostViolationReportKey,
    ) -> bool {
        view.world()
            .soracloud_model_host_violation_evidence()
            .iter()
            .any(|(_evidence_id, record)| {
                record.validator_account_id == key.validator_account_id
                    && record.kind == key.kind
                    && record.placement_id == key.placement_id
            })
    }

    fn cooldown_allows_attempt(&self, key: &ModelHostViolationReportKey) -> bool {
        let now_ms = soracloud_runtime_observed_at_ms();
        let mut recent_attempts_ms = self.recent_attempts_ms.lock();
        bounded_cooldown_allows_attempt(
            &mut recent_attempts_ms,
            key,
            now_ms,
            MODEL_HOST_VIOLATION_REPORT_COOLDOWN_MS,
            SORACLOUD_COOLDOWN_TRACKER_MAX_ENTRIES,
        )
    }
}

impl SoracloudRuntimeManagerConfig {
    /// Build a runtime-manager configuration from the parsed Soracloud runtime settings.
    #[must_use]
    pub fn from_runtime_config(
        config: &iroha_config::parameters::actual::SoracloudRuntime,
    ) -> Self {
        config.assert_production_posture();
        Self {
            production_mode: config.production_mode,
            state_dir: config.state_dir.clone(),
            reconcile_interval: config.reconcile_interval,
            hydration_concurrency: config.hydration_concurrency,
            cache_budgets: config.cache_budgets.clone(),
            inrou: config.inrou,
            submission: config.submission.clone(),
            egress: config.egress.clone(),
            hf: config.hf.clone(),
            local_validator_account_id: None,
            local_peer_id: None,
        }
    }

    /// Attach the local host identity used for placement-aware HF execution.
    #[must_use]
    pub fn with_local_host_identity(
        mut self,
        validator_account_id: AccountId,
        peer_id: impl Into<String>,
    ) -> Self {
        self.local_validator_account_id = Some(validator_account_id);
        self.local_peer_id = Some(peer_id.into());
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SoracloudArtifactFileFingerprint {
    bytes: u64,
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
    #[cfg(unix)]
    modified_seconds: i64,
    #[cfg(unix)]
    modified_nanoseconds: i64,
    #[cfg(unix)]
    changed_seconds: i64,
    #[cfg(unix)]
    changed_nanoseconds: i64,
    #[cfg(not(unix))]
    modified_nanoseconds: Option<u128>,
}

impl SoracloudArtifactFileFingerprint {
    fn from_metadata(
        metadata: &fs::Metadata,
        cache_path: &Path,
    ) -> Result<Self, SoracloudRuntimeExecutionError> {
        if !metadata.is_file() {
            return Err(SoracloudRuntimeExecutionError::new(
                SoracloudRuntimeExecutionErrorKind::Internal,
                format!(
                    "hydrated Soracloud artifact cache {} is not a regular file",
                    cache_path.display()
                ),
            ));
        }
        #[cfg(unix)]
        if metadata.nlink() != 1 {
            return Err(SoracloudRuntimeExecutionError::new(
                SoracloudRuntimeExecutionErrorKind::Internal,
                format!(
                    "hydrated Soracloud artifact cache {} must have exactly one hard link, found {}",
                    cache_path.display(),
                    metadata.nlink()
                ),
            ));
        }
        Ok(Self {
            bytes: metadata.len(),
            #[cfg(unix)]
            device: metadata.dev(),
            #[cfg(unix)]
            inode: metadata.ino(),
            #[cfg(unix)]
            modified_seconds: metadata.mtime(),
            #[cfg(unix)]
            modified_nanoseconds: metadata.mtime_nsec(),
            #[cfg(unix)]
            changed_seconds: metadata.ctime(),
            #[cfg(unix)]
            changed_nanoseconds: metadata.ctime_nsec(),
            #[cfg(not(unix))]
            modified_nanoseconds: metadata
                .modified()
                .ok()
                .and_then(|modified| modified.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|duration| duration.as_nanos()),
        })
    }
}

fn open_soracloud_artifact_for_validation(
    cache_path: &Path,
) -> Result<(fs::File, SoracloudArtifactFileFingerprint), SoracloudRuntimeExecutionError> {
    let named_metadata = fs::symlink_metadata(cache_path).map_err(|error| {
        SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Unavailable,
            format!(
                "inspect hydrated Soracloud artifact cache {} before opening: {error}",
                cache_path.display()
            ),
        )
    })?;
    let named_fingerprint =
        SoracloudArtifactFileFingerprint::from_metadata(&named_metadata, cache_path)?;
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;

        options.custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;

        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(cache_path).map_err(|error| {
        SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Unavailable,
            format!(
                "open hydrated Soracloud artifact cache {} without following links: {error}",
                cache_path.display()
            ),
        )
    })?;
    let metadata = file.metadata().map_err(|error| {
        SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Unavailable,
            format!(
                "inspect hydrated Soracloud artifact cache {}: {error}",
                cache_path.display()
            ),
        )
    })?;
    let fingerprint = SoracloudArtifactFileFingerprint::from_metadata(&metadata, cache_path)?;
    if fingerprint != named_fingerprint {
        return Err(SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Unavailable,
            format!(
                "hydrated Soracloud artifact cache {} changed identity while it was opened",
                cache_path.display()
            ),
        ));
    }
    Ok((file, fingerprint))
}

fn validate_opened_soracloud_artifact_after_read(
    file: &fs::File,
    cache_path: &Path,
    expected_fingerprint: &SoracloudArtifactFileFingerprint,
    observed_bytes: u64,
) -> Result<(), SoracloudRuntimeExecutionError> {
    let opened_metadata = file.metadata().map_err(|error| {
        SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Unavailable,
            format!(
                "reinspect opened hydrated Soracloud artifact cache {}: {error}",
                cache_path.display()
            ),
        )
    })?;
    let named_metadata = fs::symlink_metadata(cache_path).map_err(|error| {
        SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Unavailable,
            format!(
                "reinspect named hydrated Soracloud artifact cache {}: {error}",
                cache_path.display()
            ),
        )
    })?;
    let opened_fingerprint =
        SoracloudArtifactFileFingerprint::from_metadata(&opened_metadata, cache_path)?;
    let named_fingerprint =
        SoracloudArtifactFileFingerprint::from_metadata(&named_metadata, cache_path)?;
    if &opened_fingerprint != expected_fingerprint
        || named_fingerprint != opened_fingerprint
        || opened_fingerprint.bytes != observed_bytes
    {
        return Err(SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Unavailable,
            format!(
                "hydrated Soracloud artifact cache {} changed while it was being read",
                cache_path.display()
            ),
        ));
    }
    Ok(())
}

fn read_opened_soracloud_artifact_bounded(
    mut file: fs::File,
    cache_path: &Path,
    fingerprint: &SoracloudArtifactFileFingerprint,
    maximum_bytes: u64,
) -> Result<Vec<u8>, SoracloudRuntimeExecutionError> {
    if fingerprint.bytes > maximum_bytes {
        return Err(SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Internal,
            format!(
                "hydrated Soracloud artifact cache {} requires {} bytes, exceeding the configured {maximum_bytes}-byte limit",
                cache_path.display(),
                fingerprint.bytes
            ),
        ));
    }
    let capacity = usize::try_from(fingerprint.bytes).map_err(|_| {
        SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Internal,
            format!(
                "hydrated Soracloud artifact cache {} is too large to address",
                cache_path.display()
            ),
        )
    })?;
    let mut bytes = Vec::with_capacity(capacity);
    io::Read::by_ref(&mut file)
        .take(maximum_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|error| {
            SoracloudRuntimeExecutionError::new(
                SoracloudRuntimeExecutionErrorKind::Unavailable,
                format!(
                    "read hydrated Soracloud artifact cache {}: {error}",
                    cache_path.display()
                ),
            )
        })?;
    let observed_bytes = u64::try_from(bytes.len()).map_err(|_| {
        SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Internal,
            format!(
                "hydrated Soracloud artifact cache {} byte count does not fit u64",
                cache_path.display()
            ),
        )
    })?;
    if observed_bytes > maximum_bytes {
        return Err(SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Internal,
            format!(
                "hydrated Soracloud artifact cache {} exceeds the configured {maximum_bytes}-byte limit",
                cache_path.display()
            ),
        ));
    }
    validate_opened_soracloud_artifact_after_read(&file, cache_path, fingerprint, observed_bytes)?;
    Ok(bytes)
}

fn verify_cached_soracloud_artifact(
    cache_path: &Path,
    expected_hash: Hash,
    maximum_bytes: u64,
) -> Result<SoracloudArtifactFileFingerprint, SoracloudRuntimeExecutionError> {
    let (_file, fingerprint) =
        open_verified_cached_soracloud_artifact(cache_path, expected_hash, maximum_bytes)?;
    Ok(fingerprint)
}

fn open_verified_cached_soracloud_artifact(
    cache_path: &Path,
    expected_hash: Hash,
    maximum_bytes: u64,
) -> Result<(fs::File, SoracloudArtifactFileFingerprint), SoracloudRuntimeExecutionError> {
    let (mut file, fingerprint) = open_soracloud_artifact_for_validation(cache_path)?;
    if fingerprint.bytes > maximum_bytes {
        return Err(SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Internal,
            format!(
                "hydrated Soracloud artifact cache {} requires {} bytes, exceeding the configured {maximum_bytes}-byte limit",
                cache_path.display(),
                fingerprint.bytes
            ),
        ));
    }
    let (actual_hash, observed_bytes) = Hash::new_from_reader_bounded(&mut file, maximum_bytes)
        .map_err(|error| {
            SoracloudRuntimeExecutionError::new(
                SoracloudRuntimeExecutionErrorKind::Unavailable,
                format!(
                    "hash hydrated Soracloud artifact cache {}: {error}",
                    cache_path.display()
                ),
            )
        })?;
    validate_opened_soracloud_artifact_after_read(&file, cache_path, &fingerprint, observed_bytes)?;
    verify_hydrated_artifact_hash(cache_path, expected_hash, actual_hash)?;
    file.rewind().map_err(|error| {
        SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Unavailable,
            format!(
                "rewind verified Soracloud artifact cache {}: {error}",
                cache_path.display()
            ),
        )
    })?;
    Ok((file, fingerprint))
}

#[derive(Default)]
struct SoracloudPreparedRuntimeCounters {
    metadata_validations: AtomicU64,
    artifact_reads: AtomicU64,
    artifact_hashes: AtomicU64,
    contract_preparations: AtomicU64,
    runtime_allocations: AtomicU64,
    prepared_loads: AtomicU64,
    template_builds: AtomicU64,
    runtime_reuses: AtomicU64,
    dirty_resets: AtomicU64,
    runtime_returns: AtomicU64,
    invalidations: AtomicU64,
    evictions: AtomicU64,
}

impl SoracloudPreparedRuntimeCounters {
    fn increment(counter: &AtomicU64) {
        let _ = counter.fetch_update(AtomicOrdering::Relaxed, AtomicOrdering::Relaxed, |value| {
            Some(value.saturating_add(1))
        });
    }
}

struct PooledSoracloudIvm {
    vm: IVM,
    previously_used: bool,
}

struct SoracloudPreparedContractEntry {
    cache_path: PathBuf,
    fingerprint: SoracloudArtifactFileFingerprint,
    prepared: PreparedContract,
    template: Arc<RuntimeTemplate>,
    idle_runtimes: Vec<PooledSoracloudIvm>,
    artifact_bytes: u64,
    generation: u64,
    last_used: u64,
}

#[derive(Clone)]
struct CachedSoracloudPreparedContract {
    key: Hash,
    generation: u64,
    prepared: PreparedContract,
    template: Arc<RuntimeTemplate>,
}

impl CachedSoracloudPreparedContract {
    fn entrypoint_pc(&self, name: &str) -> Option<u64> {
        self.prepared.entrypoint_pc(name)
    }
}

#[derive(Default)]
struct SoracloudPreparedRuntimeCacheState {
    entries: BTreeMap<Hash, SoracloudPreparedContractEntry>,
    retained_artifact_bytes: u64,
    idle_runtimes: usize,
    clock: u64,
    next_generation: u64,
}

impl SoracloudPreparedRuntimeCacheState {
    fn next_tick(&mut self) -> u64 {
        self.clock = self.clock.saturating_add(1);
        self.clock
    }

    fn next_generation(&mut self) -> u64 {
        self.next_generation = self.next_generation.saturating_add(1);
        self.next_generation
    }

    fn remove_entry(&mut self, key: &Hash) -> bool {
        let Some(entry) = self.entries.remove(key) else {
            return false;
        };
        self.retained_artifact_bytes = self
            .retained_artifact_bytes
            .saturating_sub(entry.artifact_bytes);
        self.idle_runtimes = self.idle_runtimes.saturating_sub(entry.idle_runtimes.len());
        true
    }

    fn least_recently_used_entry(&self, excluding: Option<Hash>) -> Option<Hash> {
        self.entries
            .iter()
            .filter(|(key, _)| excluding.as_ref().is_none_or(|excluded| *key != excluded))
            .min_by_key(|(_, entry)| entry.last_used)
            .map(|(key, _)| *key)
    }

    fn least_recently_used_idle_runtime_entry(&self) -> Option<Hash> {
        self.entries
            .iter()
            .filter(|(_, entry)| !entry.idle_runtimes.is_empty())
            .min_by_key(|(_, entry)| entry.last_used)
            .map(|(key, _)| *key)
    }
}

struct SoracloudPreparedRuntimeCache {
    state: Mutex<SoracloudPreparedRuntimeCacheState>,
    max_prepared_artifact_bytes: u64,
    max_idle_runtimes: usize,
    counters: SoracloudPreparedRuntimeCounters,
}

impl SoracloudPreparedRuntimeCache {
    fn new(max_prepared_artifact_bytes: u64, max_idle_runtimes: NonZeroUsize) -> Self {
        Self {
            state: Mutex::new(SoracloudPreparedRuntimeCacheState::default()),
            max_prepared_artifact_bytes,
            max_idle_runtimes: max_idle_runtimes.get(),
            counters: SoracloudPreparedRuntimeCounters::default(),
        }
    }

    fn from_config(config: &SoracloudRuntimeManagerConfig) -> Self {
        Self::new(
            config.cache_budgets.bundle_bytes.get(),
            config.hydration_concurrency,
        )
    }

    fn invalidate(&self, key: Hash) {
        if self.state.lock().remove_entry(&key) {
            SoracloudPreparedRuntimeCounters::increment(&self.counters.invalidations);
        }
    }

    fn enforce_idle_runtime_limit(&self, state: &mut SoracloudPreparedRuntimeCacheState) {
        while state.idle_runtimes > self.max_idle_runtimes {
            let Some(key) = state.least_recently_used_idle_runtime_entry() else {
                break;
            };
            let Some(entry) = state.entries.get_mut(&key) else {
                break;
            };
            if entry.idle_runtimes.pop().is_some() {
                state.idle_runtimes = state.idle_runtimes.saturating_sub(1);
                SoracloudPreparedRuntimeCounters::increment(&self.counters.evictions);
            }
        }
    }

    fn cached_handle(
        key: Hash,
        entry: &SoracloudPreparedContractEntry,
    ) -> CachedSoracloudPreparedContract {
        CachedSoracloudPreparedContract {
            key,
            generation: entry.generation,
            prepared: entry.prepared.clone(),
            template: Arc::clone(&entry.template),
        }
    }

    fn prepare(
        &self,
        cache_path: &Path,
        expected_hash: Hash,
    ) -> Result<CachedSoracloudPreparedContract, SoracloudRuntimeExecutionError> {
        SoracloudPreparedRuntimeCounters::increment(&self.counters.metadata_validations);
        let (file, fingerprint) = match open_soracloud_artifact_for_validation(cache_path) {
            Ok(opened) => opened,
            Err(error) => {
                self.invalidate(expected_hash);
                return Err(error);
            }
        };
        if fingerprint.bytes > self.max_prepared_artifact_bytes {
            self.invalidate(expected_hash);
            return Err(SoracloudRuntimeExecutionError::new(
                SoracloudRuntimeExecutionErrorKind::Internal,
                format!(
                    "hydrated Soracloud artifact cache {} requires {} bytes, exceeding the configured {}-byte prepared-contract budget",
                    cache_path.display(),
                    fingerprint.bytes,
                    self.max_prepared_artifact_bytes
                ),
            ));
        }

        {
            let mut state = self.state.lock();
            let is_hit = state.entries.get(&expected_hash).is_some_and(|entry| {
                entry.cache_path == cache_path && entry.fingerprint == fingerprint
            });
            if is_hit {
                let tick = state.next_tick();
                let entry = state
                    .entries
                    .get_mut(&expected_hash)
                    .expect("matching prepared entry must exist");
                entry.last_used = tick;
                return Ok(Self::cached_handle(expected_hash, entry));
            }
            if state.remove_entry(&expected_hash) {
                SoracloudPreparedRuntimeCounters::increment(&self.counters.invalidations);
            }
        }

        SoracloudPreparedRuntimeCounters::increment(&self.counters.artifact_reads);
        let artifact = read_opened_soracloud_artifact_bounded(
            file,
            cache_path,
            &fingerprint,
            self.max_prepared_artifact_bytes,
        )?;

        SoracloudPreparedRuntimeCounters::increment(&self.counters.artifact_hashes);
        let actual_hash = Hash::new(&artifact);
        verify_hydrated_artifact_hash(cache_path, expected_hash, actual_hash)?;
        let artifact_bytes = fingerprint.bytes;

        let prepared =
            prepare_contract(Arc::<[u8]>::from(artifact.into_boxed_slice())).map_err(|error| {
                SoracloudRuntimeExecutionError::new(
                    SoracloudRuntimeExecutionErrorKind::Internal,
                    format!(
                        "verify and prepare Soracloud contract artifact {}: {error}",
                        cache_path.display()
                    ),
                )
            })?;
        SoracloudPreparedRuntimeCounters::increment(&self.counters.contract_preparations);

        let mut vm = IVM::new(u64::MAX);
        SoracloudPreparedRuntimeCounters::increment(&self.counters.runtime_allocations);
        vm.load_prepared(&prepared).map_err(|error| {
            SoracloudRuntimeExecutionError::new(
                SoracloudRuntimeExecutionErrorKind::Internal,
                format!(
                    "load prepared Soracloud contract artifact {}: {}",
                    cache_path.display(),
                    vm_error_label(&error)
                ),
            )
        })?;
        SoracloudPreparedRuntimeCounters::increment(&self.counters.prepared_loads);
        let template = Arc::new(vm.runtime_template());
        SoracloudPreparedRuntimeCounters::increment(&self.counters.template_builds);

        // The descriptor used for the read must still name the file that was
        // hashed. A replacement between read and insertion is invalidated and
        // retried by the caller on its next request.
        SoracloudPreparedRuntimeCounters::increment(&self.counters.metadata_validations);
        let (_, current_fingerprint) = open_soracloud_artifact_for_validation(cache_path)?;
        if current_fingerprint != fingerprint {
            return Err(SoracloudRuntimeExecutionError::new(
                SoracloudRuntimeExecutionErrorKind::Unavailable,
                format!(
                    "hydrated Soracloud artifact cache {} changed while it was being prepared",
                    cache_path.display()
                ),
            ));
        }

        let mut state = self.state.lock();
        if state.remove_entry(&expected_hash) {
            SoracloudPreparedRuntimeCounters::increment(&self.counters.invalidations);
        }
        while state.retained_artifact_bytes.saturating_add(artifact_bytes)
            > self.max_prepared_artifact_bytes
        {
            let Some(evicted) = state.least_recently_used_entry(Some(expected_hash)) else {
                break;
            };
            if state.remove_entry(&evicted) {
                SoracloudPreparedRuntimeCounters::increment(&self.counters.evictions);
            }
        }
        let generation = state.next_generation();
        let last_used = state.next_tick();
        state.retained_artifact_bytes =
            state.retained_artifact_bytes.saturating_add(artifact_bytes);
        state.idle_runtimes = state.idle_runtimes.saturating_add(1);
        state.entries.insert(
            expected_hash,
            SoracloudPreparedContractEntry {
                cache_path: cache_path.to_path_buf(),
                fingerprint,
                prepared: prepared.clone(),
                template: Arc::clone(&template),
                idle_runtimes: vec![PooledSoracloudIvm {
                    vm,
                    previously_used: false,
                }],
                artifact_bytes,
                generation,
                last_used,
            },
        );
        self.enforce_idle_runtime_limit(&mut state);
        let entry = state
            .entries
            .get(&expected_hash)
            .expect("new prepared entry must remain within its own byte budget");
        Ok(Self::cached_handle(expected_hash, entry))
    }

    fn checkout<'cache>(
        &'cache self,
        prepared: &CachedSoracloudPreparedContract,
    ) -> Result<SoracloudIvmRuntimeLease<'cache>, SoracloudRuntimeExecutionError> {
        let pooled = {
            let mut state = self.state.lock();
            let tick = state.next_tick();
            let pooled = state
                .entries
                .get_mut(&prepared.key)
                .filter(|entry| entry.generation == prepared.generation)
                .and_then(|entry| {
                    entry.last_used = tick;
                    entry.idle_runtimes.pop()
                });
            if pooled.is_some() {
                state.idle_runtimes = state.idle_runtimes.saturating_sub(1);
            }
            pooled
        };

        let vm = if let Some(pooled) = pooled {
            if pooled.previously_used {
                SoracloudPreparedRuntimeCounters::increment(&self.counters.runtime_reuses);
            }
            pooled.vm
        } else {
            let mut vm = IVM::new(u64::MAX);
            SoracloudPreparedRuntimeCounters::increment(&self.counters.runtime_allocations);
            vm.load_prepared(&prepared.prepared).map_err(|error| {
                SoracloudRuntimeExecutionError::new(
                    SoracloudRuntimeExecutionErrorKind::Internal,
                    format!(
                        "load cached prepared Soracloud contract: {}",
                        vm_error_label(&error)
                    ),
                )
            })?;
            SoracloudPreparedRuntimeCounters::increment(&self.counters.prepared_loads);
            vm
        };

        Ok(SoracloudIvmRuntimeLease {
            cache: self,
            key: prepared.key,
            generation: prepared.generation,
            template: Arc::clone(&prepared.template),
            vm: Some(vm),
        })
    }

    fn return_runtime(&self, key: Hash, generation: u64, vm: IVM) {
        let mut state = self.state.lock();
        let tick = state.next_tick();
        let Some(entry) = state
            .entries
            .get_mut(&key)
            .filter(|entry| entry.generation == generation)
        else {
            SoracloudPreparedRuntimeCounters::increment(&self.counters.evictions);
            return;
        };
        entry.last_used = tick;
        entry.idle_runtimes.push(PooledSoracloudIvm {
            vm,
            previously_used: true,
        });
        state.idle_runtimes = state.idle_runtimes.saturating_add(1);
        SoracloudPreparedRuntimeCounters::increment(&self.counters.runtime_returns);
        self.enforce_idle_runtime_limit(&mut state);
    }

    #[cfg(test)]
    fn stats(&self) -> SoracloudPreparedRuntimeStats {
        let state = self.state.lock();
        SoracloudPreparedRuntimeStats {
            metadata_validations: self
                .counters
                .metadata_validations
                .load(AtomicOrdering::Relaxed),
            artifact_reads: self.counters.artifact_reads.load(AtomicOrdering::Relaxed),
            artifact_hashes: self.counters.artifact_hashes.load(AtomicOrdering::Relaxed),
            contract_preparations: self
                .counters
                .contract_preparations
                .load(AtomicOrdering::Relaxed),
            runtime_allocations: self
                .counters
                .runtime_allocations
                .load(AtomicOrdering::Relaxed),
            prepared_loads: self.counters.prepared_loads.load(AtomicOrdering::Relaxed),
            template_builds: self.counters.template_builds.load(AtomicOrdering::Relaxed),
            runtime_reuses: self.counters.runtime_reuses.load(AtomicOrdering::Relaxed),
            dirty_resets: self.counters.dirty_resets.load(AtomicOrdering::Relaxed),
            runtime_returns: self.counters.runtime_returns.load(AtomicOrdering::Relaxed),
            invalidations: self.counters.invalidations.load(AtomicOrdering::Relaxed),
            evictions: self.counters.evictions.load(AtomicOrdering::Relaxed),
            prepared_entries: state.entries.len(),
            retained_artifact_bytes: state.retained_artifact_bytes,
            idle_runtimes: state.idle_runtimes,
        }
    }
}

struct SoracloudIvmRuntimeLease<'cache> {
    cache: &'cache SoracloudPreparedRuntimeCache,
    key: Hash,
    generation: u64,
    template: Arc<RuntimeTemplate>,
    vm: Option<IVM>,
}

impl Deref for SoracloudIvmRuntimeLease<'_> {
    type Target = IVM;

    fn deref(&self) -> &Self::Target {
        self.vm.as_ref().expect("runtime lease must own an IVM")
    }
}

impl DerefMut for SoracloudIvmRuntimeLease<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.vm.as_mut().expect("runtime lease must own an IVM")
    }
}

impl Drop for SoracloudIvmRuntimeLease<'_> {
    fn drop(&mut self) {
        let Some(mut vm) = self.vm.take() else {
            return;
        };
        if vm.reset_from_runtime_template(&self.template).is_err() {
            return;
        }
        SoracloudPreparedRuntimeCounters::increment(&self.cache.counters.dirty_resets);
        self.cache.return_runtime(self.key, self.generation, vm);
    }
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct SoracloudPreparedRuntimeStats {
    metadata_validations: u64,
    artifact_reads: u64,
    artifact_hashes: u64,
    contract_preparations: u64,
    runtime_allocations: u64,
    prepared_loads: u64,
    template_builds: u64,
    runtime_reuses: u64,
    dirty_resets: u64,
    runtime_returns: u64,
    invalidations: u64,
    evictions: u64,
    prepared_entries: usize,
    retained_artifact_bytes: u64,
    idle_runtimes: usize,
}

/// Executable handle to the embedded Soracloud runtime manager.
#[derive(Clone)]
pub struct SoracloudRuntimeManagerHandle {
    snapshot: Arc<RwLock<SoracloudRuntimeSnapshot>>,
    config: Arc<SoracloudRuntimeManagerConfig>,
    state_dir: Arc<PathBuf>,
    state: Arc<State>,
    hf_local_workers: SharedHfLocalRunnerWorkers,
    host_violation_reporter: Arc<SoracloudModelHostViolationReporter>,
    mutation_sink: Option<Arc<dyn SoracloudRuntimeMutationSink>>,
    hf_inference_credential_provider:
        Option<Arc<dyn crate::soracloud_hf_credential::SoracloudHfInferenceCredentialProviderV1>>,
    generated_hf_reconcile_attempts_ms: Arc<Mutex<BTreeMap<Hash, u64>>>,
    ivm_runtime_cache: Arc<SoracloudPreparedRuntimeCache>,
}

struct ResolvedGeneratedHfRequestPlacement {
    source_id: String,
    placement: SoraHfPlacementRecordV1,
}

fn hf_assignment_violation_kind(
    status: SoraHfPlacementHostStatusV1,
    unavailable_is_miss: bool,
) -> Option<SoraModelHostViolationKindV1> {
    match status {
        SoraHfPlacementHostStatusV1::Warm => {
            Some(SoraModelHostViolationKindV1::AssignedHeartbeatMiss)
        }
        SoraHfPlacementHostStatusV1::Warming => Some(SoraModelHostViolationKindV1::WarmupNoShow),
        SoraHfPlacementHostStatusV1::Unavailable => {
            unavailable_is_miss.then_some(SoraModelHostViolationKindV1::AssignedHeartbeatMiss)
        }
        SoraHfPlacementHostStatusV1::Retired => None,
    }
}

impl SoracloudRuntimeManagerHandle {
    /// Return the latest materialization snapshot.
    #[must_use]
    pub fn snapshot(&self) -> SoracloudRuntimeSnapshot {
        self.snapshot.read().clone()
    }

    /// Return the runtime-manager state directory.
    #[must_use]
    pub fn state_dir(&self) -> PathBuf {
        self.state_dir.as_ref().clone()
    }

    #[cfg(test)]
    fn ivm_runtime_cache_stats(&self) -> SoracloudPreparedRuntimeStats {
        self.ivm_runtime_cache.stats()
    }

    fn resolve_generated_hf_request_placement(
        &self,
        view: &StateView<'_>,
        request: &SoracloudLocalReadRequest,
    ) -> Option<ResolvedGeneratedHfRequestPlacement> {
        let bundle = view.world().soracloud_service_revisions().get(&(
            request.service_name.clone(),
            request.service_version.clone(),
        ))?;
        let binding = soracloud_hf_generated_source_binding(bundle)?;
        let placement = resolve_active_hf_placement_for_service(
            view,
            request.service_name.as_str(),
            &binding.source_id,
        )
        .ok()
        .flatten()?;
        Some(ResolvedGeneratedHfRequestPlacement {
            source_id: binding.source_id,
            placement,
        })
    }

    fn report_generated_hf_proxy_failure(
        &self,
        request: &SoracloudLocalReadRequest,
        target_peer_id: &str,
        error: &SoracloudRuntimeExecutionError,
    ) {
        if request.handler_name != "infer"
            || error.kind == SoracloudRuntimeExecutionErrorKind::InvalidRequest
        {
            return;
        }
        let view = self.state.view();
        let Some(resolved) = self.resolve_generated_hf_request_placement(&view, request) else {
            return;
        };
        let Some(primary_assignment) =
            resolved.placement.assigned_hosts.iter().find(|assignment| {
                assignment.role == SoraHfPlacementHostRoleV1::Primary
                    && assignment.status == SoraHfPlacementHostStatusV1::Warm
                    && assignment.peer_id == target_peer_id
            })
        else {
            return;
        };
        self.host_violation_reporter.report(
            &view,
            &primary_assignment.validator_account_id,
            SoraModelHostViolationKindV1::AssignedHeartbeatMiss,
            Some(resolved.placement.placement_id),
            Some(format!(
                "proxied HF inference for service `{}` targeting primary peer `{target_peer_id}` failed: {}",
                request.service_name, error.message
            )),
        );
    }

    fn report_generated_hf_local_proxy_failure(
        &self,
        request: &SoracloudLocalReadRequest,
        error: &SoracloudRuntimeExecutionError,
    ) {
        if request.handler_name != "infer"
            || error.kind == SoracloudRuntimeExecutionErrorKind::InvalidRequest
        {
            return;
        }
        let view = self.state.view();
        let Some(resolved) = self.resolve_generated_hf_request_placement(&view, request) else {
            return;
        };
        let Some(local_assignment) = resolved
            .placement
            .assigned_hosts
            .iter()
            .find(|assignment| hf_assignment_matches_local_host(&self.config, assignment))
        else {
            return;
        };
        let Some(kind) = hf_assignment_violation_kind(local_assignment.status, false) else {
            return;
        };
        self.host_violation_reporter.report(
            &view,
            &local_assignment.validator_account_id,
            kind,
            Some(resolved.placement.placement_id),
            Some(format!(
                "local assigned {} peer `{}` failed to forward generated-HF proxy traffic for service `{}` before reaching the authoritative primary: {}",
                match local_assignment.role {
                    SoraHfPlacementHostRoleV1::Primary => "primary",
                    SoraHfPlacementHostRoleV1::Replica => "replica",
                },
                local_assignment.peer_id,
                request.service_name,
                error.message
            )),
        );
    }

    fn report_local_generated_hf_authority_failure(
        &self,
        view: &StateView<'_>,
        placement: &SoraHfPlacementRecordV1,
        request: &SoracloudLocalReadRequest,
        error: &SoracloudRuntimeExecutionError,
    ) -> bool {
        let Some(local_assignment) = placement
            .assigned_hosts
            .iter()
            .find(|assignment| hf_assignment_matches_local_host(&self.config, assignment))
        else {
            return false;
        };
        if local_assignment.role != SoraHfPlacementHostRoleV1::Primary {
            return false;
        }

        let Some(kind) = hf_assignment_violation_kind(local_assignment.status, false) else {
            return false;
        };
        self.host_violation_reporter.report(
            view,
            &local_assignment.validator_account_id,
            kind,
            Some(placement.placement_id),
            Some(format!(
                "local authoritative primary peer `{}` rejected generated-HF proxy execution for service `{}`: {}",
                local_assignment.peer_id, request.service_name, error.message
            )),
        );
        true
    }

    fn request_generated_hf_reconcile(
        &self,
        request: &SoracloudLocalReadRequest,
        error: &SoracloudRuntimeExecutionError,
    ) {
        if request.handler_name != "infer"
            || error.kind != SoracloudRuntimeExecutionErrorKind::Unavailable
        {
            return;
        }
        let Some(mutation_sink) = self.mutation_sink.as_ref() else {
            return;
        };
        let view = self.state.view();
        let Some(resolved) = self.resolve_generated_hf_request_placement(&view, request) else {
            return;
        };
        if self.report_local_generated_hf_authority_failure(
            &view,
            &resolved.placement,
            request,
            error,
        ) {
            return;
        }
        let has_warm_primary =
            iroha_core::soracloud_runtime::resolve_generated_hf_primary_assignment(
                view.world(),
                request.service_name.as_str(),
                &resolved.source_id,
            )
            .ok()
            .flatten()
            .is_some();
        let local_assignment_present = resolved
            .placement
            .assigned_hosts
            .iter()
            .any(|assignment| hf_assignment_matches_local_host(&self.config, assignment));
        if has_warm_primary && !local_assignment_present {
            return;
        }
        if !self.generated_hf_reconcile_attempt_allowed(resolved.placement.placement_id) {
            return;
        }
        if let Err(submit_error) = mutation_sink.submit_instruction(
            InstructionBox::from(isi::soracloud::ReconcileSoracloudModelHosts),
            "/internal/soracloud/runtime/model-host-reconcile-hint",
        ) {
            iroha_logger::warn!(
                ?submit_error,
                placement_id = %resolved.placement.placement_id,
                service_name = %request.service_name,
                service_version = %request.service_version,
                "failed to enqueue Soracloud model-host reconcile after generated-HF routing failure"
            );
        }
    }

    fn request_generated_hf_proxy_responder_reconcile(
        &self,
        request: &SoracloudLocalReadRequest,
        responder_peer_id: &str,
        expected_peer_id: &str,
    ) {
        if request.handler_name != "infer" || responder_peer_id == expected_peer_id {
            return;
        }
        if self.mutation_sink.is_none() {
            return;
        }
        let view = self.state.view();
        let Some(resolved) = self.resolve_generated_hf_request_placement(&view, request) else {
            return;
        };
        let Some(unexpected_assignment) =
            resolved.placement.assigned_hosts.iter().find(|assignment| {
                assignment.peer_id == responder_peer_id
                    && assignment.status != SoraHfPlacementHostStatusV1::Retired
            })
        else {
            return;
        };
        let Some(kind) = hf_assignment_violation_kind(unexpected_assignment.status, true) else {
            return;
        };
        self.host_violation_reporter.report(
            &view,
            &unexpected_assignment.validator_account_id,
            kind,
            Some(resolved.placement.placement_id),
            Some(format!(
                "assigned {} peer `{}` answered a generated-HF proxy response for service `{}` even though authoritative primary peer is `{expected_peer_id}`",
                match unexpected_assignment.role {
                    SoraHfPlacementHostRoleV1::Primary => "primary",
                    SoraHfPlacementHostRoleV1::Replica => "replica",
                },
                responder_peer_id,
                request.service_name,
            )),
        );
    }

    fn generated_hf_reconcile_attempt_allowed(&self, placement_id: Hash) -> bool {
        let now_ms = soracloud_runtime_observed_at_ms();
        let mut attempts = self.generated_hf_reconcile_attempts_ms.lock();
        bounded_cooldown_allows_attempt(
            &mut attempts,
            &placement_id,
            now_ms,
            GENERATED_HF_RECONCILE_REQUEST_COOLDOWN_MS,
            SORACLOUD_COOLDOWN_TRACKER_MAX_ENTRIES,
        )
    }
}

fn uploaded_model_encryption_key_dir(state_dir: &Path) -> PathBuf {
    state_dir.join(SORACLOUD_UPLOADED_MODEL_UPLOAD_KEY_DIR)
}

fn uploaded_model_encryption_key_path(state_dir: &Path) -> PathBuf {
    uploaded_model_encryption_key_dir(state_dir).join(SORACLOUD_UPLOADED_MODEL_UPLOAD_KEY_FILE)
}

fn generate_uploaded_model_encryption_secret_with_rng<R: TryCryptoRng>(
    rng: &mut R,
) -> io::Result<[u8; 32]> {
    let mut secret_bytes = [0_u8; 32];
    rng.try_fill_bytes(&mut secret_bytes).map_err(|error| {
        io::Error::other(format!(
            "uploaded model encryption key OS RNG failed: {error}"
        ))
    })?;
    Ok(X25519StaticSecret::from(secret_bytes).to_bytes())
}

fn load_or_create_uploaded_model_encryption_secret(state_dir: &Path) -> io::Result<[u8; 32]> {
    let key_dir = uploaded_model_encryption_key_dir(state_dir);
    fs::create_dir_all(&key_dir)?;
    let key_path = uploaded_model_encryption_key_path(state_dir);
    match fs::read(&key_path) {
        Ok(bytes) => bytes.try_into().map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "uploaded model encryption key at `{}` must be exactly 32 bytes",
                    key_path.display()
                ),
            )
        }),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let bytes = generate_uploaded_model_encryption_secret_with_rng(&mut OsRng)?;
            fs::write(&key_path, bytes)?;
            Ok(bytes)
        }
        Err(error) => Err(error),
    }
}

fn load_or_create_uploaded_model_encryption_recipient(
    state_dir: &Path,
) -> io::Result<SoracloudUploadedModelEncryptionRecipient> {
    let secret_bytes = load_or_create_uploaded_model_encryption_secret(state_dir)?;
    let secret = X25519StaticSecret::from(secret_bytes);
    let public_key_bytes = X25519PublicKey::from(&secret).to_bytes().to_vec();
    let public_key_fingerprint = Hash::new(public_key_bytes.as_slice());
    Ok(SoracloudUploadedModelEncryptionRecipient {
        schema_version: SORA_UPLOADED_MODEL_ENCRYPTION_RECIPIENT_VERSION_V1,
        key_id: format!(
            "soracloud-upload-x25519:{}",
            hex::encode(&public_key_bytes[..8])
        ),
        key_version: std::num::NonZeroU32::new(SORACLOUD_UPLOADED_MODEL_UPLOAD_KEY_VERSION_V1)
            .expect("non-zero upload key version"),
        kem: SoraUploadedModelKeyEncapsulationV1::X25519HkdfSha256,
        aead: SoraUploadedModelKeyWrapAeadV1::Aes256Gcm,
        public_key_bytes,
        public_key_fingerprint,
    })
}

impl SoracloudRuntimeReadHandle for SoracloudRuntimeManagerHandle {
    fn snapshot(&self) -> SoracloudRuntimeSnapshot {
        SoracloudRuntimeManagerHandle::snapshot(self)
    }

    fn state_dir(&self) -> PathBuf {
        SoracloudRuntimeManagerHandle::state_dir(self)
    }

    fn uploaded_model_encryption_recipient(
        &self,
    ) -> Option<SoracloudUploadedModelEncryptionRecipient> {
        load_or_create_uploaded_model_encryption_recipient(self.state_dir.as_ref().as_path()).ok()
    }

    fn local_peer_id(&self) -> Option<String> {
        self.config.local_peer_id.clone()
    }

    fn local_read_proxy_timeout(&self) -> Duration {
        self.config.hf.request_timeout
    }

    fn report_generated_hf_proxy_failure(
        &self,
        request: &SoracloudLocalReadRequest,
        target_peer_id: &str,
        error: &SoracloudRuntimeExecutionError,
    ) {
        Self::report_generated_hf_proxy_failure(self, request, target_peer_id, error);
    }

    fn report_generated_hf_local_proxy_failure(
        &self,
        request: &SoracloudLocalReadRequest,
        error: &SoracloudRuntimeExecutionError,
    ) {
        Self::report_generated_hf_local_proxy_failure(self, request, error);
    }

    fn request_generated_hf_reconcile(
        &self,
        request: &SoracloudLocalReadRequest,
        error: &SoracloudRuntimeExecutionError,
    ) {
        Self::request_generated_hf_reconcile(self, request, error);
    }

    fn request_generated_hf_proxy_responder_reconcile(
        &self,
        request: &SoracloudLocalReadRequest,
        responder_peer_id: &str,
        expected_peer_id: &str,
    ) {
        Self::request_generated_hf_proxy_responder_reconcile(
            self,
            request,
            responder_peer_id,
            expected_peer_id,
        );
    }
}

impl SoracloudRuntime for SoracloudRuntimeManagerHandle {
    fn execute_local_read(
        &self,
        request: SoracloudLocalReadRequest,
    ) -> Result<SoracloudLocalReadResponse, SoracloudRuntimeExecutionError> {
        let view = self.state.view();
        let snapshot = self.snapshot();
        validate_local_runtime_snapshot(&view, &snapshot, &request)?;
        let context = resolve_local_read_context(&view, &request, &self.config)?;

        match request.handler_class {
            iroha_core::soracloud_runtime::SoracloudLocalReadKind::Asset => {
                execute_asset_local_read(
                    &request,
                    &context,
                    self.state_dir.as_ref(),
                    self.config.cache_budgets.static_asset_bytes.get(),
                )
            }
            iroha_core::soracloud_runtime::SoracloudLocalReadKind::Query => {
                execute_query_local_read(
                    &view,
                    &request,
                    &context,
                    self.state_dir.as_ref(),
                    &self.config.egress,
                    &self.config.hf,
                    self.hf_inference_credential_provider.as_deref(),
                    &self.hf_local_workers,
                    &self.host_violation_reporter,
                    self.ivm_runtime_cache.as_ref(),
                )
            }
        }
    }

    fn execute_ordered_mailbox(
        &self,
        request: SoracloudOrderedMailboxExecutionRequest,
    ) -> Result<SoracloudOrderedMailboxExecutionResult, SoracloudRuntimeExecutionError> {
        if request.handler.is_none() {
            return Ok(deterministic_mailbox_failure_result(
                request,
                "missing_handler",
                SoraServiceHealthStatusV1::Degraded,
            ));
        }
        if let Err(message) = ensure_ivm_runtime(
            request.bundle.service.execution_plane,
            request.bundle.container.runtime,
            request.deployment.service_name.as_ref(),
            &request.deployment.current_service_version,
        ) {
            return Ok(deterministic_mailbox_failure_result_with_message(
                request,
                "invalid_runtime",
                message,
                SoraServiceHealthStatusV1::Degraded,
            ));
        }

        let bundle_cache_path = self
            .state_dir
            .join("artifacts")
            .join(hash_cache_name(request.bundle.container.bundle_hash));
        let prepared = match self
            .ivm_runtime_cache
            .prepare(&bundle_cache_path, request.bundle.container.bundle_hash)
        {
            Ok(prepared) => prepared,
            Err(error) => {
                let failure = if error.kind == SoracloudRuntimeExecutionErrorKind::Unavailable {
                    "bundle_unavailable"
                } else {
                    "invalid_bundle"
                };
                return Ok(deterministic_mailbox_failure_result_with_message(
                    request,
                    failure,
                    error.message,
                    SoraServiceHealthStatusV1::Degraded,
                ));
            }
        };
        let entrypoint_name = request
            .handler
            .as_ref()
            .expect("handler presence checked above")
            .entrypoint
            .clone();
        let Some(entry_pc) = prepared.entrypoint_pc(&entrypoint_name) else {
            return Ok(deterministic_mailbox_failure_result(
                request,
                "missing_entrypoint",
                SoraServiceHealthStatusV1::Degraded,
            ));
        };
        let mut vm = match self.ivm_runtime_cache.checkout(&prepared) {
            Ok(vm) => vm,
            Err(error) => {
                return Ok(deterministic_mailbox_failure_result_with_message(
                    request,
                    "invalid_bundle",
                    error.message,
                    SoraServiceHealthStatusV1::Degraded,
                ));
            }
        };

        let mailbox_payload_tlv =
            match mailbox_payload_tlv_bytes(&request.mailbox_message.payload_bytes) {
                Ok(tlv_bytes) => tlv_bytes,
                Err(error) => {
                    return Ok(deterministic_mailbox_failure_result(
                        request,
                        vm_error_label(&error),
                        SoraServiceHealthStatusV1::Degraded,
                    ));
                }
            };
        let public_inputs = match ordered_mailbox_public_inputs(
            &mailbox_payload_tlv,
            request.execution_sequence,
            request.observed_height,
        ) {
            Ok(public_inputs) => public_inputs,
            Err(error) => {
                return Ok(deterministic_mailbox_failure_result(
                    request,
                    vm_error_label(&error),
                    SoraServiceHealthStatusV1::Degraded,
                ));
            }
        };

        let committed_entries = collect_committed_service_state_entries(
            &self.state.view(),
            request.deployment.service_name.as_ref(),
        );
        let host = SoracloudIvmHost::new(
            request.clone(),
            self.state_dir(),
            self.config.egress.clone(),
            committed_entries,
        )
        .with_public_inputs(public_inputs);
        vm.set_host(host);
        if let Err(error) = vm.set_program_counter(entry_pc) {
            return Ok(deterministic_mailbox_failure_result(
                request,
                vm_error_label(&error),
                SoraServiceHealthStatusV1::Degraded,
            ));
        }
        match vm.alloc_host_tlv(&mailbox_payload_tlv) {
            Ok(ptr) => vm.set_register(10, ptr),
            Err(error) => {
                return Ok(deterministic_mailbox_failure_result(
                    request,
                    vm_error_label(&error),
                    SoraServiceHealthStatusV1::Degraded,
                ));
            }
        };
        vm.set_register(11, request.execution_sequence);
        vm.set_register(12, request.observed_height);
        if let Err(error) = vm.run() {
            return Ok(deterministic_mailbox_failure_result(
                request,
                vm_error_label(&error),
                SoraServiceHealthStatusV1::Degraded,
            ));
        }
        let (response_bytes, content_type) = match decode_ordered_mailbox_vm_output(&vm, &request) {
            Ok(response) => response,
            Err(error) => {
                return Ok(deterministic_mailbox_failure_result_with_message(
                    request,
                    "invalid_response",
                    error.message,
                    SoraServiceHealthStatusV1::Degraded,
                ));
            }
        };
        let Some(host) = vm
            .host_mut_any()
            .and_then(|host| host.downcast_mut::<SoracloudIvmHost>())
        else {
            return Ok(deterministic_mailbox_failure_result(
                request,
                "host_unavailable",
                SoraServiceHealthStatusV1::Degraded,
            ));
        };
        match std::mem::replace(
            host,
            SoracloudIvmHost::new(
                request.clone(),
                self.state_dir(),
                self.config.egress.clone(),
                BTreeMap::new(),
            ),
        )
        .into_execution_result(response_bytes, content_type)
        {
            Ok(result) => Ok(result),
            Err(error) => Ok(deterministic_mailbox_failure_result_with_message(
                request,
                "materialization_failure",
                error.message,
                SoraServiceHealthStatusV1::Degraded,
            )),
        }
    }

    fn execute_apartment(
        &self,
        request: SoracloudApartmentExecutionRequest,
    ) -> Result<SoracloudApartmentExecutionResult, SoracloudRuntimeExecutionError> {
        let view = self.state.view();
        let snapshot = self.snapshot();
        validate_apartment_snapshot(&view, &snapshot, &request)?;
        let Some(record) = view
            .world()
            .soracloud_agent_apartments()
            .get(&request.apartment_name)
        else {
            return Err(SoracloudRuntimeExecutionError::new(
                SoracloudRuntimeExecutionErrorKind::InvalidRequest,
                format!("unknown Soracloud apartment `{}`", request.apartment_name),
            ));
        };
        if record.process_generation != request.process_generation {
            return Err(SoracloudRuntimeExecutionError::new(
                SoracloudRuntimeExecutionErrorKind::Unavailable,
                format!(
                    "apartment `{}` process generation {} does not match committed generation {}",
                    request.apartment_name, request.process_generation, record.process_generation
                ),
            ));
        }

        if let Some(run_id) = parse_apartment_autonomy_run_id(&request.operation).map(str::to_owned)
        {
            return execute_apartment_autonomy_run(self, &view, record, request, &run_id);
        }

        Ok(SoracloudApartmentExecutionResult {
            status: record.status,
            checkpoint_artifact_hash: None,
            journal_artifact_hash: None,
            result_commitment: apartment_result_commitment(
                &request.apartment_name,
                request.process_generation,
                &request.operation,
                request.request_commitment,
                record.status,
            ),
        })
    }
}

#[derive(Clone, Debug)]
struct StagedRuntimeArtifact {
    artifact_path: String,
    bytes: Vec<u8>,
    artifact_hash: Hash,
}

#[derive(Clone, Copy)]
enum SoracloudResponseShape<'a> {
    ReadCommittedState(Option<&'a SoraServiceStateEntryV1>),
    SingleHash,
    HashPair,
    FoundPayload {
        payload_bytes: usize,
    },
    SecretEnvelope(Option<&'a iroha_data_model::soracloud::SecretEnvelopeV1>),
    Egress {
        content_type_bytes: Option<usize>,
        body_bytes: usize,
    },
}

fn exact_norito_encoded_len<T: norito::core::NoritoSerialize + ?Sized>(value: &T) -> Option<usize> {
    norito::core::NoritoSerialize::encoded_len_exact(value)
}

fn norito_len_prefixed_encoded_len(payload_bytes: usize) -> Option<usize> {
    norito::core::len_prefix_len_with_flags(payload_bytes, norito::core::default_encode_flags())
        .checked_add(payload_bytes)
}

fn norito_struct_encoded_len<const N: usize>(field_bytes: [usize; N]) -> Option<usize> {
    field_bytes.into_iter().try_fold(0usize, |total, field| {
        total.checked_add(norito_len_prefixed_encoded_len(field)?)
    })
}

fn norito_option_encoded_len(inner_bytes: Option<usize>) -> Option<usize> {
    match inner_bytes {
        Some(inner_bytes) => 1usize.checked_add(norito_len_prefixed_encoded_len(inner_bytes)?),
        None => Some(1),
    }
}

fn norito_enum_newtype_encoded_len(inner_bytes: usize) -> Option<usize> {
    exact_norito_encoded_len(&0u32)?.checked_add(norito_len_prefixed_encoded_len(inner_bytes)?)
}

fn norito_string_encoded_len(value_bytes: usize) -> Option<usize> {
    norito_len_prefixed_encoded_len(value_bytes)
}

fn norito_byte_vec_encoded_len(value_bytes: usize) -> Option<usize> {
    exact_norito_encoded_len(&0u64)?.checked_add(value_bytes)
}

fn soracloud_state_entry_encoded_len(entry: &SoraServiceStateEntryV1) -> Option<usize> {
    norito_struct_encoded_len([
        exact_norito_encoded_len(&entry.schema_version)?,
        exact_norito_encoded_len(&entry.service_name)?,
        exact_norito_encoded_len(&entry.service_version)?,
        exact_norito_encoded_len(&entry.binding_name)?,
        exact_norito_encoded_len(&entry.state_key)?,
        exact_norito_encoded_len(&entry.encryption)?,
        norito_byte_vec_encoded_len(entry.payload.len())?,
        exact_norito_encoded_len(&entry.payload_bytes)?,
        Hash::LENGTH,
        norito_option_encoded_len(entry.fhe_public_key_digest.map(|_| Hash::LENGTH))?,
        exact_norito_encoded_len(&entry.fhe_residual_multiple_bound)?,
        exact_norito_encoded_len(&entry.fhe_bound_mode)?,
        exact_norito_encoded_len(&entry.last_update_sequence)?,
        Hash::LENGTH,
        exact_norito_encoded_len(&entry.source_action)?,
    ])
}

fn soracloud_secret_envelope_encoded_len(
    envelope: &iroha_data_model::soracloud::SecretEnvelopeV1,
) -> Option<usize> {
    norito_struct_encoded_len([
        exact_norito_encoded_len(&envelope.schema_version)?,
        exact_norito_encoded_len(&envelope.encryption)?,
        exact_norito_encoded_len(&envelope.key_id)?,
        exact_norito_encoded_len(&envelope.key_version)?,
        norito_byte_vec_encoded_len(envelope.nonce.len())?,
        norito_byte_vec_encoded_len(envelope.ciphertext.len())?,
        Hash::LENGTH,
        norito_option_encoded_len(envelope.aad_digest.map(|_| Hash::LENGTH))?,
    ])
}

fn soracloud_response_encoded_len_bound(
    operation: SoracloudHostOperationV1,
    shape: SoracloudResponseShape<'_>,
) -> Option<usize> {
    let response_fields = match shape {
        SoracloudResponseShape::ReadCommittedState(entry) => {
            let entry_bytes = match entry {
                Some(entry) => Some(soracloud_state_entry_encoded_len(entry)?),
                None => None,
            };
            norito_struct_encoded_len([norito_option_encoded_len(entry_bytes)?])?
        }
        SoracloudResponseShape::SingleHash => norito_struct_encoded_len([Hash::LENGTH])?,
        SoracloudResponseShape::HashPair => {
            norito_struct_encoded_len([Hash::LENGTH, Hash::LENGTH])?
        }
        SoracloudResponseShape::FoundPayload { payload_bytes } => norito_struct_encoded_len([
            exact_norito_encoded_len(&false)?,
            norito_byte_vec_encoded_len(payload_bytes)?,
        ])?,
        SoracloudResponseShape::SecretEnvelope(envelope) => {
            let envelope_bytes = match envelope {
                Some(envelope) => Some(soracloud_secret_envelope_encoded_len(envelope)?),
                None => None,
            };
            norito_struct_encoded_len([norito_option_encoded_len(envelope_bytes)?])?
        }
        SoracloudResponseShape::Egress {
            content_type_bytes,
            body_bytes,
        } => {
            let content_type_bytes = match content_type_bytes {
                Some(content_type_bytes) => Some(norito_string_encoded_len(content_type_bytes)?),
                None => None,
            };
            norito_struct_encoded_len([
                exact_norito_encoded_len(&0u16)?,
                norito_option_encoded_len(content_type_bytes)?,
                norito_byte_vec_encoded_len(body_bytes)?,
                Hash::LENGTH,
            ])?
        }
    };
    let response_payload = norito_enum_newtype_encoded_len(response_fields)?;
    norito_struct_encoded_len([
        exact_norito_encoded_len(&SORACLOUD_HOST_RESPONSE_VERSION_V1)?,
        exact_norito_encoded_len(&operation)?,
        response_payload,
    ])
}

struct SoracloudIvmHost {
    request: SoracloudOrderedMailboxExecutionRequest,
    state_dir: PathBuf,
    egress: iroha_config::parameters::actual::SoracloudRuntimeEgress,
    core_host: CoreHost,
    public_inputs: BTreeMap<Name, Vec<u8>>,
    committed_entries: BTreeMap<(String, String), SoraServiceStateEntryV1>,
    binding_totals: BTreeMap<String, u64>,
    observed_local_read_bindings:
        BTreeMap<(String, String), iroha_core::soracloud_runtime::SoracloudLocalReadBinding>,
    staged_state_mutations: Vec<iroha_core::soracloud_runtime::SoracloudDeterministicStateMutation>,
    staged_outbound_mailbox_messages: Vec<SoraServiceMailboxMessageV1>,
    staged_journal: Option<StagedRuntimeArtifact>,
    staged_checkpoint: Option<StagedRuntimeArtifact>,
    egress_requests: u32,
    egress_bytes: u64,
    #[cfg(test)]
    metering_queries: AtomicU64,
    #[cfg(test)]
    metering_allocations: AtomicU64,
}

impl SoracloudIvmHost {
    fn ensure_syscall_available(number: u32) -> Result<(), VMError> {
        if ivm_syscalls::is_axt_syscall(number) {
            return Err(VMError::UnknownSyscall(number));
        }
        Ok(())
    }

    fn new(
        request: SoracloudOrderedMailboxExecutionRequest,
        state_dir: PathBuf,
        egress: iroha_config::parameters::actual::SoracloudRuntimeEgress,
        committed_entries: BTreeMap<(String, String), SoraServiceStateEntryV1>,
    ) -> Self {
        let mut binding_totals = BTreeMap::new();
        for entry in committed_entries.values() {
            let total = binding_totals
                .entry(entry.binding_name.to_string())
                .or_insert(0u64);
            *total = total.saturating_add(entry.payload_bytes.get());
        }
        Self {
            request,
            state_dir,
            egress,
            core_host: CoreHost::new(),
            public_inputs: BTreeMap::new(),
            committed_entries,
            binding_totals,
            observed_local_read_bindings: BTreeMap::new(),
            staged_state_mutations: Vec::new(),
            staged_outbound_mailbox_messages: Vec::new(),
            staged_journal: None,
            staged_checkpoint: None,
            egress_requests: 0,
            egress_bytes: 0,
            #[cfg(test)]
            metering_queries: AtomicU64::new(0),
            #[cfg(test)]
            metering_allocations: AtomicU64::new(0),
        }
    }

    fn with_public_inputs(mut self, public_inputs: BTreeMap<Name, Vec<u8>>) -> Self {
        self.public_inputs = public_inputs;
        self
    }

    fn handler_class(&self) -> SoraServiceHandlerClassV1 {
        self.request
            .handler
            .as_ref()
            .map(|handler| handler.class)
            .unwrap_or(SoraServiceHandlerClassV1::Update)
    }

    fn service_name(&self) -> &Name {
        &self.request.deployment.service_name
    }

    fn service_version(&self) -> &str {
        &self.request.deployment.current_service_version
    }

    fn require_private_runtime(&self, syscall: u32) -> Result<(), VMError> {
        if self.handler_class() == SoraServiceHandlerClassV1::PrivateUpdate {
            Ok(())
        } else {
            Err(VMError::metered_not_implemented(
                ivm::gas::G_SORACLOUD,
                syscall,
            ))
        }
    }

    fn require_mutating_runtime(&self, _syscall: u32) -> Result<(), VMError> {
        match self.handler_class() {
            SoraServiceHandlerClassV1::Update | SoraServiceHandlerClassV1::PrivateUpdate => Ok(()),
            _ => Err(VMError::metered(
                ivm::gas::G_SORACLOUD,
                VMError::PermissionDenied,
            )),
        }
    }

    fn record_metering_query(&self) {
        #[cfg(test)]
        SoracloudPreparedRuntimeCounters::increment(&self.metering_queries);
    }

    fn record_metering_allocation(&self) {
        #[cfg(test)]
        SoracloudPreparedRuntimeCounters::increment(&self.metering_allocations);
    }

    #[cfg(test)]
    fn metering_query_count(&self) -> u64 {
        self.metering_queries.load(AtomicOrdering::Relaxed)
    }

    #[cfg(test)]
    fn metering_allocation_count(&self) -> u64 {
        self.metering_allocations.load(AtomicOrdering::Relaxed)
    }

    fn egress_response_body_bound(&self, requested_bytes: u64) -> usize {
        let remaining_budget = self
            .egress
            .max_bytes_per_minute
            .map(|value| value.get())
            .unwrap_or(u64::MAX)
            .saturating_sub(self.egress_bytes);
        usize::try_from(
            remaining_budget
                .min(requested_bytes)
                .min(Memory::HEAP_MAX_SIZE),
        )
        .unwrap_or(SORACLOUD_HOST_VARIABLE_RESPONSE_MAX_BYTES)
    }

    fn quoted_request_payload_len(vm: &IVM, expected: PointerType) -> Result<usize, VMError> {
        let (actual, request_bytes) = ivm::host::quote_any_tlv_at(vm, vm.register(10))
            .map_err(|error| VMError::metered(ivm::gas::G_SORACLOUD, error))?;
        let request_gas = ivm::gas::syscall_byte_gas(ivm::gas::G_SORACLOUD, request_bytes, 0);
        if actual != expected {
            return Err(VMError::metered(
                request_gas,
                VMError::AbiTypeNotAllowed {
                    abi: vm.abi_version(),
                    type_id: actual as u16,
                },
            ));
        }
        Ok(request_bytes)
    }

    fn fixed_response_len(number: u32) -> Option<usize> {
        let (operation, shape) = match number {
            SYSCALL_SORACLOUD_EMIT_STATE_MUTATION => (
                SoracloudHostOperationV1::EmitStateMutation,
                SoracloudResponseShape::SingleHash,
            ),
            SYSCALL_SORACLOUD_EMIT_MAILBOX_MESSAGE => (
                SoracloudHostOperationV1::EmitMailboxMessage,
                SoracloudResponseShape::HashPair,
            ),
            SYSCALL_SORACLOUD_APPEND_JOURNAL => (
                SoracloudHostOperationV1::AppendJournal,
                SoracloudResponseShape::SingleHash,
            ),
            SYSCALL_SORACLOUD_PUBLISH_CHECKPOINT => (
                SoracloudHostOperationV1::PublishCheckpoint,
                SoracloudResponseShape::SingleHash,
            ),
            _ => return None,
        };
        soracloud_response_encoded_len_bound(operation, shape)
    }

    fn state_dependent_gas_quote(vm: &IVM, request_bytes: usize) -> Result<u64, VMError> {
        let minimum = ivm::gas::syscall_byte_gas(ivm::gas::G_SORACLOUD, request_bytes, 0);
        let available = ivm::host::reserve_available_syscall_gas(vm)?;
        if available < minimum {
            return Err(VMError::metered(available, VMError::OutOfGas));
        }
        Ok(available)
    }

    fn metered_request_error(request_bytes: usize, error: VMError) -> VMError {
        VMError::metered(
            ivm::gas::syscall_byte_gas(ivm::gas::G_SORACLOUD, request_bytes, 0),
            error,
        )
    }

    fn invalid_request_payload(request_bytes: usize) -> VMError {
        Self::metered_request_error(request_bytes, VMError::NoritoInvalid)
    }

    fn preflight_response_shape(
        vm: &IVM,
        request_bytes: usize,
        operation: SoracloudHostOperationV1,
        shape: SoracloudResponseShape<'_>,
    ) -> Result<(), VMError> {
        let request_gas = ivm::gas::syscall_byte_gas(ivm::gas::G_SORACLOUD, request_bytes, 0);
        let response_bytes = soracloud_response_encoded_len_bound(operation, shape)
            .ok_or_else(|| VMError::metered(request_gas, VMError::NoritoInvalid))?;
        let gas = ivm::gas::syscall_byte_gas(ivm::gas::G_SORACLOUD, request_bytes, response_bytes);
        ivm::host::preflight_reserved_syscall_gas(vm, gas)
    }

    fn read_request_payload(
        &self,
        vm: &IVM,
        expected_operation: SoracloudHostOperationV1,
        syscall: u32,
    ) -> Result<(SoracloudHostRequestPayloadV1, usize), VMError> {
        let tlv = vm
            .validate_tlv(vm.register(10))
            .map_err(|err| VMError::metered(ivm::gas::G_SORACLOUD, err))?;
        let request_bytes = tlv.payload.len();
        let request_gas = ivm::gas::syscall_byte_gas(ivm::gas::G_SORACLOUD, request_bytes, 0);
        if tlv.type_id != PointerType::SoracloudRequest {
            return Err(VMError::metered(
                request_gas,
                VMError::AbiTypeNotAllowed {
                    abi: vm.abi_version(),
                    type_id: tlv.type_id_raw(),
                },
            ));
        }
        let envelope = norito::decode_from_bytes::<SoracloudHostRequestEnvelopeV1>(tlv.payload)
            .map_err(|_| VMError::metered(request_gas, VMError::NoritoInvalid))?;
        envelope
            .validate()
            .map_err(|_| VMError::metered(request_gas, VMError::NoritoInvalid))?;
        if envelope.operation != expected_operation {
            return Err(VMError::metered_not_implemented(request_gas, syscall));
        }
        Ok((envelope.payload, request_bytes))
    }

    fn write_response(
        &self,
        vm: &mut IVM,
        operation: SoracloudHostOperationV1,
        payload: SoracloudHostResponsePayloadV1,
        request_bytes: usize,
    ) -> Result<u64, VMError> {
        let envelope = SoracloudHostResponseEnvelopeV1 {
            schema_version: SORACLOUD_HOST_RESPONSE_VERSION_V1,
            operation,
            payload,
        };
        let request_gas = ivm::gas::syscall_byte_gas(ivm::gas::G_SORACLOUD, request_bytes, 0);
        envelope
            .validate()
            .map_err(|_| VMError::metered(request_gas, VMError::NoritoInvalid))?;
        let payload_bytes = norito::to_bytes(&envelope)
            .map_err(|_| VMError::metered(request_gas, VMError::NoritoInvalid))?;
        let gas =
            ivm::gas::syscall_byte_gas(ivm::gas::G_SORACLOUD, request_bytes, payload_bytes.len());
        ivm::host::preflight_reserved_syscall_gas(vm, gas)?;
        let tlv = make_pointer_tlv(PointerType::SoracloudResponse, &payload_bytes);
        self.record_metering_allocation();
        let ptr = vm
            .alloc_host_tlv(&tlv)
            .map_err(|err| VMError::metered(gas, err))?;
        vm.set_register(10, ptr);
        Ok(gas)
    }

    fn binding(&self, binding_name: &Name) -> Result<&SoraStateBindingV1, VMError> {
        self.request
            .bundle
            .service
            .state_bindings
            .iter()
            .find(|binding| binding.binding_name == *binding_name)
            .ok_or(VMError::PermissionDenied)
    }

    fn state_entry_key(binding_name: &Name, state_key: &str) -> (String, String) {
        (binding_name.to_string(), state_key.to_owned())
    }

    fn current_entry_size(&self, binding_name: &Name, state_key: &str) -> u64 {
        let key = Self::state_entry_key(binding_name, state_key);
        self.committed_entries
            .get(&key)
            .map(|entry| entry.payload_bytes.get())
            .unwrap_or(0)
    }

    fn stage_state_mutation(
        &mut self,
        request: SoracloudEmitStateMutationRequestV1,
    ) -> Result<SoracloudEmitStateMutationResponseV1, VMError> {
        self.record_metering_query();
        self.require_mutating_runtime(SYSCALL_SORACLOUD_EMIT_STATE_MUTATION)?;
        if !self
            .request
            .bundle
            .container
            .capabilities
            .allow_state_writes
        {
            return Err(VMError::PermissionDenied);
        }
        if request.state_key.trim().is_empty() || !request.state_key.starts_with('/') {
            return Err(VMError::PermissionDenied);
        }
        let binding = self.binding(&request.binding_name)?.clone();
        if !request.state_key.starts_with(&binding.key_prefix) {
            return Err(VMError::PermissionDenied);
        }
        if binding.encryption != request.encryption {
            return Err(VMError::PermissionDenied);
        }
        let binding_name = request.binding_name.to_string();
        let current_size = self.current_entry_size(&request.binding_name, &request.state_key);
        match request.operation {
            SoraStateMutationOperationV1::Upsert => {
                let Some(payload) = request.payload.as_ref() else {
                    return Err(VMError::NoritoInvalid);
                };
                let payload_bytes =
                    u64::try_from(payload.len()).map_err(|_| VMError::NoritoInvalid)?;
                if payload_bytes == 0 {
                    return Err(VMError::NoritoInvalid);
                }
                if request
                    .payload_bytes
                    .is_some_and(|declared| declared != payload_bytes)
                {
                    return Err(VMError::NoritoInvalid);
                }
                let payload_commitment = Hash::new(payload);
                if request
                    .payload_commitment
                    .is_some_and(|declared| declared != payload_commitment)
                {
                    return Err(VMError::NoritoInvalid);
                }
                if payload_bytes > binding.max_item_bytes.get() {
                    return Err(VMError::PermissionDenied);
                }
                if !matches!(
                    binding.mutability,
                    iroha_data_model::soracloud::SoraStateMutabilityV1::AppendOnly
                        | iroha_data_model::soracloud::SoraStateMutabilityV1::ReadWrite
                ) {
                    return Err(VMError::PermissionDenied);
                }
                if binding.mutability
                    == iroha_data_model::soracloud::SoraStateMutabilityV1::AppendOnly
                    && current_size > 0
                {
                    return Err(VMError::PermissionDenied);
                }
                let current_total = self.binding_totals.get(&binding_name).copied().unwrap_or(0);
                let next_total = current_total
                    .saturating_sub(current_size)
                    .saturating_add(payload_bytes);
                if next_total > binding.max_total_bytes.get() {
                    return Err(VMError::PermissionDenied);
                }
                self.binding_totals.insert(binding_name.clone(), next_total);
                self.committed_entries.insert(
                    Self::state_entry_key(&request.binding_name, &request.state_key),
                    SoraServiceStateEntryV1 {
                        schema_version:
                            iroha_data_model::soracloud::SORA_SERVICE_STATE_ENTRY_VERSION_V1,
                        service_name: self.request.deployment.service_name.clone(),
                        service_version: self.request.deployment.current_service_version.clone(),
                        binding_name: request.binding_name.clone(),
                        state_key: request.state_key.clone(),
                        encryption: request.encryption,
                        payload: payload.clone(),
                        payload_bytes: std::num::NonZeroU64::new(payload_bytes)
                            .ok_or(VMError::NoritoInvalid)?,
                        payload_commitment,
                        fhe_public_key_digest: None,
                        fhe_residual_multiple_bound: None,
                        fhe_bound_mode: None,
                        last_update_sequence: self.request.execution_sequence,
                        governance_tx_hash: self.request.mailbox_message.payload_commitment,
                        source_action: SoraServiceLifecycleActionV1::StateMutation,
                    },
                );
            }
            SoraStateMutationOperationV1::Delete => {
                if request.payload_bytes.is_some()
                    || request.payload.is_some()
                    || request.payload_commitment.is_some()
                {
                    return Err(VMError::NoritoInvalid);
                }
                if binding.mutability
                    != iroha_data_model::soracloud::SoraStateMutabilityV1::ReadWrite
                {
                    return Err(VMError::PermissionDenied);
                }
                let current_total = self.binding_totals.get(&binding_name).copied().unwrap_or(0);
                self.binding_totals.insert(
                    binding_name.clone(),
                    current_total.saturating_sub(current_size),
                );
                self.committed_entries.remove(&Self::state_entry_key(
                    &request.binding_name,
                    &request.state_key,
                ));
            }
        }

        let mutation_payload_bytes = request
            .payload
            .as_ref()
            .and_then(|payload| u64::try_from(payload.len()).ok());
        let mutation_payload_commitment = request.payload.as_ref().map(Hash::new);
        let mutation = iroha_core::soracloud_runtime::SoracloudDeterministicStateMutation {
            binding_name,
            state_key: request.state_key.clone(),
            operation: request.operation,
            encryption: request.encryption,
            payload_bytes: mutation_payload_bytes,
            payload: request.payload.clone(),
            payload_commitment: mutation_payload_commitment,
        };
        let mutation_commitment = Hash::new(Encode::encode(&(
            "soracloud.host.state-mutation.v1",
            self.request.mailbox_message.message_id,
            mutation.binding_name.as_str(),
            mutation.state_key.as_str(),
            mutation.operation,
            mutation.encryption,
            mutation.payload_bytes,
            mutation.payload_commitment,
            u64::try_from(self.staged_state_mutations.len()).unwrap_or(u64::MAX),
        )));
        self.staged_state_mutations.push(mutation);
        Ok(SoracloudEmitStateMutationResponseV1 {
            mutation_commitment,
        })
    }

    fn stage_outbound_mailbox_message(
        &mut self,
        request: SoracloudEmitMailboxMessageRequestV1,
    ) -> Result<SoracloudEmitMailboxMessageResponseV1, VMError> {
        self.require_mutating_runtime(SYSCALL_SORACLOUD_EMIT_MAILBOX_MESSAGE)?;
        let payload_commitment = Hash::new(&request.payload_bytes);
        let message_id = Hash::new(Encode::encode(&(
            "soracloud.host.mailbox.v1",
            self.request.mailbox_message.message_id,
            self.request.deployment.service_name.as_ref(),
            self.request.mailbox_message.to_handler.as_ref(),
            request.to_service.as_ref(),
            request.to_handler.as_ref(),
            payload_commitment,
            request.available_after_sequence,
            request.expires_at_sequence,
            u64::try_from(self.staged_outbound_mailbox_messages.len()).unwrap_or(u64::MAX),
        )));
        self.staged_outbound_mailbox_messages
            .push(SoraServiceMailboxMessageV1 {
                schema_version: SORA_SERVICE_MAILBOX_MESSAGE_VERSION_V1,
                message_id,
                from_service: self.request.deployment.service_name.clone(),
                from_handler: self.request.mailbox_message.to_handler.clone(),
                to_service: request.to_service,
                to_handler: request.to_handler,
                payload_bytes: request.payload_bytes,
                payload_commitment,
                enqueue_sequence: self.request.execution_sequence,
                available_after_sequence: request
                    .available_after_sequence
                    .max(self.request.execution_sequence),
                expires_at_sequence: request.expires_at_sequence,
            });
        Ok(SoracloudEmitMailboxMessageResponseV1 {
            message_id,
            payload_commitment,
        })
    }

    fn stage_artifact(
        slot: &mut Option<StagedRuntimeArtifact>,
        request: String,
        bytes: Vec<u8>,
    ) -> Hash {
        let artifact_hash = Hash::new(&bytes);
        *slot = Some(StagedRuntimeArtifact {
            artifact_path: request,
            bytes,
            artifact_hash,
        });
        artifact_hash
    }

    fn read_material(&self, root_name: &str, key: &str) -> Result<Option<Vec<u8>>, VMError> {
        self.record_metering_query();
        if root_name == "configs" {
            if let Some(config) = self.request.deployment.service_configs.get(key) {
                let bytes = config.value_json.get().as_bytes();
                if bytes.len() > SORACLOUD_HOST_VARIABLE_RESPONSE_MAX_BYTES {
                    return Err(VMError::PermissionDenied);
                }
                return Ok(Some(bytes.to_vec()));
            }
        }
        if root_name == "secrets" {
            if let Some(secret) = self.request.deployment.service_secrets.get(key) {
                if secret.envelope.ciphertext.len() > SORACLOUD_HOST_VARIABLE_RESPONSE_MAX_BYTES {
                    return Err(VMError::PermissionDenied);
                }
                return Ok(Some(secret.envelope.ciphertext.clone()));
            }
        }
        let relative = sanitized_relative_material_path(key)?;
        let path = self
            .state_dir
            .join(root_name)
            .join(sanitize_path_component(self.service_name().as_ref()))
            .join(sanitize_path_component(self.service_version()))
            .join(relative);
        let file = match fs::File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(VMError::PermissionDenied),
        };
        let read_limit = Memory::HEAP_MAX_SIZE.saturating_add(1);
        let mut bytes = Vec::new();
        file.take(read_limit)
            .read_to_end(&mut bytes)
            .map_err(|_| VMError::PermissionDenied)?;
        if bytes.len() > SORACLOUD_HOST_VARIABLE_RESPONSE_MAX_BYTES {
            return Err(VMError::PermissionDenied);
        }
        Ok(Some(bytes))
    }

    fn read_service_config(
        &self,
        config_name: &str,
    ) -> Result<SoracloudReadConfigResponseV1, VMError> {
        let payload_bytes = self.read_material("configs", config_name)?;
        Ok(SoracloudReadConfigResponseV1 {
            found: payload_bytes.is_some(),
            payload_bytes: payload_bytes.unwrap_or_default(),
        })
    }

    fn read_service_secret_envelope(
        &self,
        secret_name: &str,
    ) -> SoracloudReadSecretEnvelopeResponseV1 {
        self.record_metering_query();
        SoracloudReadSecretEnvelopeResponseV1 {
            envelope: self
                .request
                .deployment
                .service_secrets
                .get(secret_name)
                .map(|entry| entry.envelope.clone()),
        }
    }

    fn read_public_input(&self, vm: &mut IVM) -> Result<u64, VMError> {
        let ptr = vm.register(10);
        let tlv = vm
            .validate_tlv(ptr)
            .map_err(|error| VMError::metered(ivm::gas::G_SORACLOUD, error))?;
        let request_bytes = tlv.payload.len();
        let request_gas = ivm::gas::syscall_byte_gas(ivm::gas::G_SORACLOUD, request_bytes, 0);
        if tlv.type_id != PointerType::Name {
            return Err(VMError::metered(request_gas, VMError::NoritoInvalid));
        }
        let name: Name = norito::decode_from_bytes(tlv.payload)
            .map_err(|_| VMError::metered(request_gas, VMError::NoritoInvalid))?;
        self.record_metering_query();
        let Some(bytes) = self.public_inputs.get(&name) else {
            return Err(VMError::metered(request_gas, VMError::PermissionDenied));
        };
        let gas = ivm::gas::syscall_byte_gas(ivm::gas::G_SORACLOUD, request_bytes, bytes.len());
        ivm::host::preflight_reserved_syscall_gas(vm, gas)?;
        self.record_metering_allocation();
        let dst = vm
            .alloc_host_tlv(bytes)
            .map_err(|error| VMError::metered(gas, error))?;
        vm.set_register(10, dst);
        Ok(gas)
    }

    fn host_network_allows(&self, host: &str, port: u16) -> bool {
        let container_policy: &SoraCapabilityPolicyV1 = &self.request.bundle.container.capabilities;
        if !container_policy.network.allows_host_port(host, port) {
            return false;
        }
        if self.egress.default_allow {
            true
        } else {
            self.egress
                .allowed_hosts
                .iter()
                .any(|allowed| allowed == host)
        }
    }

    fn egress_fetch(
        &mut self,
        request: SoracloudEgressFetchRequestV1,
    ) -> Result<SoracloudEgressFetchResponseV1, VMError> {
        self.record_metering_query();
        self.require_private_runtime(SYSCALL_SORACLOUD_EGRESS_FETCH)?;
        let Some(expected_hash) = request.expected_hash else {
            return Err(VMError::PermissionDenied);
        };
        let Some((host, port)) = url_host_port(&request.url) else {
            return Err(VMError::PermissionDenied);
        };
        if !self.host_network_allows(&host, port) {
            return Err(VMError::PermissionDenied);
        }
        let max_requests = self
            .egress
            .rate_per_minute
            .map(|value| value.get())
            .unwrap_or(u32::MAX);
        if self.egress_requests >= max_requests {
            return Err(VMError::PermissionDenied);
        }
        let response_cap =
            u64::try_from(self.egress_response_body_bound(request.max_bytes)).unwrap_or(u64::MAX);
        if response_cap == 0 {
            return Err(VMError::PermissionDenied);
        }
        let response = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .map_err(|_| VMError::PermissionDenied)?
            .get(&request.url)
            .send()
            .map_err(|_| VMError::PermissionDenied)?;
        let status_code = response.status().as_u16();
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(ToOwned::to_owned);
        if content_type
            .as_ref()
            .is_some_and(|value| value.len() > SORACLOUD_EGRESS_CONTENT_TYPE_MAX_BYTES)
        {
            return Err(VMError::PermissionDenied);
        }
        if response
            .content_length()
            .is_some_and(|content_length| content_length > response_cap)
        {
            return Err(VMError::PermissionDenied);
        }
        let mut body = Vec::with_capacity(response_cap as usize);
        response
            .take(response_cap.saturating_add(1))
            .read_to_end(&mut body)
            .map_err(|_| VMError::PermissionDenied)?;
        if u64::try_from(body.len()).unwrap_or(u64::MAX) > response_cap {
            return Err(VMError::PermissionDenied);
        }
        let body_hash = Hash::new(&body);
        if body_hash != expected_hash {
            return Err(VMError::PermissionDenied);
        }
        self.egress_requests = self.egress_requests.saturating_add(1);
        self.egress_bytes = self
            .egress_bytes
            .saturating_add(u64::try_from(body.len()).unwrap_or(u64::MAX));
        Ok(SoracloudEgressFetchResponseV1 {
            status_code,
            content_type,
            body,
            body_hash,
        })
    }

    fn into_execution_result(
        self,
        response_bytes: Vec<u8>,
        content_type: Option<String>,
    ) -> Result<SoracloudOrderedMailboxExecutionResult, SoracloudRuntimeExecutionError> {
        let handler_class = self.handler_class();
        let journal_artifact_hash = persist_staged_runtime_artifact(
            self.state_dir.join("journals"),
            self.staged_journal.as_ref(),
        )?;
        let checkpoint_artifact_hash = persist_staged_runtime_artifact(
            self.state_dir.join("checkpoints"),
            self.staged_checkpoint.as_ref(),
        )?;
        let runtime_state = updated_runtime_state_with_outbound_mailbox(
            self.request.runtime_state.clone(),
            &self.request,
            SoraServiceHealthStatusV1::Healthy,
            &self.staged_outbound_mailbox_messages,
        );
        let result_commitment = authoritative_mailbox_result_commitment(
            &self.request,
            &self.staged_state_mutations,
            &self.staged_outbound_mailbox_messages,
            &response_bytes,
            content_type.as_deref(),
            &runtime_state,
            journal_artifact_hash,
            checkpoint_artifact_hash,
        );
        let receipt_id = Hash::new(Encode::encode(&(
            "soracloud:runtime-receipt:v1",
            self.request.mailbox_message.message_id,
            self.request.deployment.service_name.as_ref(),
            self.request.deployment.current_service_version.as_str(),
            self.request.mailbox_message.to_handler.as_ref(),
            self.request.execution_sequence,
            result_commitment,
        )));
        Ok(SoracloudOrderedMailboxExecutionResult {
            state_mutations: self.staged_state_mutations,
            outbound_mailbox_messages: self.staged_outbound_mailbox_messages,
            response_bytes,
            content_type,
            runtime_state: Some(runtime_state),
            runtime_receipt: SoraRuntimeReceiptV1 {
                schema_version: SORA_RUNTIME_RECEIPT_VERSION_V1,
                receipt_id,
                service_name: self.request.deployment.service_name,
                service_version: self.request.deployment.current_service_version,
                handler_name: self.request.mailbox_message.to_handler.clone(),
                handler_class,
                request_commitment: self.request.mailbox_message.payload_commitment,
                result_commitment,
                certified_by: SoraCertifiedResponsePolicyV1::None,
                emitted_sequence: self.request.execution_sequence,
                mailbox_message_id: Some(self.request.mailbox_message.message_id),
                journal_artifact_hash,
                checkpoint_artifact_hash,
                placement_id: None,
                selected_validator_account_id: None,
                selected_peer_id: None,
            },
        })
    }

    fn local_read_bindings(&self) -> Vec<iroha_core::soracloud_runtime::SoracloudLocalReadBinding> {
        self.observed_local_read_bindings
            .values()
            .cloned()
            .collect::<Vec<_>>()
    }

    fn has_local_read_side_effects(&self) -> bool {
        !self.staged_state_mutations.is_empty()
            || !self.staged_outbound_mailbox_messages.is_empty()
            || self.staged_journal.is_some()
            || self.staged_checkpoint.is_some()
    }
}

impl IVMHost for SoracloudIvmHost {
    fn prepare_syscall(&self, number: u32, vm: &IVM) -> Result<u64, VMError> {
        Self::ensure_syscall_available(number)?;
        if number == ivm_syscalls::SYSCALL_GET_PUBLIC_INPUT {
            let request_bytes = Self::quoted_request_payload_len(vm, PointerType::Name)?;
            return Self::state_dependent_gas_quote(vm, request_bytes);
        }
        match number {
            SYSCALL_SORACLOUD_READ_COMMITTED_STATE
            | SYSCALL_SORACLOUD_EMIT_STATE_MUTATION
            | SYSCALL_SORACLOUD_EMIT_MAILBOX_MESSAGE
            | SYSCALL_SORACLOUD_APPEND_JOURNAL
            | SYSCALL_SORACLOUD_PUBLISH_CHECKPOINT
            | SYSCALL_SORACLOUD_READ_CONFIG
            | SYSCALL_SORACLOUD_READ_SECRET_ENVELOPE
            | SYSCALL_SORACLOUD_READ_SECRET
            | SYSCALL_SORACLOUD_READ_CREDENTIAL
            | SYSCALL_SORACLOUD_EGRESS_FETCH => {}
            _ => return self.core_host.prepare_syscall(number, vm),
        }
        let request_bytes = Self::quoted_request_payload_len(vm, PointerType::SoracloudRequest)?;
        if let Some(response_bytes) = Self::fixed_response_len(number) {
            Ok(ivm::gas::syscall_byte_gas(
                ivm::gas::G_SORACLOUD,
                request_bytes,
                response_bytes,
            ))
        } else {
            Self::state_dependent_gas_quote(vm, request_bytes)
        }
    }

    fn syscall(&mut self, number: u32, vm: &mut IVM) -> Result<u64, VMError> {
        Self::ensure_syscall_available(number)?;
        match number {
            ivm_syscalls::SYSCALL_GET_PUBLIC_INPUT => self.read_public_input(vm),
            SYSCALL_SORACLOUD_READ_COMMITTED_STATE => {
                let (payload, request_bytes) = self.read_request_payload(
                    vm,
                    SoracloudHostOperationV1::ReadCommittedState,
                    number,
                )?;
                let SoracloudHostRequestPayloadV1::ReadCommittedState(request) = payload else {
                    return Err(Self::invalid_request_payload(request_bytes));
                };
                self.record_metering_query();
                let entry = self
                    .committed_entries
                    .get(&Self::state_entry_key(
                        &request.binding_name,
                        &request.state_key,
                    ))
                    .cloned();
                Self::preflight_response_shape(
                    vm,
                    request_bytes,
                    SoracloudHostOperationV1::ReadCommittedState,
                    SoracloudResponseShape::ReadCommittedState(entry.as_ref()),
                )?;
                if let Some(entry) = entry.as_ref() {
                    self.observed_local_read_bindings.insert(
                        Self::state_entry_key(&request.binding_name, &request.state_key),
                        state_entry_binding(entry),
                    );
                }
                self.write_response(
                    vm,
                    SoracloudHostOperationV1::ReadCommittedState,
                    SoracloudHostResponsePayloadV1::ReadCommittedState(
                        SoracloudReadCommittedStateResponseV1 { entry },
                    ),
                    request_bytes,
                )
            }
            SYSCALL_SORACLOUD_EMIT_STATE_MUTATION => {
                let (payload, request_bytes) = self.read_request_payload(
                    vm,
                    SoracloudHostOperationV1::EmitStateMutation,
                    number,
                )?;
                let SoracloudHostRequestPayloadV1::EmitStateMutation(request) = payload else {
                    return Err(Self::invalid_request_payload(request_bytes));
                };
                Self::preflight_response_shape(
                    vm,
                    request_bytes,
                    SoracloudHostOperationV1::EmitStateMutation,
                    SoracloudResponseShape::SingleHash,
                )?;
                let response = self.stage_state_mutation(request).map_err(|err| {
                    Self::metered_request_error(request_bytes, err.into_unmetered())
                })?;
                self.write_response(
                    vm,
                    SoracloudHostOperationV1::EmitStateMutation,
                    SoracloudHostResponsePayloadV1::EmitStateMutation(response),
                    request_bytes,
                )
            }
            SYSCALL_SORACLOUD_EMIT_MAILBOX_MESSAGE => {
                let (payload, request_bytes) = self.read_request_payload(
                    vm,
                    SoracloudHostOperationV1::EmitMailboxMessage,
                    number,
                )?;
                let SoracloudHostRequestPayloadV1::EmitMailboxMessage(request) = payload else {
                    return Err(Self::invalid_request_payload(request_bytes));
                };
                Self::preflight_response_shape(
                    vm,
                    request_bytes,
                    SoracloudHostOperationV1::EmitMailboxMessage,
                    SoracloudResponseShape::HashPair,
                )?;
                let response = self
                    .stage_outbound_mailbox_message(request)
                    .map_err(|err| {
                        Self::metered_request_error(request_bytes, err.into_unmetered())
                    })?;
                self.write_response(
                    vm,
                    SoracloudHostOperationV1::EmitMailboxMessage,
                    SoracloudHostResponsePayloadV1::EmitMailboxMessage(response),
                    request_bytes,
                )
            }
            SYSCALL_SORACLOUD_APPEND_JOURNAL => {
                let (payload, request_bytes) =
                    self.read_request_payload(vm, SoracloudHostOperationV1::AppendJournal, number)?;
                let SoracloudHostRequestPayloadV1::AppendJournal(request) = payload else {
                    return Err(Self::invalid_request_payload(request_bytes));
                };
                self.require_mutating_runtime(number)
                    .map_err(|err| Self::metered_request_error(request_bytes, err))?;
                Self::preflight_response_shape(
                    vm,
                    request_bytes,
                    SoracloudHostOperationV1::AppendJournal,
                    SoracloudResponseShape::SingleHash,
                )?;
                let artifact_hash = Self::stage_artifact(
                    &mut self.staged_journal,
                    request.artifact_path,
                    request.payload_bytes,
                );
                self.write_response(
                    vm,
                    SoracloudHostOperationV1::AppendJournal,
                    SoracloudHostResponsePayloadV1::AppendJournal(
                        SoracloudAppendJournalResponseV1 { artifact_hash },
                    ),
                    request_bytes,
                )
            }
            SYSCALL_SORACLOUD_PUBLISH_CHECKPOINT => {
                let (payload, request_bytes) = self.read_request_payload(
                    vm,
                    SoracloudHostOperationV1::PublishCheckpoint,
                    number,
                )?;
                let SoracloudHostRequestPayloadV1::PublishCheckpoint(request) = payload else {
                    return Err(Self::invalid_request_payload(request_bytes));
                };
                self.require_mutating_runtime(number)
                    .map_err(|err| Self::metered_request_error(request_bytes, err))?;
                Self::preflight_response_shape(
                    vm,
                    request_bytes,
                    SoracloudHostOperationV1::PublishCheckpoint,
                    SoracloudResponseShape::SingleHash,
                )?;
                let artifact_hash = Self::stage_artifact(
                    &mut self.staged_checkpoint,
                    request.artifact_path,
                    request.payload_bytes,
                );
                self.write_response(
                    vm,
                    SoracloudHostOperationV1::PublishCheckpoint,
                    SoracloudHostResponsePayloadV1::PublishCheckpoint(
                        SoracloudPublishCheckpointResponseV1 { artifact_hash },
                    ),
                    request_bytes,
                )
            }
            SYSCALL_SORACLOUD_READ_CONFIG => {
                let (payload, request_bytes) =
                    self.read_request_payload(vm, SoracloudHostOperationV1::ReadConfig, number)?;
                let SoracloudHostRequestPayloadV1::ReadConfig(request) = payload else {
                    return Err(Self::invalid_request_payload(request_bytes));
                };
                let response = self
                    .read_service_config(&request.config_name)
                    .map_err(|err| Self::metered_request_error(request_bytes, err))?;
                Self::preflight_response_shape(
                    vm,
                    request_bytes,
                    SoracloudHostOperationV1::ReadConfig,
                    SoracloudResponseShape::FoundPayload {
                        payload_bytes: response.payload_bytes.len(),
                    },
                )?;
                self.write_response(
                    vm,
                    SoracloudHostOperationV1::ReadConfig,
                    SoracloudHostResponsePayloadV1::ReadConfig(response),
                    request_bytes,
                )
            }
            SYSCALL_SORACLOUD_READ_SECRET_ENVELOPE => {
                let (payload, request_bytes) = self.read_request_payload(
                    vm,
                    SoracloudHostOperationV1::ReadSecretEnvelope,
                    number,
                )?;
                let SoracloudHostRequestPayloadV1::ReadSecretEnvelope(request) = payload else {
                    return Err(Self::invalid_request_payload(request_bytes));
                };
                let response = self.read_service_secret_envelope(&request.secret_name);
                Self::preflight_response_shape(
                    vm,
                    request_bytes,
                    SoracloudHostOperationV1::ReadSecretEnvelope,
                    SoracloudResponseShape::SecretEnvelope(response.envelope.as_ref()),
                )?;
                self.write_response(
                    vm,
                    SoracloudHostOperationV1::ReadSecretEnvelope,
                    SoracloudHostResponsePayloadV1::ReadSecretEnvelope(response),
                    request_bytes,
                )
            }
            SYSCALL_SORACLOUD_READ_SECRET => {
                self.require_private_runtime(number)?;
                let (payload, request_bytes) =
                    self.read_request_payload(vm, SoracloudHostOperationV1::ReadSecret, number)?;
                let SoracloudHostRequestPayloadV1::ReadSecret(request) = payload else {
                    return Err(Self::invalid_request_payload(request_bytes));
                };
                let payload_bytes = self
                    .read_material("secrets", &request.secret_name)
                    .map_err(|err| Self::metered_request_error(request_bytes, err))?;
                Self::preflight_response_shape(
                    vm,
                    request_bytes,
                    SoracloudHostOperationV1::ReadSecret,
                    SoracloudResponseShape::FoundPayload {
                        payload_bytes: payload_bytes.as_ref().map_or(0, Vec::len),
                    },
                )?;
                self.write_response(
                    vm,
                    SoracloudHostOperationV1::ReadSecret,
                    SoracloudHostResponsePayloadV1::ReadSecret(SoracloudReadSecretResponseV1 {
                        found: payload_bytes.is_some(),
                        payload_bytes: payload_bytes.unwrap_or_default(),
                    }),
                    request_bytes,
                )
            }
            SYSCALL_SORACLOUD_READ_CREDENTIAL => {
                self.require_private_runtime(number)?;
                let (payload, request_bytes) = self.read_request_payload(
                    vm,
                    SoracloudHostOperationV1::ReadCredential,
                    number,
                )?;
                let SoracloudHostRequestPayloadV1::ReadCredential(request) = payload else {
                    return Err(Self::invalid_request_payload(request_bytes));
                };
                let payload_bytes = self
                    .read_material("credentials", &request.credential_name)
                    .map_err(|err| Self::metered_request_error(request_bytes, err))?;
                Self::preflight_response_shape(
                    vm,
                    request_bytes,
                    SoracloudHostOperationV1::ReadCredential,
                    SoracloudResponseShape::FoundPayload {
                        payload_bytes: payload_bytes.as_ref().map_or(0, Vec::len),
                    },
                )?;
                self.write_response(
                    vm,
                    SoracloudHostOperationV1::ReadCredential,
                    SoracloudHostResponsePayloadV1::ReadCredential(
                        SoracloudReadCredentialResponseV1 {
                            found: payload_bytes.is_some(),
                            payload_bytes: payload_bytes.unwrap_or_default(),
                        },
                    ),
                    request_bytes,
                )
            }
            SYSCALL_SORACLOUD_EGRESS_FETCH => {
                let (payload, request_bytes) =
                    self.read_request_payload(vm, SoracloudHostOperationV1::EgressFetch, number)?;
                let SoracloudHostRequestPayloadV1::EgressFetch(request) = payload else {
                    return Err(Self::invalid_request_payload(request_bytes));
                };
                Self::preflight_response_shape(
                    vm,
                    request_bytes,
                    SoracloudHostOperationV1::EgressFetch,
                    SoracloudResponseShape::Egress {
                        content_type_bytes: Some(SORACLOUD_EGRESS_CONTENT_TYPE_MAX_BYTES),
                        body_bytes: self.egress_response_body_bound(request.max_bytes),
                    },
                )?;
                let response = self.egress_fetch(request).map_err(|err| {
                    Self::metered_request_error(request_bytes, err.into_unmetered())
                })?;
                self.write_response(
                    vm,
                    SoracloudHostOperationV1::EgressFetch,
                    SoracloudHostResponsePayloadV1::EgressFetch(response),
                    request_bytes,
                )
            }
            _ => self.core_host.syscall(number, vm),
        }
    }

    fn allows_syscall(&self, policy: ivm::SyscallPolicy, number: u32) -> bool {
        !ivm_syscalls::is_axt_syscall(number) && self.core_host.allows_syscall(policy, number)
    }

    fn as_any(&mut self) -> &mut dyn std::any::Any
    where
        Self: 'static,
    {
        self
    }
}

#[derive(Clone)]
struct ResolvedLocalReadContext {
    deployment: SoraServiceDeploymentStateV1,
    bundle: SoraDeploymentBundleV1,
    handler: SoraServiceHandlerV1,
    hf_execution_host: Option<ResolvedHfPlacementExecutionHost>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ResolvedHfPlacementExecutionHost {
    placement_id: Hash,
    validator_account_id: AccountId,
    peer_id: String,
    role: SoraHfPlacementHostRoleV1,
    status: SoraHfPlacementHostStatusV1,
}

const HF_LOCAL_IMPORT_SCHEMA_VERSION_V1: u16 = 1;
const HF_LOCAL_RUNNER_REQUEST_SCHEMA_VERSION_V1: u16 = 1;
const HF_LOCAL_RUNNER_SCRIPT_V1: &str = include_str!("../resources/soracloud_hf_local_runner.py");
const APARTMENT_AUTONOMY_OPERATION_PREFIX_V1: &str = "autonomy-run:";
const APARTMENT_AUTONOMY_HANDLER_NAME_V1: &str = "infer";
const APARTMENT_AUTONOMY_HANDLER_PATH_V1: &str = "/infer";
const APARTMENT_AUTONOMY_SUMMARY_FILE_V1: &str = "execution_summary.json";
const APARTMENT_AUTONOMY_CHECKPOINT_FILE_V1: &str = "checkpoint.bin";
const APARTMENT_AUTONOMY_WORKFLOW_VERSION_V1: u64 = 1;
const HF_ALLOW_BRIDGE_FALLBACK_HEADER_V1: &str = "x-soracloud-hf-allow-bridge-fallback";

#[derive(
    Clone, Debug, PartialEq, Eq, norito::derive::JsonSerialize, norito::derive::JsonDeserialize,
)]
struct HfImportedFileV1 {
    path: String,
    content_length: u64,
    payload_hash: String,
    local_path: String,
}

#[derive(Clone, Debug)]
struct ApartmentAutonomyWorkflowStepSpec {
    step_index: u32,
    step_id: Option<String>,
    request: norito::json::Value,
    allow_bridge_fallback: bool,
}

#[derive(Clone, Debug)]
struct ApartmentAutonomyWorkflowExecutionError {
    message: String,
    workflow_steps: Vec<SoracloudApartmentAutonomyWorkflowStepSummaryV1>,
}

#[derive(
    Clone, Debug, PartialEq, Eq, norito::derive::JsonSerialize, norito::derive::JsonDeserialize,
)]
struct HfLocalImportManifestV1 {
    schema_version: u16,
    source_id: String,
    repo_id: String,
    requested_revision: String,
    resolved_commit: Option<String>,
    model_name: String,
    adapter_id: String,
    pipeline_tag: Option<String>,
    library_name: Option<String>,
    #[norito(default)]
    tags: Vec<String>,
    imported_at_ms: u64,
    #[norito(default)]
    imported_files: Vec<HfImportedFileV1>,
    #[norito(default)]
    skipped_files: Vec<String>,
    #[norito(default)]
    raw_model_info_path: Option<String>,
    #[norito(default)]
    import_error: Option<String>,
}

type SharedHfLocalRunnerWorkers = Arc<Mutex<BTreeMap<String, Arc<Mutex<HfLocalRunnerWorker>>>>>;
type SharedHostedHttpWorkers =
    Arc<Mutex<BTreeMap<(String, String, u16), Arc<Mutex<HostedHttpWorker>>>>>;

#[derive(Clone, Debug, PartialEq, Eq)]
struct HfLocalRunnerWorkerCacheKey {
    source_id: String,
    repo_id: String,
    resolved_revision: String,
    model_name: String,
    adapter_id: String,
    pipeline_tag: Option<String>,
    library_name: Option<String>,
    imported_at_ms: u64,
    source_files_dir: PathBuf,
    runner_program: String,
    runner_script_path: PathBuf,
    runner_script_revision: String,
}

#[derive(Clone, Copy)]
struct HfLocalRunnerSource<'a> {
    source_id: &'a str,
    repo_id: &'a str,
    resolved_revision: &'a str,
    model_name: &'a str,
}

struct PreparedHfLocalRunner {
    request_fields: norito::json::Map,
    worker_cache_key: HfLocalRunnerWorkerCacheKey,
}

struct HfLocalRunnerWorker {
    cache_key: HfLocalRunnerWorkerCacheKey,
    child: std::process::Child,
    stdin: ChildStdin,
    stdout_rx: mpsc::Receiver<io::Result<Vec<u8>>>,
    stdout_reader: Option<thread::JoinHandle<()>>,
    stderr_log_path: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct HostedHttpWorkerCacheKey {
    runtime: SoraContainerRuntimeV1,
    backend: Option<SoraInrouRuntimeBackendV1>,
    guest_isa: Option<SoraInrouGuestIsaV1>,
    service_name: String,
    service_version: String,
    replica_slot: u16,
    bundle_hash: String,
    bundle_path: String,
    entrypoint: String,
    process_generation: u64,
    args: Vec<String>,
    effective_env: BTreeMap<String, String>,
    healthcheck_path: Option<String>,
    service_data_dir: PathBuf,
}

struct HostedHttpWorker {
    cache_key: HostedHttpWorkerCacheKey,
    child: std::process::Child,
    listen_base_url: String,
    egress_accounting_offset_bytes: u64,
    attachment: Option<HostedHttpWorkerAttachment>,
    stderr_log_path: PathBuf,
}

struct PreparedInrouWorker {
    materialization_dir: PathBuf,
    archive_limits: BundleArchiveLimits,
    kernel_image_path: PathBuf,
    base_rootfs_image_path: PathBuf,
    initrd_image_path: Option<PathBuf>,
    bootstrap_user_data: Option<String>,
    guest_port: u16,
    stderr_log_path: PathBuf,
    stdout: fs::File,
    stderr: fs::File,
}

enum HostedHttpWorkerAttachment {
    #[allow(dead_code)]
    FirecrackerKvm(InrouTapNetworkAttachment),
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
struct InrouTapNetworkAttachment {
    ip_binary: PathBuf,
    iptables_binary: PathBuf,
    exportfs_binary: Option<PathBuf>,
    tap_name: String,
    host_ip: String,
    guest_ip: String,
    guest_mac: String,
    firewall_plan: InrouTapFirewallPlan,
    installed_firewall_rules: Vec<Vec<String>>,
    installed_nfs_exports: Vec<InrouNfsExport>,
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[derive(Clone, Debug, PartialEq, Eq)]
enum InrouTapFirewallPlan {
    Open,
    Isolated,
    Allowlist(Vec<InrouTapResolvedAllowlistEndpoint>),
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct InrouTapResolvedAllowlistEndpoint {
    host: String,
    address: Ipv4Addr,
    port: u16,
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[derive(Clone, Debug, PartialEq, Eq)]
struct InrouTapFirewallRuleSpec {
    args: Vec<String>,
    context: &'static str,
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[derive(Clone, Debug, PartialEq, Eq)]
struct InrouNfsExport {
    guest_client: String,
    export_path_on_host: PathBuf,
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
impl InrouTapFirewallPlan {
    fn installs_masquerade_rule(&self) -> bool {
        matches!(self, Self::Open | Self::Allowlist(_))
    }

    fn installs_return_rule(&self) -> bool {
        matches!(self, Self::Open | Self::Allowlist(_))
    }
}

#[derive(
    Clone, Debug, PartialEq, Eq, norito::derive::JsonSerialize, norito::derive::JsonDeserialize,
)]
struct HfGeneratedMetadataResponse {
    schema_version: u16,
    source_id: String,
    repo_id: String,
    requested_revision: String,
    resolved_commit: Option<String>,
    model_name: String,
    adapter_id: String,
    pipeline_tag: Option<String>,
    library_name: Option<String>,
    #[norito(default)]
    tags: Vec<String>,
    imported: bool,
    imported_at_ms: Option<u64>,
    imported_file_count: u32,
    imported_total_bytes: u64,
    #[norito(default)]
    imported_files: Vec<HfImportedFileV1>,
    #[norito(default)]
    skipped_files: Vec<String>,
    #[norito(default)]
    import_error: Option<String>,
    inference_local_enabled: bool,
    inference_bridge_enabled: bool,
}

/// Embedded `irohad` Soracloud runtime-manager actor.
pub(crate) struct SoracloudRuntimeManager {
    config: SoracloudRuntimeManagerConfig,
    state: Arc<State>,
    snapshot: Arc<RwLock<SoracloudRuntimeSnapshot>>,
    hf_local_workers: SharedHfLocalRunnerWorkers,
    hosted_http_workers: SharedHostedHttpWorkers,
    host_violation_reporter: Arc<SoracloudModelHostViolationReporter>,
    mutation_sink: Option<Arc<dyn SoracloudRuntimeMutationSink>>,
    hf_inference_credential_provider:
        Option<Arc<dyn crate::soracloud_hf_credential::SoracloudHfInferenceCredentialProviderV1>>,
    last_model_host_heartbeat_attempt_ms: Mutex<Option<u64>>,
    last_inrou_host_advert_attempt_ms: Mutex<Option<u64>>,
    pending_inrou_host_capability_advert: Mutex<Option<SoraInrouHostCapabilityRecordV1>>,
    last_inrou_placement_reconcile_attempt_ms: Mutex<Option<u64>>,
    last_runtime_state_submission_commitments: Mutex<BTreeMap<(String, String, u16), Hash>>,
    last_service_lease_usage_submission_bytes: Mutex<BTreeMap<(String, String), u64>>,
    sorafs_node: Option<sorafs_node::NodeHandle>,
    sorafs_provider_cache: Option<Arc<AsyncRwLock<ProviderAdvertCache>>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct RemoteHydrationSource {
    manifest_digest_hex: String,
    manifest_cid_hex: String,
    chunker_handle: Option<String>,
    provider_ids: Vec<[u8; 32]>,
}

const SORAFS_REPLICATION_ORDER_MAX_CANONICAL_BYTES_V1: usize = 256 * 1024;
const SORAFS_REPLICATION_ORDER_DECODE_LIMITS_V1: norito::DecodeLimits = norito::DecodeLimits::new(
    sorafs_manifest::capacity::MAX_CAPACITY_METADATA_VALUE_BYTES,
    SORAFS_REPLICATION_ORDER_MAX_CANONICAL_BYTES_V1,
    131_072,
    SORAFS_REPLICATION_ORDER_MAX_CANONICAL_BYTES_V1 * 4,
    32,
);

#[derive(Clone, Debug, PartialEq, Eq)]
struct RemoteHydrationPlan {
    manifest_id_hex: String,
    chunker_handle: String,
    content_length: u64,
    payload_digest: [u8; 32],
    chunks: Vec<RemoteHydrationChunk>,
    files: Vec<RemoteHydrationFile>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct RemoteHydrationChunk {
    index: usize,
    offset: u64,
    length: u32,
    digest: [u8; 32],
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct RemoteHydrationFile {
    path: Vec<String>,
    offset: u64,
    size: u64,
    first_chunk: usize,
    chunk_count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct RemoteHydrationPlanPage {
    chunker_handle: String,
    content_length: u64,
    payload_digest: [u8; 32],
    chunk_count: usize,
    file_count: usize,
    offset: usize,
    limit: usize,
    truncated_chunks: bool,
    truncated_files: bool,
    chunks: Vec<RemoteHydrationChunk>,
    files: Vec<RemoteHydrationFile>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct VerifiedRemoteManifest {
    manifest: sorafs_manifest::ManifestV1,
    manifest_id_hex: String,
    manifest_digest: [u8; 32],
    payload_digest: [u8; 32],
    chunk_count: usize,
    chunker_handle: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SorafsHydratedFileLayout {
    path: Vec<String>,
    offset: u64,
    size: u64,
}

fn stable_inrou_runtime_state_submission_view(
    state: &SoraInrouReplicaRuntimeStateV1,
) -> SoraInrouReplicaRuntimeStateV1 {
    let mut stable_state = state.clone();
    stable_state.updated_at_ms = 0;
    stable_state
}

fn inrou_runtime_state_submission_commitment(state: &SoraInrouReplicaRuntimeStateV1) -> Hash {
    Hash::new(Encode::encode(&stable_inrou_runtime_state_submission_view(
        state,
    )))
}

fn inrou_runtime_state_matches_authoritative_snapshot(
    authoritative: &SoraInrouReplicaRuntimeStateV1,
    desired: &SoraInrouReplicaRuntimeStateV1,
) -> bool {
    stable_inrou_runtime_state_submission_view(authoritative)
        == stable_inrou_runtime_state_submission_view(desired)
}

impl SoracloudRuntimeManager {
    /// Construct the runtime manager for the supplied node state.
    #[must_use]
    pub fn new(config: SoracloudRuntimeManagerConfig, state: Arc<State>) -> Self {
        Self {
            config,
            state,
            snapshot: Arc::new(RwLock::new(SoracloudRuntimeSnapshot::default())),
            hf_local_workers: Arc::new(Mutex::new(BTreeMap::new())),
            hosted_http_workers: Arc::new(Mutex::new(BTreeMap::new())),
            host_violation_reporter: SoracloudModelHostViolationReporter::disabled(),
            mutation_sink: None,
            hf_inference_credential_provider: None,
            last_model_host_heartbeat_attempt_ms: Mutex::new(None),
            last_inrou_host_advert_attempt_ms: Mutex::new(None),
            pending_inrou_host_capability_advert: Mutex::new(None),
            last_inrou_placement_reconcile_attempt_ms: Mutex::new(None),
            last_runtime_state_submission_commitments: Mutex::new(BTreeMap::new()),
            last_service_lease_usage_submission_bytes: Mutex::new(BTreeMap::new()),
            sorafs_node: None,
            sorafs_provider_cache: None,
        }
    }

    /// Attach the authoritative mutation sink used for runtime-originated Soracloud health reports.
    #[must_use]
    pub(crate) fn with_mutation_sink(
        mut self,
        mutation_sink: Arc<dyn SoracloudRuntimeMutationSink>,
    ) -> Self {
        self.host_violation_reporter =
            SoracloudModelHostViolationReporter::with_mutation_sink(Arc::clone(&mutation_sink));
        self.mutation_sink = Some(mutation_sink);
        self
    }

    /// Attach the deployment-owned authenticated HF credential provider.
    #[must_use]
    pub(crate) fn with_hf_inference_credential_provider(
        mut self,
        provider: Arc<dyn crate::soracloud_hf_credential::SoracloudHfInferenceCredentialProviderV1>,
    ) -> Self {
        self.hf_inference_credential_provider = Some(provider);
        self
    }

    /// Attach the embedded SoraFS storage handle used for authoritative hydration.
    #[must_use]
    pub fn with_sorafs_node(mut self, sorafs_node: sorafs_node::NodeHandle) -> Self {
        self.sorafs_node = Some(sorafs_node);
        self
    }

    /// Attach the shared SoraFS provider-discovery cache used for remote hydration.
    #[must_use]
    pub fn with_sorafs_provider_cache(
        mut self,
        sorafs_provider_cache: Arc<AsyncRwLock<ProviderAdvertCache>>,
    ) -> Self {
        self.sorafs_provider_cache = Some(sorafs_provider_cache);
        self
    }

    /// Start the background reconciliation loop.
    ///
    /// # Errors
    ///
    /// Returns an error before producing a runtime handle or background child
    /// when a production signer boundary is absent or no longer qualified,
    /// persisted state cannot be restored, or the initial authoritative
    /// reconciliation does not complete.
    pub fn start(
        mut self,
        shutdown_signal: ShutdownSignal,
    ) -> eyre::Result<(SoracloudRuntimeManagerHandle, Child)> {
        if self.config.production_mode {
            self.mutation_sink
                .as_ref()
                .ok_or_else(|| {
                    eyre::eyre!(
                        "production Soracloud runtime manager requires a qualified mutation sink"
                    )
                })?
                .ensure_production_qualified()
                .wrap_err("revalidate production Soracloud runtime mutation sink")?;
        }
        if self.config.hf.allow_inference_bridge_fallback {
            let configured = self
                .config
                .hf
                .inference_credential_provider
                .as_ref()
                .ok_or_else(|| {
                    eyre::eyre!(
                        "authenticated HF inference requires an exact credential-provider binding"
                    )
                })?;
            let exact = crate::soracloud_hf_credential::
                SoracloudHfCredentialProviderBindingV1::try_from_config(configured)
                .map_err(|_| {
                    eyre::eyre!(
                        "authenticated HF inference credential-provider binding is invalid"
                    )
                })?;
            let provider = self
                .hf_inference_credential_provider
                .take()
                .ok_or_else(|| {
                    eyre::eyre!(
                        "authenticated HF inference requires a deployment-owned credential provider"
                    )
                })?;
            self.hf_inference_credential_provider = Some(
                crate::soracloud_hf_credential::
                    qualify_soracloud_hf_inference_credential_provider_v1(exact, provider)
                    .map_err(|_| {
                        eyre::eyre!(
                            "authenticated HF inference credential provider is missing, substituted, stale, unavailable, or test-marked"
                        )
                    })?,
            );
        }
        let manager = Arc::new(self);
        manager.initialize_for_startup()?;
        let handle = SoracloudRuntimeManagerHandle {
            snapshot: Arc::clone(&manager.snapshot),
            config: Arc::new(manager.config.clone()),
            state_dir: Arc::new(manager.config.state_dir.clone()),
            state: Arc::clone(&manager.state),
            hf_local_workers: Arc::clone(&manager.hf_local_workers),
            host_violation_reporter: Arc::clone(&manager.host_violation_reporter),
            mutation_sink: manager.mutation_sink.as_ref().map(Arc::clone),
            hf_inference_credential_provider: manager
                .hf_inference_credential_provider
                .as_ref()
                .map(Arc::clone),
            generated_hf_reconcile_attempts_ms: Arc::new(Mutex::new(BTreeMap::new())),
            ivm_runtime_cache: Arc::new(SoracloudPreparedRuntimeCache::from_config(
                &manager.config,
            )),
        };
        let task = Arc::clone(&manager).spawn_reconcile_task(shutdown_signal);
        Ok((
            handle,
            Child::new(task, OnShutdown::Wait(Duration::from_secs(1))),
        ))
    }

    fn initialize_for_startup(self: &Arc<Self>) -> eyre::Result<()> {
        self.restore_persisted_snapshot().wrap_err_with(|| {
            format!(
                "restore persisted Soracloud runtime-manager snapshot from {}",
                self.config.state_dir.display()
            )
        })?;
        Arc::clone(self).run_startup_reconcile().wrap_err_with(|| {
            format!(
                "complete initial Soracloud runtime-manager reconciliation under {}",
                self.config.state_dir.display()
            )
        })
    }

    fn run_startup_reconcile(self: Arc<Self>) -> eyre::Result<()> {
        std::thread::Builder::new()
            .name("soracloud-runtime-startup-reconcile".to_owned())
            .spawn(move || self.reconcile_once())
            .wrap_err("spawn Soracloud startup reconcile thread")?
            .join()
            .map_err(|panic| {
                eyre::eyre!("Soracloud startup reconcile thread panicked: {panic:?}")
            })?
    }

    fn spawn_reconcile_task(self: Arc<Self>, shutdown_signal: ShutdownSignal) -> JoinHandle<()> {
        tokio::task::spawn(async move {
            let mut interval = tokio::time::interval(self.config.reconcile_interval);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

            loop {
                tokio::select! {
                    _ = interval.tick() => {
                        let manager = Arc::clone(&self);
                        match tokio::task::spawn_blocking(move || manager.reconcile_once()).await {
                            Ok(Ok(())) => {}
                            Ok(Err(error)) => {
                                iroha_logger::warn!(
                                    ?error,
                                    state_dir = %self.config.state_dir.display(),
                                    "Soracloud runtime-manager reconciliation failed"
                                );
                            }
                            Err(error) => {
                                iroha_logger::warn!(
                                    ?error,
                                    state_dir = %self.config.state_dir.display(),
                                    "Soracloud runtime-manager reconciliation task panicked"
                                );
                            }
                        }
                    }
                    () = shutdown_signal.receive() => {
                        iroha_logger::debug!("Soracloud runtime manager is being shut down.");
                        break;
                    }
                    else => break,
                }
            }
        })
    }

    /// Reconcile the node-local materialization plan against authoritative state once.
    pub(crate) fn reconcile_once(&self) -> eyre::Result<()> {
        fs::create_dir_all(self.services_root())
            .wrap_err_with(|| format!("create {}", self.services_root().display()))?;
        fs::create_dir_all(self.apartments_root())
            .wrap_err_with(|| format!("create {}", self.apartments_root().display()))?;
        fs::create_dir_all(self.artifacts_root())
            .wrap_err_with(|| format!("create {}", self.artifacts_root().display()))?;
        fs::create_dir_all(self.journals_root())
            .wrap_err_with(|| format!("create {}", self.journals_root().display()))?;
        fs::create_dir_all(self.checkpoints_root())
            .wrap_err_with(|| format!("create {}", self.checkpoints_root().display()))?;
        fs::create_dir_all(self.secrets_root())
            .wrap_err_with(|| format!("create {}", self.secrets_root().display()))?;
        fs::create_dir_all(self.credentials_root())
            .wrap_err_with(|| format!("create {}", self.credentials_root().display()))?;
        fs::create_dir_all(self.hf_sources_root())
            .wrap_err_with(|| format!("create {}", self.hf_sources_root().display()))?;
        fs::create_dir_all(self.service_data_root())
            .wrap_err_with(|| format!("create {}", self.service_data_root().display()))?;

        let (
            bundle_registry,
            initial_snapshot,
            inrou_host_capability_refresh,
            inrou_placement_reconcile_needed,
        ) = {
            let view = self.state.view();
            self.report_local_model_host_advert_contradictions(&view);
            let bundle_registry = collect_service_revision_registry(&view);
            let inrou_host_capability_refresh =
                self.local_inrou_host_capability_refresh_candidate(&view);
            let inrou_placement_reconcile_needed = self
                .inrou_placement_reconcile_needed(&view, &bundle_registry)
                .wrap_err("calculate whether Inrou placement reconciliation is needed")?;
            let initial_snapshot = build_runtime_snapshot(
                &view,
                &bundle_registry,
                &self.config.state_dir,
                self.artifacts_root(),
                &self.config.cache_budgets,
                self.config.local_validator_account_id.as_ref(),
                self.config.local_peer_id.as_deref(),
                self.config.inrou.enabled && !self.config.inrou.proxy_only,
            )?;
            (
                bundle_registry,
                initial_snapshot,
                inrou_host_capability_refresh,
                inrou_placement_reconcile_needed,
            )
        };
        self.refresh_local_inrou_host_capability_if_needed(inrou_host_capability_refresh);
        self.request_inrou_placement_reconcile_if_needed(inrou_placement_reconcile_needed);

        {
            let view = self.state.view();
            self.write_service_materializations(&initial_snapshot, &bundle_registry, &view)?;
            self.write_apartment_materializations(&initial_snapshot, &view)?;
        }
        self.prune_stale_service_materializations(&initial_snapshot)?;
        self.prune_stale_secret_materializations(&initial_snapshot)?;
        self.prune_stale_apartment_materializations(&initial_snapshot)?;
        {
            let view = self.state.view();
            self.import_hf_sources(&view, &initial_snapshot)?;
        }
        {
            let view = self.state.view();
            self.probe_local_hf_execution_hosts(&view, &initial_snapshot);
        }
        {
            let view = self.state.view();
            self.hydrate_missing_artifacts(&view, &initial_snapshot, &bundle_registry)?;
        }
        {
            let view = self.state.view();
            self.reconcile_hosted_http_workers(&view, &initial_snapshot, &bundle_registry)?;
        }
        {
            let view = self.state.view();
            self.enforce_cache_budgets(&view, &initial_snapshot)?;
        }
        let snapshot = {
            let view = self.state.view();
            build_runtime_snapshot(
                &view,
                &bundle_registry,
                &self.config.state_dir,
                self.artifacts_root(),
                &self.config.cache_budgets,
                self.config.local_validator_account_id.as_ref(),
                self.config.local_peer_id.as_deref(),
                self.config.inrou.enabled && !self.config.inrou.proxy_only,
            )?
        };
        self.prune_stale_hf_local_workers(&snapshot);
        {
            let view = self.state.view();
            self.submit_http_service_runtime_state_updates(&view, &snapshot, &bundle_registry);
        }
        write_json_atomic(
            &self.config.state_dir.join("runtime_snapshot.json"),
            &snapshot,
        )?;
        *self.snapshot.write() = snapshot;
        Ok(())
    }

    fn submit_http_service_runtime_state_updates(
        &self,
        view: &StateView<'_>,
        snapshot: &SoracloudRuntimeSnapshot,
        bundle_registry: &BTreeMap<(String, String), SoraDeploymentBundleV1>,
    ) {
        let Some(mutation_sink) = self.mutation_sink.as_ref() else {
            return;
        };

        let desired_keys = snapshot
            .services
            .iter()
            .flat_map(|(service_name, versions)| {
                versions
                    .iter()
                    .filter(|(_service_version, plan)| {
                        plan.runtime == SoraContainerRuntimeV1::Inrou
                    })
                    .flat_map(move |(service_version, plan)| {
                        plan.local_replicas.iter().map(move |replica| {
                            (
                                service_name.clone(),
                                service_version.clone(),
                                replica.replica_slot,
                            )
                        })
                    })
            })
            .collect::<BTreeSet<_>>();

        let clearable_keys = match (
            self.config.local_validator_account_id.as_ref(),
            self.config.local_peer_id.as_deref(),
        ) {
            (Some(local_validator_account_id), Some(local_peer_id)) => view
                .world()
                .soracloud_inrou_replica_runtime()
                .iter()
                .filter_map(|((service_name, service_version, replica_slot), state)| {
                    if &state.validator_account_id != local_validator_account_id
                        || state.peer_id != local_peer_id
                    {
                        return None;
                    }
                    let replica_slot = replica_slot.parse::<u16>().ok()?;
                    let key = (service_name.clone(), service_version.clone(), replica_slot);
                    (!desired_keys.contains(&key)).then_some(key)
                })
                .collect::<BTreeSet<_>>(),
            _ => BTreeSet::new(),
        };

        let tracked_keys = desired_keys
            .iter()
            .cloned()
            .chain(clearable_keys.iter().cloned())
            .collect::<BTreeSet<_>>();
        self.last_runtime_state_submission_commitments
            .lock()
            .retain(|key, _commitment| tracked_keys.contains(key));

        for (service_name, service_version, replica_slot) in clearable_keys {
            let commitment = Hash::new(Encode::encode(&(
                "soracloud:inrou-runtime-clear:v1",
                service_name.as_str(),
                service_version.as_str(),
                replica_slot,
            )));
            let key = (service_name.clone(), service_version.clone(), replica_slot);
            if self
                .last_runtime_state_submission_commitments
                .lock()
                .get(&key)
                .is_some_and(|previous| *previous == commitment)
            {
                continue;
            }
            let service_name_id = match Name::from_str(&service_name) {
                Ok(name) => name,
                Err(error) => {
                    iroha_logger::warn!(
                        ?error,
                        service_name = %service_name,
                        service_version = %service_version,
                        replica_slot,
                        "failed to parse Soracloud service name while clearing authoritative Inrou replica runtime state"
                    );
                    continue;
                }
            };
            let instruction =
                InstructionBox::from(isi::soracloud::ClearSoracloudInrouReplicaRuntimeState {
                    service_name: service_name_id,
                    service_version: service_version.clone(),
                    replica_slot,
                });
            if let Err(error) = mutation_sink.submit_instruction(
                instruction,
                "/internal/soracloud/runtime/inrou-replica-runtime-state-clear",
            ) {
                iroha_logger::warn!(
                    ?error,
                    service_name = %service_name,
                    service_version = %service_version,
                    replica_slot,
                    "failed to clear authoritative Inrou replica runtime state from embedded runtime manager"
                );
                continue;
            }
            self.last_runtime_state_submission_commitments
                .lock()
                .insert(key, commitment);
        }

        for (service_name, versions) in &snapshot.services {
            for (service_version, plan) in versions {
                if plan.runtime != SoraContainerRuntimeV1::Inrou || plan.local_replicas.is_empty() {
                    continue;
                }
                let Some(bundle) =
                    bundle_registry.get(&(service_name.clone(), service_version.clone()))
                else {
                    continue;
                };
                let service_name_id = match Name::from_str(service_name) {
                    Ok(name) => name,
                    Err(error) => {
                        iroha_logger::warn!(
                            ?error,
                            service_name = %service_name,
                            service_version = %service_version,
                            "failed to parse Soracloud service name while submitting authoritative Inrou replica runtime state"
                        );
                        continue;
                    }
                };

                for replica in &plan.local_replicas {
                    let Some(assignment) =
                        view.world()
                            .soracloud_inrou_service_placements()
                            .get(&(service_name.clone(), service_version.clone()))
                            .and_then(|record| {
                                record.placements.iter().find(|placement| {
                                    placement.replica_slot == replica.replica_slot
                                })
                            })
                    else {
                        continue;
                    };
                    let authoritative_state =
                        view.world().soracloud_inrou_replica_runtime().get(&(
                            service_name.clone(),
                            service_version.clone(),
                            replica.replica_slot.to_string(),
                        ));
                    let desired_state = SoraInrouReplicaRuntimeStateV1 {
                        schema_version: SORA_INROU_REPLICA_RUNTIME_STATE_VERSION_V1,
                        service_name: service_name_id.clone(),
                        service_version: service_version.clone(),
                        replica_slot: replica.replica_slot,
                        validator_account_id: assignment.validator_account_id.clone(),
                        peer_id: assignment.peer_id.clone(),
                        selected_backend: assignment.selected_backend,
                        selected_guest_isa: assignment.selected_guest_isa,
                        health_status: replica.health_status,
                        load_factor_bps: plan.load_factor_bps,
                        materialized_bundle_hash: bundle.container.bundle_hash,
                        accounted_egress_bytes: 0,
                        pending_mailbox_message_count: 0,
                        last_receipt_id: authoritative_state
                            .and_then(|state| state.last_receipt_id),
                        updated_at_ms: soracloud_runtime_observed_at_ms(),
                        last_error: replica.last_error.clone(),
                    };
                    if authoritative_state.is_some_and(|state| {
                        inrou_runtime_state_matches_authoritative_snapshot(state, &desired_state)
                    }) {
                        self.last_runtime_state_submission_commitments
                            .lock()
                            .remove(&(
                                service_name.clone(),
                                service_version.clone(),
                                replica.replica_slot,
                            ));
                        continue;
                    }

                    let commitment = inrou_runtime_state_submission_commitment(&desired_state);
                    let key = (
                        service_name.clone(),
                        service_version.clone(),
                        replica.replica_slot,
                    );
                    if authoritative_state.is_some()
                        && self
                            .last_runtime_state_submission_commitments
                            .lock()
                            .get(&key)
                            .is_some_and(|previous| *previous == commitment)
                    {
                        continue;
                    }

                    let instruction = InstructionBox::from(
                        isi::soracloud::SetSoracloudInrouReplicaRuntimeState {
                            state: desired_state,
                        },
                    );
                    if let Err(error) = mutation_sink.submit_instruction(
                        instruction,
                        "/internal/soracloud/runtime/inrou-replica-runtime-state",
                    ) {
                        iroha_logger::warn!(
                            ?error,
                            service_name = %service_name,
                            service_version = %service_version,
                            replica_slot = replica.replica_slot,
                            "failed to submit authoritative Inrou replica runtime state update from embedded runtime manager"
                        );
                        continue;
                    }
                    self.last_runtime_state_submission_commitments
                        .lock()
                        .insert(key, commitment);
                }
            }
        }
    }

    fn authoritative_service_lease_egress_bytes(
        &self,
        view: &StateView<'_>,
        service_name: &str,
        service_version: &str,
    ) -> Option<u64> {
        let service_name = Name::from_str(service_name).ok()?;
        view.world()
            .soracloud_service_deployments()
            .get(&service_name)
            .filter(|deployment| deployment.current_service_version == service_version)
            .and_then(|deployment| deployment.service_lease.as_ref())
            .map(|lease| lease.accounted_egress_bytes)
    }

    fn submit_http_service_lease_usage_update(
        &self,
        view: &StateView<'_>,
        service_name: &str,
        service_version: &str,
        accounted_egress_bytes: u64,
    ) {
        let Some(mutation_sink) = self.mutation_sink.as_ref() else {
            return;
        };
        let key = (service_name.to_owned(), service_version.to_owned());
        let authoritative_accounted_egress_bytes =
            self.authoritative_service_lease_egress_bytes(view, service_name, service_version);
        if authoritative_accounted_egress_bytes == Some(accounted_egress_bytes) {
            self.last_service_lease_usage_submission_bytes
                .lock()
                .remove(&key);
            return;
        }
        if self
            .last_service_lease_usage_submission_bytes
            .lock()
            .get(&key)
            .is_some_and(|previous| *previous == accounted_egress_bytes)
        {
            return;
        }

        let service_name_id = match Name::from_str(service_name) {
            Ok(name) => name,
            Err(error) => {
                iroha_logger::warn!(
                    ?error,
                    service_name = %service_name,
                    service_version = %service_version,
                    "failed to parse Soracloud service name while submitting authoritative lease usage"
                );
                return;
            }
        };
        let instruction = InstructionBox::from(isi::soracloud::ReportSoracloudServiceLeaseUsage {
            service_name: service_name_id,
            active_service_version: service_version.to_owned(),
            accounted_egress_bytes,
        });
        if let Err(error) = mutation_sink.submit_instruction(
            instruction,
            "/internal/soracloud/runtime/service-lease-usage",
        ) {
            iroha_logger::warn!(
                ?error,
                service_name = %service_name,
                service_version = %service_version,
                accounted_egress_bytes,
                "failed to submit authoritative Soracloud service lease usage update from embedded runtime manager"
            );
            return;
        }
        self.last_service_lease_usage_submission_bytes
            .lock()
            .insert(key, accounted_egress_bytes);
    }

    fn report_local_model_host_advert_contradictions(&self, view: &StateView<'_>) {
        let Some(validator_account_id) = self.config.local_validator_account_id.as_ref() else {
            return;
        };
        let Some(local_peer_id) = self.config.local_peer_id.as_deref() else {
            return;
        };
        let Some(capability) = view
            .world()
            .soracloud_model_host_capabilities()
            .get(validator_account_id)
        else {
            return;
        };
        if capability.peer_id == local_peer_id {
            return;
        }
        self.host_violation_reporter.report(
            view,
            validator_account_id,
            SoraModelHostViolationKindV1::AdvertContradiction,
            None,
            Some(format!(
                "local runtime peer id `{local_peer_id}` does not match the authoritative model-host advert peer id `{}` for validator `{validator_account_id}`",
                capability.peer_id
            )),
        );
    }

    fn build_local_inrou_host_capability_record(
        &self,
        now_ms: u64,
    ) -> Option<(SoraInrouHostCapabilityRecordV1, bool)> {
        if !self.config.inrou.enabled {
            return None;
        }
        let validator_account_id = self.config.local_validator_account_id.as_ref()?;
        let peer_id = self.config.local_peer_id.as_deref()?;
        let discovered_backends = supported_inrou_backends_for_host();
        let auto_proxy_only = !self.config.inrou.proxy_only && discovered_backends.is_empty();
        let proxy_only = self.config.inrou.proxy_only || auto_proxy_only;
        let supported_backends = if discovered_backends.is_empty() {
            default_zero_capacity_inrou_backends()
        } else {
            discovered_backends
        };
        let supported_guest_isas = BTreeSet::from([current_host_inrou_guest_isa()]);
        let desired_expiry_ms = desired_inrou_host_heartbeat_expiry_ms(now_ms, &self.config);

        Some((
            SoraInrouHostCapabilityRecordV1 {
                schema_version: SORA_INROU_HOST_CAPABILITY_RECORD_VERSION_V1,
                validator_account_id: validator_account_id.clone(),
                peer_id: peer_id.to_owned(),
                supported_backends,
                supported_guest_isas,
                max_hosted_replica_capacity: if proxy_only {
                    0
                } else {
                    u16::try_from(self.config.inrou.max_concurrent_vms.get()).unwrap_or(u16::MAX)
                },
                max_cpu_millis: if proxy_only { 0 } else { u32::MAX },
                max_memory_bytes: if proxy_only { 0 } else { u64::MAX },
                max_storage_bytes: if proxy_only { 0 } else { u64::MAX },
                proxy_only,
                geography_tags: Default::default(),
                observed_latency_ms: None,
                advertised_at_ms: now_ms,
                heartbeat_expires_at_ms: desired_expiry_ms,
            },
            auto_proxy_only,
        ))
    }

    fn local_inrou_host_advert_attempt_allowed(&self, now_ms: u64) -> bool {
        let mut last_attempt_ms = self.last_inrou_host_advert_attempt_ms.lock();
        if let Some(previous_attempt_ms) = *last_attempt_ms
            && now_ms.saturating_sub(previous_attempt_ms) < INROU_HOST_ADVERT_ATTEMPT_COOLDOWN_MS
        {
            return false;
        }
        *last_attempt_ms = Some(now_ms);
        true
    }

    fn pending_inrou_host_capability_advert_suppresses(
        &self,
        desired: &SoraInrouHostCapabilityRecordV1,
        now_ms: u64,
    ) -> bool {
        self.pending_inrou_host_capability_advert
            .lock()
            .as_ref()
            .is_some_and(|pending| {
                inrou_host_capability_matches(pending, desired)
                    && pending.is_active_at(now_ms)
                    && !inrou_host_heartbeat_refresh_due(pending, now_ms, &self.config)
            })
    }

    fn remember_pending_inrou_host_capability_advert(
        &self,
        desired: &SoraInrouHostCapabilityRecordV1,
    ) {
        *self.pending_inrou_host_capability_advert.lock() = Some(desired.clone());
    }

    fn clear_pending_inrou_host_capability_advert(&self) {
        *self.pending_inrou_host_capability_advert.lock() = None;
    }

    fn local_inrou_placement_reconcile_attempt_allowed(&self, now_ms: u64) -> bool {
        let mut last_attempt_ms = self.last_inrou_placement_reconcile_attempt_ms.lock();
        if let Some(previous_attempt_ms) = *last_attempt_ms
            && now_ms.saturating_sub(previous_attempt_ms)
                < INROU_PLACEMENT_RECONCILE_ATTEMPT_COOLDOWN_MS
        {
            return false;
        }
        *last_attempt_ms = Some(now_ms);
        true
    }

    fn local_inrou_host_capability_refresh_candidate(
        &self,
        view: &StateView<'_>,
    ) -> Option<(SoraInrouHostCapabilityRecordV1, bool)> {
        let now_ms = soracloud_runtime_observed_at_ms();
        let Some((desired, auto_proxy_only)) =
            self.build_local_inrou_host_capability_record(now_ms)
        else {
            return None;
        };
        let authoritative = view
            .world()
            .soracloud_inrou_host_capabilities()
            .get(&desired.validator_account_id);
        let needs_refresh =
            inrou_host_capability_refresh_needed(authoritative, &desired, now_ms, &self.config);
        if !needs_refresh {
            self.clear_pending_inrou_host_capability_advert();
            return None;
        }
        Some((desired, auto_proxy_only))
    }

    fn refresh_local_inrou_host_capability_if_needed(
        &self,
        refresh: Option<(SoraInrouHostCapabilityRecordV1, bool)>,
    ) {
        let Some(mutation_sink) = self.mutation_sink.as_ref() else {
            return;
        };
        let Some((desired, auto_proxy_only)) = refresh else {
            return;
        };
        let now_ms = soracloud_runtime_observed_at_ms();
        if self.pending_inrou_host_capability_advert_suppresses(&desired, now_ms) {
            return;
        }
        if !self.local_inrou_host_advert_attempt_allowed(now_ms) {
            return;
        }
        if !should_submit_local_inrou_host_capability(auto_proxy_only) {
            iroha_logger::warn!(
                validator_account_id = %desired.validator_account_id,
                peer_id = %desired.peer_id,
                "Inrou backend support is unavailable on this host; suppressing zero-capacity host advert"
            );
            return;
        }
        if let Err(error) = mutation_sink.submit_inrou_host_capability(&desired) {
            iroha_logger::warn!(
                ?error,
                validator_account_id = %desired.validator_account_id,
                peer_id = %desired.peer_id,
                "failed to submit authoritative Inrou host capability advert from embedded runtime manager"
            );
            return;
        }
        self.remember_pending_inrou_host_capability_advert(&desired);
    }

    fn inrou_placement_reconcile_needed(
        &self,
        view: &StateView<'_>,
        bundle_registry: &BTreeMap<(String, String), SoraDeploymentBundleV1>,
    ) -> Result<bool, NumericOperationError> {
        let world = view.world();
        let current_sequence = current_soracloud_service_sequence(world);
        let now_ms = soracloud_runtime_observed_at_ms();
        let mut desired_records = BTreeMap::<(String, String), u16>::new();

        for (service_name, deployment) in world.soracloud_service_deployments().iter() {
            if !deployment.hosted_service_lease_active_at(current_sequence)? {
                continue;
            }

            let mut active_versions = vec![deployment.current_service_version.clone()];
            if let Some(rollout) = deployment.active_rollout.as_ref()
                && rollout.traffic_percent > 0
                && rollout.candidate_version != deployment.current_service_version
            {
                active_versions.push(rollout.candidate_version.clone());
            }

            for service_version in active_versions {
                let Some(bundle) = bundle_registry
                    .get(&(service_name.as_ref().to_owned(), service_version.clone()))
                else {
                    continue;
                };
                if bundle.container.runtime != SoraContainerRuntimeV1::Inrou
                    || bundle.service.execution_plane
                        != iroha_data_model::soracloud::SoraServiceExecutionPlaneV1::HttpService
                {
                    continue;
                }

                let key = (service_name.as_ref().to_owned(), service_version.clone());
                desired_records.insert(key.clone(), bundle.service.replicas.get());
                let Some(record) = world.soracloud_inrou_service_placements().get(&key) else {
                    return Ok(true);
                };
                if record.desired_replica_count != bundle.service.replicas.get()
                    || record.placements.len() > usize::from(record.desired_replica_count)
                {
                    return Ok(true);
                }
                for placement in &record.placements {
                    let Some(capability) = world
                        .soracloud_inrou_host_capabilities()
                        .get(&placement.validator_account_id)
                    else {
                        return Ok(true);
                    };
                    if !capability.can_host_replicas_at(now_ms)
                        || capability.peer_id != placement.peer_id
                        || !capability
                            .supported_backends
                            .contains(&placement.selected_backend)
                        || !capability
                            .supported_guest_isas
                            .contains(&placement.selected_guest_isa)
                    {
                        return Ok(true);
                    }
                }
            }
        }

        Ok(world
            .soracloud_inrou_service_placements()
            .iter()
            .any(|(key, record)| {
                desired_records
                    .get(key)
                    .is_none_or(|desired_replica_count| {
                        *desired_replica_count != record.desired_replica_count
                    })
            }))
    }

    fn request_inrou_placement_reconcile_if_needed(&self, needed: bool) {
        let Some(mutation_sink) = self.mutation_sink.as_ref() else {
            return;
        };
        if !needed {
            return;
        }
        let now_ms = soracloud_runtime_observed_at_ms();
        if !self.local_inrou_placement_reconcile_attempt_allowed(now_ms) {
            return;
        }
        if let Err(error) = mutation_sink.submit_inrou_placement_reconcile() {
            iroha_logger::warn!(
                ?error,
                "failed to submit authoritative Inrou placement reconciliation request from embedded runtime manager"
            );
        }
    }

    fn runtime_snapshot_path(&self) -> PathBuf {
        self.config.state_dir.join("runtime_snapshot.json")
    }

    fn restore_persisted_snapshot(&self) -> eyre::Result<bool> {
        let path = self.runtime_snapshot_path();
        let Some(snapshot) = read_json_optional::<SoracloudRuntimeSnapshot>(&path)
            .wrap_err_with(|| format!("read {}", path.display()))?
        else {
            return Ok(false);
        };
        *self.snapshot.write() = snapshot;
        Ok(true)
    }

    fn prune_stale_hf_local_workers(&self, snapshot: &SoracloudRuntimeSnapshot) {
        let active_sources = snapshot.hf_sources.keys().cloned().collect::<BTreeSet<_>>();
        let stale_workers = {
            let mut workers = self.hf_local_workers.lock();
            let stale_source_ids = workers
                .keys()
                .filter(|source_id| !active_sources.contains(*source_id))
                .cloned()
                .collect::<Vec<_>>();
            stale_source_ids
                .into_iter()
                .filter_map(|source_id| workers.remove(&source_id))
                .collect::<Vec<_>>()
        };
        for worker in stale_workers {
            worker.lock().stop();
        }
    }

    fn desired_hosted_http_worker_keys(
        &self,
        snapshot: &SoracloudRuntimeSnapshot,
    ) -> BTreeSet<(String, String, u16)> {
        snapshot
            .services
            .iter()
            .flat_map(|(service_name, versions)| {
                versions
                    .iter()
                    .filter(|(_service_version, plan)| {
                        plan.runtime == SoraContainerRuntimeV1::Inrou
                            && plan.process_generation.is_some()
                    })
                    .flat_map(move |(service_version, plan)| {
                        plan.local_replica_slots
                            .iter()
                            .copied()
                            .map(move |replica_slot| {
                                (service_name.clone(), service_version.clone(), replica_slot)
                            })
                    })
            })
            .collect()
    }

    fn reconcile_hosted_http_workers(
        &self,
        view: &StateView<'_>,
        snapshot: &SoracloudRuntimeSnapshot,
        bundle_registry: &BTreeMap<(String, String), SoraDeploymentBundleV1>,
    ) -> eyre::Result<()> {
        let desired_keys = self.desired_hosted_http_worker_keys(snapshot);
        let desired_revision_keys = desired_keys
            .iter()
            .map(|(service_name, service_version, _replica_slot)| {
                (service_name.clone(), service_version.clone())
            })
            .collect::<BTreeSet<_>>();
        self.last_service_lease_usage_submission_bytes
            .lock()
            .retain(|key, _accounted_egress_bytes| desired_revision_keys.contains(key));
        let stale_workers = {
            let mut workers = self.hosted_http_workers.lock();
            let stale_keys = workers
                .keys()
                .filter(|key| !desired_keys.contains(*key))
                .cloned()
                .collect::<Vec<_>>();
            stale_keys
                .into_iter()
                .filter_map(|key| workers.remove(&key))
                .collect::<Vec<_>>()
        };
        for worker in stale_workers {
            worker.lock().stop();
        }

        let max_inrou_instances = self.hosted_http_concurrency_limit();
        let mut running_processes = {
            let workers = self.hosted_http_workers.lock();
            workers.len()
        };

        for (service_name, versions) in &snapshot.services {
            let mut hosted_http_versions = versions
                .iter()
                .filter(|(_service_version, plan)| {
                    plan.runtime == SoraContainerRuntimeV1::Inrou
                        && plan.process_generation.is_some()
                })
                .collect::<Vec<_>>();
            hosted_http_versions.sort_by_key(|(_service_version, plan)| match plan.role {
                SoracloudRuntimeRevisionRole::Active => 0u8,
                SoracloudRuntimeRevisionRole::CanaryCandidate => 1u8,
            });

            for (service_version, plan) in hosted_http_versions {
                let Some(bundle) =
                    bundle_registry.get(&(service_name.clone(), service_version.clone()))
                else {
                    continue;
                };
                let runtime_label = "inrou";
                let process_generation = plan.process_generation.unwrap_or_default();
                let service_data_dir =
                    build_native_service_data_dir(&self.config.state_dir, service_name);
                let authoritative_lease_egress_bytes = self
                    .authoritative_service_lease_egress_bytes(view, service_name, service_version)
                    .unwrap_or_default();
                let revision_lease_accounting_offset_bytes = authoritative_lease_egress_bytes.max(
                    self.last_service_lease_usage_submission_bytes
                        .lock()
                        .get(&(service_name.clone(), service_version.clone()))
                        .copied()
                        .unwrap_or_default(),
                );
                let mut replica_runtime_states = Vec::with_capacity(plan.local_replica_slots.len());
                let mut replica_accounted_egress_bytes =
                    Vec::with_capacity(plan.local_replica_slots.len());

                for replica_slot in plan.local_replica_slots.iter().copied() {
                    let replica_plan = project_hosted_http_replica_plan(plan, replica_slot);
                    let cache_key = HostedHttpWorkerCacheKey {
                        runtime: bundle.container.runtime,
                        backend: plan.inrou.as_ref().map(|inrou| inrou.selected_backend),
                        guest_isa: plan.inrou.as_ref().map(|inrou| inrou.selected_guest_isa),
                        service_name: service_name.clone(),
                        service_version: service_version.clone(),
                        replica_slot,
                        bundle_hash: plan.bundle_hash.clone(),
                        bundle_path: plan.bundle_path.clone(),
                        entrypoint: plan.entrypoint.clone(),
                        process_generation,
                        args: bundle.container.args.clone(),
                        effective_env: replica_plan.effective_env.clone(),
                        healthcheck_path: bundle.container.lifecycle.healthcheck_path.clone(),
                        service_data_dir: service_data_dir.clone(),
                    };
                    let mut persist_replica =
                        |health_status,
                         listen_base_url,
                         pid,
                         accounted_egress_bytes,
                         last_error| {
                            replica_runtime_states.push(persist_hosted_http_replica_runtime_state(
                                Path::new(&replica_plan.materialization_dir),
                                service_name,
                                service_version,
                                process_generation,
                                replica_slot,
                                health_status,
                                listen_base_url,
                                pid,
                                accounted_egress_bytes,
                                last_error,
                            )?);
                            replica_accounted_egress_bytes.push(accounted_egress_bytes);
                            Ok::<_, eyre::Report>(())
                        };
                    let key = (service_name.clone(), service_version.clone(), replica_slot);
                    let existing_worker = {
                        let workers = self.hosted_http_workers.lock();
                        workers.get(&key).cloned()
                    };

                    if let Some(worker) = existing_worker {
                        let mut guard = worker.lock();
                        let current_accounted_egress_bytes = guard.accounted_egress_bytes();
                        let exited = match guard.try_wait() {
                            Ok(Some(status)) => {
                                Some(format!("{runtime_label} exited with status {status}"))
                            }
                            Ok(None) => None,
                            Err(error) => {
                                Some(format!("failed to poll {runtime_label} status: {error}"))
                            }
                        };
                        let same_cache_key = guard.cache_key == cache_key;
                        if exited.is_none() && same_cache_key {
                            let health = probe_hosted_http_health(
                                &guard.listen_base_url,
                                guard.cache_key.healthcheck_path.as_deref(),
                            );
                            let (health_status, last_error) = match health {
                                Ok(()) => (SoraServiceHealthStatusV1::Healthy, None),
                                Err(error) => (
                                    SoraServiceHealthStatusV1::Degraded,
                                    Some(runtime_error_summary(&error)),
                                ),
                            };
                            let accounted_egress_bytes = current_accounted_egress_bytes
                                .unwrap_or(revision_lease_accounting_offset_bytes);
                            persist_replica(
                                health_status,
                                Some(&guard.listen_base_url),
                                guard.pid(),
                                accounted_egress_bytes,
                                last_error,
                            )?;
                            continue;
                        }
                        let accounted_egress_bytes = current_accounted_egress_bytes
                            .unwrap_or(revision_lease_accounting_offset_bytes);
                        guard.stop();
                        drop(guard);
                        let removed = self.hosted_http_workers.lock().remove(&key);
                        if removed.is_some() && running_processes > 0 {
                            running_processes = running_processes.saturating_sub(1);
                        }
                        if !replica_plan.bundle_available_locally {
                            persist_replica(
                                SoraServiceHealthStatusV1::Hydrating,
                                None,
                                None,
                                accounted_egress_bytes,
                                Some(format!("{runtime_label} bundle is still hydrating")),
                            )?;
                            continue;
                        }
                        if running_processes >= max_inrou_instances {
                            persist_replica(
                                SoraServiceHealthStatusV1::Degraded,
                                None,
                                None,
                                accounted_egress_bytes,
                                Some(format!(
                                    "{runtime_label} concurrency limit {max_inrou_instances} is already exhausted"
                                )),
                            )?;
                            continue;
                        }
                    } else if !replica_plan.bundle_available_locally {
                        persist_replica(
                            SoraServiceHealthStatusV1::Hydrating,
                            None,
                            None,
                            revision_lease_accounting_offset_bytes,
                            Some(format!("{runtime_label} bundle is still hydrating")),
                        )?;
                        continue;
                    } else if running_processes >= max_inrou_instances {
                        persist_replica(
                            SoraServiceHealthStatusV1::Degraded,
                            None,
                            None,
                            revision_lease_accounting_offset_bytes,
                            Some(format!(
                                "{runtime_label} concurrency limit {max_inrou_instances} is already exhausted"
                            )),
                        )?;
                        continue;
                    }

                    let worker = match self
                        .start_hosted_http_worker(
                            &replica_plan,
                            bundle,
                            cache_key.clone(),
                            revision_lease_accounting_offset_bytes,
                        )
                        .wrap_err_with(|| {
                            format!(
                                "start {runtime_label} Soracloud service `{service_name}` revision `{service_version}` replica {replica_slot}"
                            )
                        }) {
                        Ok(worker) => worker,
                        Err(error) => {
                            iroha_logger::warn!(
                                ?error,
                                service_name = %service_name,
                                service_version = %service_version,
                                replica_slot,
                                runtime = runtime_label,
                                "failed to start hosted Soracloud HTTP service replica"
                            );
                            persist_replica(
                                SoraServiceHealthStatusV1::Degraded,
                                None,
                                None,
                                revision_lease_accounting_offset_bytes,
                                Some(runtime_error_summary(&error)),
                            )?;
                            continue;
                        }
                    };
                    let accounted_egress_bytes = worker
                        .accounted_egress_bytes()
                        .unwrap_or(revision_lease_accounting_offset_bytes);
                    persist_replica(
                        SoraServiceHealthStatusV1::Healthy,
                        Some(&worker.listen_base_url),
                        worker.pid(),
                        accounted_egress_bytes,
                        None,
                    )?;
                    self.hosted_http_workers
                        .lock()
                        .insert(key, Arc::new(Mutex::new(worker)));
                    running_processes = running_processes.saturating_add(1);
                }

                let accounted_egress_bytes = aggregate_hosted_http_revision_accounted_egress_bytes(
                    revision_lease_accounting_offset_bytes,
                    &replica_accounted_egress_bytes,
                );
                let revision_listen_base_url =
                    aggregate_hosted_http_revision_listener(&replica_runtime_states)
                        .map(ToOwned::to_owned);
                let revision_pid = aggregate_hosted_http_revision_pid(&replica_runtime_states);
                let revision_last_error =
                    aggregate_hosted_http_revision_last_error(&replica_runtime_states);
                write_hosted_http_runtime_state(
                    &PathBuf::from(&plan.materialization_dir),
                    service_name,
                    service_version,
                    process_generation,
                    aggregate_hosted_http_revision_health_status(&replica_runtime_states),
                    revision_listen_base_url.as_deref(),
                    revision_pid,
                    accounted_egress_bytes,
                    revision_last_error,
                    replica_runtime_states,
                )?;
                self.submit_http_service_lease_usage_update(
                    view,
                    service_name,
                    service_version,
                    accounted_egress_bytes,
                );
            }
        }

        Ok(())
    }

    fn start_hosted_http_worker(
        &self,
        plan: &SoracloudRuntimeServicePlan,
        bundle: &SoraDeploymentBundleV1,
        cache_key: HostedHttpWorkerCacheKey,
        egress_accounting_offset_bytes: u64,
    ) -> eyre::Result<HostedHttpWorker> {
        if cache_key.runtime != SoraContainerRuntimeV1::Inrou {
            eyre::bail!(
                "unsupported hosted HTTP runtime {:?}; Soracloud hosted HTTP services must use `Inrou`",
                cache_key.runtime
            );
        }
        self.start_inrou_worker(plan, bundle, cache_key, egress_accounting_offset_bytes)
    }

    fn start_inrou_worker(
        &self,
        plan: &SoracloudRuntimeServicePlan,
        bundle: &SoraDeploymentBundleV1,
        cache_key: HostedHttpWorkerCacheKey,
        egress_accounting_offset_bytes: u64,
    ) -> eyre::Result<HostedHttpWorker> {
        let selected_backend = plan
            .inrou
            .as_ref()
            .map(|inrou| inrou.selected_backend)
            .ok_or_else(|| eyre::eyre!("Inrou runtime requires a local runtime Inrou plan"))?;
        match selected_backend {
            SoraInrouRuntimeBackendV1::FirecrackerKvm => {
                #[cfg(target_os = "linux")]
                {
                    self.start_inrou_worker_linux(
                        plan,
                        bundle,
                        cache_key,
                        egress_accounting_offset_bytes,
                    )
                }
                #[cfg(not(target_os = "linux"))]
                {
                    let _ = (plan, bundle, cache_key, egress_accounting_offset_bytes);
                    eyre::bail!("Inrou Firecracker/KVM execution is only available on Linux hosts");
                }
            }
            SoraInrouRuntimeBackendV1::PortableVm => self.start_inrou_worker_portable(
                plan,
                bundle,
                cache_key,
                egress_accounting_offset_bytes,
            ),
        }
    }

    fn prepare_inrou_worker(
        &self,
        plan: &SoracloudRuntimeServicePlan,
        bundle: &SoraDeploymentBundleV1,
        inrou: &SoracloudRuntimeInrouPlan,
    ) -> eyre::Result<PreparedInrouWorker> {
        let materialization_dir = PathBuf::from(&plan.materialization_dir);
        fs::create_dir_all(&materialization_dir)
            .wrap_err_with(|| format!("create {}", materialization_dir.display()))?;
        for volume in &plan.lease_volumes {
            let volume_dir = PathBuf::from(&volume.local_materialization_dir);
            fs::create_dir_all(&volume_dir)
                .wrap_err_with(|| format!("create {}", volume_dir.display()))?;
        }

        let archive_limits = inrou_bundle_archive_limits(
            &self.config.inrou,
            self.config.cache_budgets.bundle_bytes.get(),
        );
        let bundle_root = materialization_dir.join("inrou_bundle");
        ensure_native_bundle_extracted(
            &PathBuf::from(&plan.bundle_cache_path),
            bundle.container.bundle_hash,
            &bundle_root,
            &bundle.container.entrypoint,
            archive_limits,
        )?;
        self.hydrate_published_inrou_guest_image_artifact(&bundle_root, bundle, inrou)?;
        ensure_inrou_entrypoint_present(&bundle_root, &bundle.container.entrypoint)?;
        let kernel_image_path =
            resolve_inrou_bundle_member_path(&bundle_root, &inrou.kernel_image_path)?;
        let base_rootfs_image_path =
            resolve_inrou_bundle_member_path(&bundle_root, &inrou.rootfs_image_path)?;
        let initrd_image_path = inrou
            .initrd_image_path
            .as_ref()
            .map(|path| resolve_inrou_bundle_member_path(&bundle_root, path))
            .transpose()?;
        let bootstrap_user_data = inrou
            .bootstrap_user_data_path
            .as_ref()
            .map(|path| {
                fs::read_to_string(resolve_inrou_bundle_member_path(&bundle_root, path)?)
                    .wrap_err("read Inrou bootstrap user-data overlay")
            })
            .transpose()?;
        let guest_port = bundle
            .service
            .route
            .as_ref()
            .ok_or_else(|| eyre::eyre!("Inrou service requires a route"))?
            .service_port
            .get();
        let stdout_log_path = materialization_dir.join("inrou.stdout.log");
        let stderr_log_path = materialization_dir.join("inrou.stderr.log");
        let open_log = |path: &Path| {
            fs::OpenOptions::new()
                .create(true)
                .truncate(true)
                .write(true)
                .open(path)
                .wrap_err_with(|| format!("open {}", path.display()))
        };
        Ok(PreparedInrouWorker {
            stdout: open_log(&stdout_log_path)?,
            stderr: open_log(&stderr_log_path)?,
            materialization_dir,
            archive_limits,
            kernel_image_path,
            base_rootfs_image_path,
            initrd_image_path,
            bootstrap_user_data,
            guest_port,
            stderr_log_path,
        })
    }

    fn start_inrou_worker_portable(
        &self,
        plan: &SoracloudRuntimeServicePlan,
        bundle: &SoraDeploymentBundleV1,
        cache_key: HostedHttpWorkerCacheKey,
        egress_accounting_offset_bytes: u64,
    ) -> eyre::Result<HostedHttpWorker> {
        let firewall_plan = inrou_tap_firewall_plan(&bundle.container.capabilities.network)?;
        let inrou = plan
            .inrou
            .as_ref()
            .ok_or_else(|| eyre::eyre!("Inrou runtime requires a local runtime Inrou plan"))?;
        let profile = portable_vm_guest_machine_profile(inrou.selected_guest_isa);
        let qemu = resolve_executable_candidates(profile.emulator_candidates).ok_or_else(|| {
            eyre::eyre!(
                "Inrou PortableVm execution requires one of {:?} on PATH",
                profile.emulator_candidates
            )
        })?;
        let qemu_img = resolve_inrou_qemu_img_executable()
            .ok_or_else(|| eyre::eyre!("Inrou PortableVm execution requires `qemu-img` on PATH"))?;
        let prepared = self.prepare_inrou_worker(plan, bundle, inrou)?;
        let console_log_path = prepared.materialization_dir.join("inrou.console.log");

        let (root_disk_path, root_disk_format) = match plan
            .lease_volumes
            .iter()
            .find(|volume| volume.kind == SoraLeaseVolumeKindV1::PersistentRootLeaseVolume)
        {
            Some(root_volume) => (
                ensure_inrou_portable_root_disk(
                    &qemu_img,
                    &prepared.base_rootfs_image_path,
                    root_volume,
                )
                .wrap_err("prepare Inrou mutable PortableVm root disk")?,
                "qcow2",
            ),
            None => eyre::bail!("Inrou runtime requires one PersistentRootLeaseVolume"),
        };
        let lease_disks = ensure_inrou_portable_lease_disks(&qemu_img, plan)
            .wrap_err("prepare PortableVm lease disks")?;
        let shared_filesystem_mounts = build_inrou_portable_shared_filesystem_mounts(&lease_disks);
        let network_plan = build_portable_vm_network_plan(prepared.guest_port, &firewall_plan)
            .wrap_err("prepare PortableVm user-mode networking")?;
        let hosts_overlay =
            build_portable_vm_allowlist_hosts_overlay(&network_plan.allowlist_hosts);
        let network_config = build_inrou_portable_network_config();
        let portable_bundle_max_bytes = prepared.archive_limits.max_compressed_bytes;
        let (portable_bundle_path, portable_bundle_exact_bytes) =
            stage_portable_vm_bundle_block_device(
                &prepared.materialization_dir,
                &PathBuf::from(&plan.bundle_cache_path),
                bundle.container.bundle_hash,
                portable_bundle_max_bytes,
            )
            .wrap_err("stage verified PortableVm app-bundle block device")?;
        let portable_bundle = PortableVmBundleBinding {
            expected_hash: bundle.container.bundle_hash,
            exact_bytes: portable_bundle_exact_bytes,
            maximum_bytes: portable_bundle_max_bytes,
        };
        let user_data = build_inrou_user_data(
            plan,
            &cache_key,
            prepared.guest_port,
            &shared_filesystem_mounts,
            prepared.bootstrap_user_data.as_deref(),
            hosts_overlay.as_deref(),
            Some(portable_bundle),
        )?;
        let cloud_init_root = write_inrou_cloud_init_documents(
            &prepared.materialization_dir,
            &cache_key,
            &network_config,
            &user_data,
        )
        .wrap_err("write PortableVm cloud-init documents")?;
        let memory_mib = portable_vm_memory_mib(&bundle.container.resources);
        let machine_arg = format!(
            "{},accel={},memory-backend=vmmem",
            profile.machine_type,
            portable_vm_accel()?
        );

        let mut command = Command::new(&qemu);
        command
            .arg("-object")
            .arg(format!(
                "memory-backend-ram,id=vmmem,size={}M,share=on",
                memory_mib
            ))
            .arg("-machine")
            .arg(machine_arg)
            .arg("-cpu")
            .arg("max")
            .arg("-smp")
            .arg(portable_vm_vcpu_count(&bundle.container.resources).to_string())
            .arg("-kernel")
            .arg(&prepared.kernel_image_path);
        if let Some(initrd_image_path) = prepared.initrd_image_path.as_ref() {
            command.arg("-initrd").arg(initrd_image_path);
        }
        command
            .arg("-append")
            .arg(portable_vm_kernel_cmdline(profile))
            .arg("-nodefaults")
            .arg("-no-reboot")
            .arg("-display")
            .arg("none")
            .arg("-monitor")
            .arg("none")
            .arg("-serial")
            .arg(format!("file:{}", console_log_path.display()))
            .arg("-netdev")
            .arg(&network_plan.netdev)
            .arg("-device")
            .arg(format!("{},netdev=net0", profile.net_device))
            .stdout(Stdio::from(prepared.stdout))
            .stderr(Stdio::from(prepared.stderr));

        append_portable_vm_drive(
            &mut command,
            profile,
            "rootfs",
            &root_disk_path,
            root_disk_format,
            false,
            true,
        )
        .wrap_err("attach PortableVm mutable root disk")?;
        append_portable_vm_vvfat_drive(&mut command, profile, &cloud_init_root)
            .wrap_err("attach read-only PortableVm cloud-init seed")?;
        append_portable_vm_drive_with_serial(
            &mut command,
            profile,
            "bundle",
            &portable_bundle_path,
            "raw",
            true,
            false,
            Some(INROU_PORTABLE_BUNDLE_DEVICE_SERIAL),
        )
        .wrap_err("attach read-only PortableVm app-bundle block device")?;
        for (index, disk) in lease_disks.iter().enumerate() {
            append_portable_vm_drive_with_serial(
                &mut command,
                profile,
                &format!("lease{index}"),
                &disk.image_path,
                disk.image_format,
                false,
                true,
                Some(&disk.device_serial),
            )
            .wrap_err_with(|| format!("attach PortableVm lease disk {index}"))?;
        }

        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                return Err(error)
                    .wrap_err_with(|| format!("spawn Inrou PortableVm via {}", qemu.display()));
            }
        };
        let started_at = std::time::Instant::now();
        let startup_grace = self
            .config
            .inrou
            .start_grace
            .max(Duration::from_secs(u64::from(
                bundle.container.lifecycle.start_grace_secs.get(),
            )))
            .max(INROU_PORTABLE_START_GRACE_FLOOR);
        loop {
            if let Some(status) = child
                .try_wait()
                .wrap_err("poll Inrou PortableVm process during startup")?
            {
                let stderr = stderr_log_excerpt(&prepared.stderr_log_path);
                let console = stderr_log_excerpt(&console_log_path);
                eyre::bail!(
                    "Inrou PortableVm process exited during startup with status {status}{}{}",
                    if stderr.is_empty() {
                        String::new()
                    } else {
                        format!(": {stderr}")
                    },
                    if console.is_empty() {
                        String::new()
                    } else {
                        format!("\nserial console:\n{console}")
                    },
                );
            }
            match probe_hosted_http_health(
                &network_plan.listen_base_url,
                bundle.container.lifecycle.healthcheck_path.as_deref(),
            ) {
                Ok(()) => {
                    return Ok(HostedHttpWorker::new(
                        cache_key,
                        child,
                        network_plan.listen_base_url,
                        egress_accounting_offset_bytes,
                        None,
                        prepared.stderr_log_path,
                    ));
                }
                Err(error) if started_at.elapsed() < startup_grace => {
                    let _ = error;
                    thread::sleep(Duration::from_millis(250));
                }
                Err(error) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    let stderr = stderr_log_excerpt(&prepared.stderr_log_path);
                    eyre::bail!(
                        "Inrou PortableVm failed healthcheck during startup: {}{}",
                        error,
                        if stderr.is_empty() {
                            String::new()
                        } else {
                            format!(": {stderr}")
                        }
                    );
                }
            }
        }
    }

    #[cfg(target_os = "linux")]
    fn start_inrou_worker_linux(
        &self,
        plan: &SoracloudRuntimeServicePlan,
        bundle: &SoraDeploymentBundleV1,
        cache_key: HostedHttpWorkerCacheKey,
        egress_accounting_offset_bytes: u64,
    ) -> eyre::Result<HostedHttpWorker> {
        let firewall_plan = inrou_tap_firewall_plan(&bundle.container.capabilities.network)?;
        let inrou = plan
            .inrou
            .as_ref()
            .ok_or_else(|| eyre::eyre!("Inrou runtime requires a local runtime Inrou plan"))?;
        let prepared = self.prepare_inrou_worker(plan, bundle, inrou)?;
        let firecracker = resolve_executable_on_path("firecracker")
            .ok_or_else(|| eyre::eyre!("Inrou runtime requires `firecracker` on PATH"))?;
        let mke2fs = resolve_inrou_mke2fs_executable()
            .ok_or_else(|| eyre::eyre!("Inrou runtime requires `mke2fs` or `mkfs.ext4` on PATH"))?;
        let mut network_attachment =
            setup_inrou_tap_network(&cache_key, &prepared.materialization_dir, firewall_plan)
                .wrap_err("setup Inrou tap network")?;
        let startup_paths = (|| -> eyre::Result<(PathBuf, PathBuf)> {
            let root_disk_path = match plan
                .lease_volumes
                .iter()
                .find(|volume| volume.kind == SoraLeaseVolumeKindV1::PersistentRootLeaseVolume)
            {
                Some(root_volume) => {
                    ensure_inrou_root_disk(&prepared.base_rootfs_image_path, root_volume)
                        .wrap_err("prepare Inrou mutable root disk")?
                }
                None => eyre::bail!("Inrou runtime requires one PersistentRootLeaseVolume"),
            };
            let leasefs_exports =
                ensure_inrou_leasefs_exports(plan).wrap_err("prepare LeaseFs exports")?;
            let shared_filesystem_mounts =
                ensure_inrou_shared_filesystem_mounts(&leasefs_exports, &mut network_attachment)
                    .wrap_err("prepare Inrou shared lease exports")?;
            let seed_image_path = build_inrou_bootstrap_seed(
                &mke2fs,
                &prepared.materialization_dir,
                plan,
                &cache_key,
                prepared.guest_port,
                &network_attachment,
                &shared_filesystem_mounts,
                prepared.bootstrap_user_data.as_deref(),
            )
            .wrap_err("build Inrou bootstrap seed image")?;
            let firecracker_config_path = write_inrou_firecracker_config(
                &prepared.materialization_dir,
                &prepared.kernel_image_path,
                prepared.initrd_image_path.as_deref(),
                &root_disk_path,
                &seed_image_path,
                &network_attachment,
                bundle.container.resources,
            )
            .wrap_err("write Inrou Firecracker config")?;
            let api_socket_path = prepared.materialization_dir.join("firecracker.sock");
            if api_socket_path.exists() {
                fs::remove_file(&api_socket_path)
                    .wrap_err_with(|| format!("remove stale {}", api_socket_path.display()))?;
            }
            Ok((firecracker_config_path, api_socket_path))
        })();
        let (firecracker_config_path, api_socket_path) = match startup_paths {
            Ok(paths) => paths,
            Err(error) => {
                network_attachment.cleanup();
                return Err(error);
            }
        };

        let mut command = Command::new(&firecracker);
        command
            .arg("--api-sock")
            .arg(&api_socket_path)
            .arg("--config-file")
            .arg(&firecracker_config_path)
            .stdout(Stdio::from(prepared.stdout))
            .stderr(Stdio::from(prepared.stderr));
        let mut child = command
            .spawn()
            .wrap_err_with(|| format!("spawn Inrou microVM via {}", firecracker.display()))?;
        let listen_base_url = format!(
            "http://{}:{}",
            network_attachment.guest_ip, prepared.guest_port
        );
        let started_at = std::time::Instant::now();
        loop {
            if let Some(status) = child
                .try_wait()
                .wrap_err("poll Inrou Firecracker process during startup")?
            {
                let stderr = stderr_log_excerpt(&prepared.stderr_log_path);
                network_attachment.cleanup();
                eyre::bail!(
                    "Inrou Firecracker process exited during startup with status {status}{}",
                    if stderr.is_empty() {
                        String::new()
                    } else {
                        format!(": {stderr}")
                    }
                );
            }
            match probe_hosted_http_health(
                &listen_base_url,
                bundle.container.lifecycle.healthcheck_path.as_deref(),
            ) {
                Ok(()) => {
                    return Ok(HostedHttpWorker::new(
                        cache_key,
                        child,
                        listen_base_url,
                        egress_accounting_offset_bytes,
                        Some(HostedHttpWorkerAttachment::FirecrackerKvm(
                            network_attachment,
                        )),
                        prepared.stderr_log_path,
                    ));
                }
                Err(error)
                    if started_at.elapsed()
                        < self
                            .config
                            .inrou
                            .start_grace
                            .max(Duration::from_secs(u64::from(
                                bundle.container.lifecycle.start_grace_secs.get(),
                            ))) =>
                {
                    let _ = error;
                    thread::sleep(Duration::from_millis(250));
                }
                Err(error) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    network_attachment.cleanup();
                    let stderr = stderr_log_excerpt(&prepared.stderr_log_path);
                    eyre::bail!(
                        "Inrou microVM failed healthcheck during startup: {}{}",
                        error,
                        if stderr.is_empty() {
                            String::new()
                        } else {
                            format!(": {stderr}")
                        }
                    );
                }
            }
        }
    }

    fn services_root(&self) -> PathBuf {
        self.config.state_dir.join("services")
    }

    fn apartments_root(&self) -> PathBuf {
        self.config.state_dir.join("apartments")
    }

    fn hosted_http_concurrency_limit(&self) -> usize {
        if !self.config.inrou.enabled || self.config.inrou.proxy_only {
            0
        } else {
            self.config.inrou.max_concurrent_vms.get()
        }
    }

    fn artifacts_root(&self) -> PathBuf {
        self.config.state_dir.join("artifacts")
    }

    fn journals_root(&self) -> PathBuf {
        self.config.state_dir.join("journals")
    }

    fn checkpoints_root(&self) -> PathBuf {
        self.config.state_dir.join("checkpoints")
    }

    fn secrets_root(&self) -> PathBuf {
        self.config.state_dir.join("secrets")
    }

    fn credentials_root(&self) -> PathBuf {
        self.config.state_dir.join("credentials")
    }

    fn hf_sources_root(&self) -> PathBuf {
        self.config.state_dir.join("hf_sources")
    }

    fn service_data_root(&self) -> PathBuf {
        self.config.state_dir.join("service_data")
    }

    fn hf_source_root(&self, source_id: &str) -> PathBuf {
        self.hf_sources_root()
            .join(sanitize_path_component(source_id))
    }

    fn write_service_materializations(
        &self,
        snapshot: &SoracloudRuntimeSnapshot,
        bundle_registry: &BTreeMap<(String, String), SoraDeploymentBundleV1>,
        view: &StateView<'_>,
    ) -> eyre::Result<()> {
        for (service_name, versions) in &snapshot.services {
            let service_dir_name = sanitize_path_component(service_name);
            let service_root = self.services_root().join(service_dir_name);
            fs::create_dir_all(&service_root)
                .wrap_err_with(|| format!("create {}", service_root.display()))?;
            for (service_version, plan) in versions {
                let version_dir = service_root.join(sanitize_path_component(service_version));
                fs::create_dir_all(&version_dir)
                    .wrap_err_with(|| format!("create {}", version_dir.display()))?;
                write_json_atomic(&version_dir.join("runtime_plan.json"), plan)?;
                for replica_slot in &plan.local_replica_slots {
                    let replica_plan = project_hosted_http_replica_plan(plan, *replica_slot);
                    let replica_dir = PathBuf::from(&replica_plan.materialization_dir);
                    fs::create_dir_all(&replica_dir)
                        .wrap_err_with(|| format!("create {}", replica_dir.display()))?;
                    write_json_atomic(&replica_dir.join("runtime_plan.json"), &replica_plan)?;
                }
                let bundle = bundle_registry
                    .get(&(service_name.clone(), service_version.clone()))
                    .ok_or_else(|| {
                        eyre::eyre!(
                            "runtime snapshot references missing admitted bundle for service `{service_name}` revision `{service_version}`"
                        )
                    })?;
                write_json_atomic(&version_dir.join("deployment_bundle.json"), bundle)?;
                let deployment = view
                    .world()
                    .soracloud_service_deployments()
                    .get(&bundle.service.service_name)
                    .ok_or_else(|| {
                        eyre::eyre!(
                            "runtime snapshot references missing deployment state for service `{}`",
                            bundle.service.service_name
                        )
                    })?;
                write_service_config_materializations(
                    &version_dir,
                    &PathBuf::from(&plan.config_materialization_dir),
                    &PathBuf::from(&plan.config_exports_materialization_dir),
                    &PathBuf::from(&plan.effective_env_materialization_path),
                    plan,
                    deployment,
                )?;
                write_service_secret_materializations(
                    &version_dir,
                    &PathBuf::from(&plan.secret_envelopes_materialization_dir),
                    &PathBuf::from(&plan.secret_payload_materialization_dir),
                    deployment,
                )?;
            }
        }
        Ok(())
    }

    fn write_apartment_materializations(
        &self,
        snapshot: &SoracloudRuntimeSnapshot,
        view: &StateView<'_>,
    ) -> eyre::Result<()> {
        for (apartment_name, plan) in &snapshot.apartments {
            let apartment_root = self
                .apartments_root()
                .join(sanitize_path_component(apartment_name));
            fs::create_dir_all(&apartment_root)
                .wrap_err_with(|| format!("create {}", apartment_root.display()))?;
            write_json_atomic(&apartment_root.join("runtime_plan.json"), plan)?;
            if let Some(record) = view
                .world()
                .soracloud_agent_apartments()
                .get(apartment_name)
            {
                write_json_atomic(
                    &apartment_root.join("apartment_manifest.json"),
                    &record.manifest,
                )?;
            }
        }
        Ok(())
    }

    fn prune_stale_service_materializations(
        &self,
        snapshot: &SoracloudRuntimeSnapshot,
    ) -> eyre::Result<()> {
        let desired: BTreeMap<String, BTreeSet<String>> = snapshot
            .services
            .iter()
            .map(|(service_name, versions)| {
                let desired_versions = versions
                    .keys()
                    .map(|version| sanitize_path_component(version))
                    .collect();
                (sanitize_path_component(service_name), desired_versions)
            })
            .collect();

        prune_nested_directory_tree(self.services_root().as_path(), &desired)?;
        Ok(())
    }

    fn prune_stale_secret_materializations(
        &self,
        snapshot: &SoracloudRuntimeSnapshot,
    ) -> eyre::Result<()> {
        let desired: BTreeMap<String, BTreeSet<String>> = snapshot
            .services
            .iter()
            .map(|(service_name, versions)| {
                let desired_versions = versions
                    .keys()
                    .map(|version| sanitize_path_component(version))
                    .collect();
                (sanitize_path_component(service_name), desired_versions)
            })
            .collect();

        prune_nested_directory_tree(self.secrets_root().as_path(), &desired)?;
        Ok(())
    }

    fn prune_stale_apartment_materializations(
        &self,
        snapshot: &SoracloudRuntimeSnapshot,
    ) -> eyre::Result<()> {
        let desired: BTreeSet<String> = snapshot
            .apartments
            .keys()
            .map(|name| sanitize_path_component(name))
            .collect();
        prune_flat_directory_tree(self.apartments_root().as_path(), &desired)?;
        Ok(())
    }

    fn import_hf_sources(
        &self,
        view: &StateView<'_>,
        snapshot: &SoracloudRuntimeSnapshot,
    ) -> eyre::Result<()> {
        let desired_sources = snapshot
            .hf_sources
            .iter()
            .filter(|(_source_id, plan)| {
                plan.active_pool_count > 0
                    || plan.bound_service_count > 0
                    || plan.bound_apartment_count > 0
            })
            .filter(|(source_id, _plan)| {
                self.local_hf_source_assignment_allowed(view, source_id.as_str())
            })
            .map(|(source_id, _plan)| sanitize_path_component(source_id))
            .collect::<BTreeSet<_>>();
        prune_flat_directory_tree(self.hf_sources_root().as_path(), &desired_sources)?;
        if desired_sources.is_empty() {
            return Ok(());
        }

        let client = reqwest::blocking::Client::builder()
            .timeout(self.config.hf.request_timeout)
            .build()
            .wrap_err("build Hugging Face importer HTTP client")?;

        for (source_hash, source) in view.world().soracloud_hf_sources().iter() {
            let source_id = source_hash.to_string();
            if !snapshot.hf_sources.contains_key(&source_id)
                || !desired_sources.contains(&sanitize_path_component(&source_id))
                || matches!(
                    source.status,
                    SoraHfSourceStatusV1::Failed | SoraHfSourceStatusV1::Retired
                )
            {
                continue;
            }

            if let Err(error) = self.import_one_hf_source(&client, &source_id, source) {
                iroha_logger::warn!(
                    ?error,
                    source_id = %source_id,
                    repo_id = %source.repo_id,
                    revision = %source.resolved_revision,
                    "Soracloud HF source import failed"
                );
                self.write_hf_import_error_manifest(
                    &source_id,
                    source,
                    error.to_string().as_str(),
                )?;
                self.report_local_hf_warmup_failure(view, &source_id, error.to_string());
            }
        }

        Ok(())
    }

    fn local_hf_source_assignment_allowed(&self, view: &StateView<'_>, source_id: &str) -> bool {
        if !hf_local_host_identity_is_configured(&self.config) {
            return true;
        }
        !local_hf_source_execution_hosts(view, source_id, &self.config).is_empty()
    }

    fn report_local_hf_warmup_failure(
        &self,
        view: &StateView<'_>,
        source_id: &str,
        error_message: String,
    ) {
        for host in local_hf_source_execution_hosts(view, source_id, &self.config) {
            if host.status != SoraHfPlacementHostStatusV1::Warming {
                continue;
            }
            self.host_violation_reporter.report(
                view,
                &host.validator_account_id,
                SoraModelHostViolationKindV1::WarmupNoShow,
                Some(host.placement_id),
                Some(format!(
                    "local HF warmup for source `{source_id}` failed before readiness: {error_message}"
                )),
            );
        }
    }

    fn probe_local_hf_execution_hosts(
        &self,
        view: &StateView<'_>,
        snapshot: &SoracloudRuntimeSnapshot,
    ) {
        let mut submitted_local_heartbeat = false;
        for (source_hash, source) in view.world().soracloud_hf_sources().iter() {
            let source_id = source_hash.to_string();
            if !snapshot.hf_sources.contains_key(&source_id) {
                continue;
            }
            let hosts = local_hf_source_execution_hosts(view, &source_id, &self.config);
            if hosts.is_empty() {
                continue;
            }
            if let Err(error) = probe_hf_local_runner_for_source(
                &self.config.state_dir,
                &self.config.hf,
                &self.hf_local_workers,
                &source_id,
                source,
            ) {
                iroha_logger::warn!(
                    ?error,
                    source_id = %source_id,
                    repo_id = %source.repo_id,
                    revision = %source.resolved_revision,
                    "Soracloud HF local worker probe failed"
                );
                self.report_local_hf_execution_probe_failure(
                    view,
                    &source_id,
                    &hosts,
                    &error.message,
                );
            } else if !submitted_local_heartbeat
                && self.refresh_local_model_host_warmth_if_needed(view, &hosts)
            {
                submitted_local_heartbeat = true;
            }
        }
    }

    fn refresh_local_model_host_warmth_if_needed(
        &self,
        view: &StateView<'_>,
        hosts: &[ResolvedHfPlacementExecutionHost],
    ) -> bool {
        let Some(mutation_sink) = self.mutation_sink.as_ref() else {
            return false;
        };
        let Some(validator_account_id) = self.config.local_validator_account_id.as_ref() else {
            return false;
        };
        let Some(capability) = view
            .world()
            .soracloud_model_host_capabilities()
            .get(validator_account_id)
        else {
            return false;
        };
        let now_ms = soracloud_runtime_observed_at_ms();
        if !capability.is_active_at(now_ms) {
            return false;
        }
        let desired_expiry_ms = desired_model_host_heartbeat_expiry_ms(now_ms, &self.config);
        let needs_status_promotion = hosts
            .iter()
            .any(|host| host.status == SoraHfPlacementHostStatusV1::Warming);
        let needs_expiry_refresh = capability.heartbeat_expires_at_ms < desired_expiry_ms;
        if !(needs_status_promotion || needs_expiry_refresh)
            || !self.local_model_host_heartbeat_attempt_allowed(now_ms)
        {
            return false;
        }
        if let Err(error) =
            mutation_sink.submit_model_host_heartbeat(validator_account_id, desired_expiry_ms)
        {
            iroha_logger::warn!(
                ?error,
                validator_account_id = %validator_account_id,
                heartbeat_expires_at_ms = desired_expiry_ms,
                "failed to submit Soracloud model-host heartbeat from runtime health"
            );
            return false;
        }
        true
    }

    fn local_model_host_heartbeat_attempt_allowed(&self, now_ms: u64) -> bool {
        let cooldown_ms =
            u64::try_from(self.config.reconcile_interval.as_millis()).unwrap_or(u64::MAX);
        let mut last_attempt_ms = self.last_model_host_heartbeat_attempt_ms.lock();
        if let Some(previous_attempt_ms) = *last_attempt_ms
            && now_ms.saturating_sub(previous_attempt_ms) < cooldown_ms
        {
            return false;
        }
        *last_attempt_ms = Some(now_ms);
        true
    }

    fn report_local_hf_execution_probe_failure(
        &self,
        view: &StateView<'_>,
        source_id: &str,
        hosts: &[ResolvedHfPlacementExecutionHost],
        error_message: &str,
    ) {
        for host in hosts {
            let host_role = match host.role {
                SoraHfPlacementHostRoleV1::Primary => "primary",
                SoraHfPlacementHostRoleV1::Replica => "replica",
            };
            let (kind, failure_class) = match host.status {
                SoraHfPlacementHostStatusV1::Warming => {
                    (SoraModelHostViolationKindV1::WarmupNoShow, "warming")
                }
                SoraHfPlacementHostStatusV1::Warm => {
                    (SoraModelHostViolationKindV1::AssignedHeartbeatMiss, "warm")
                }
                _ => continue,
            };
            self.host_violation_reporter.report(
                view,
                &host.validator_account_id,
                kind,
                Some(host.placement_id),
                Some(format!(
                    "local HF runtime health probe for source `{source_id}` failed on the assigned {failure_class} {host_role} host: {error_message}"
                )),
            );
        }
    }

    fn import_one_hf_source(
        &self,
        client: &reqwest::blocking::Client,
        source_id: &str,
        source: &iroha_data_model::soracloud::SoraHfSourceRecordV1,
    ) -> eyre::Result<()> {
        let source_root = self.hf_source_root(source_id);
        let manifest_path = source_root.join("import_manifest.json");
        if let Some(existing) = read_json_optional::<HfLocalImportManifestV1>(&manifest_path)
            .wrap_err_with(|| format!("read {}", manifest_path.display()))?
            && existing.source_id == source_id
            && existing.repo_id == source.repo_id
            && existing.requested_revision == source.resolved_revision
            && existing.model_name == source.model_name
            && existing.adapter_id == source.adapter_id
            && existing.import_error.is_none()
        {
            return Ok(());
        }

        fs::create_dir_all(source_root.join("files"))
            .wrap_err_with(|| format!("create {}", source_root.join("files").display()))?;

        let info_url = hf_model_info_url(
            &self.config.hf.api_base_url,
            &source.repo_id,
            &source.resolved_revision,
        )?;
        let response = client
            .get(info_url.clone())
            .send()
            .wrap_err_with(|| format!("fetch Hugging Face model info from {info_url}"))?;
        if !response.status().is_success() {
            eyre::bail!(
                "HF model info request for `{}` revision `{}` returned {}",
                source.repo_id,
                source.resolved_revision,
                response.status()
            );
        }
        let model_info_bytes = read_soracloud_http_response_bounded(
            response,
            self.config.hf.model_info_max_response_bytes,
            "Hugging Face model-info",
        )
        .wrap_err_with(|| format!("read Hugging Face model info response from {info_url}"))?;
        let model_info: norito::json::Value =
            norito::json::from_slice(&model_info_bytes).wrap_err("decode HF model info JSON")?;
        let raw_model_info_path = source_root.join("model_info.json");
        write_bytes_atomic(&raw_model_info_path, &model_info_bytes)
            .wrap_err_with(|| format!("write {}", raw_model_info_path.display()))?;

        let resolved_commit = model_info
            .get("sha")
            .and_then(norito::json::Value::as_str)
            .map(ToOwned::to_owned);
        let pipeline_tag = model_info
            .get("pipeline_tag")
            .and_then(norito::json::Value::as_str)
            .map(ToOwned::to_owned);
        let library_name = model_info
            .get("library_name")
            .and_then(norito::json::Value::as_str)
            .map(ToOwned::to_owned);
        let tags = model_info
            .get("tags")
            .and_then(norito::json::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(norito::json::Value::as_str)
            .map(ToOwned::to_owned)
            .collect::<Vec<_>>();

        let mut imported_files = Vec::new();
        let mut skipped_files = Vec::new();
        let mut imported_total_bytes = 0_u64;
        let mut sibling_paths = model_info
            .get("siblings")
            .and_then(norito::json::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|entry| entry.get("rfilename").and_then(norito::json::Value::as_str))
            .map(ToOwned::to_owned)
            .collect::<Vec<_>>();
        sibling_paths.sort();
        sibling_paths.dedup();

        for path in sibling_paths {
            if !hf_import_file_selected(&path, &self.config.hf.import_file_allowlist) {
                continue;
            }
            if imported_files.len()
                >= usize::try_from(self.config.hf.import_max_files).unwrap_or(usize::MAX)
            {
                skipped_files.push(format!("{path} (skipped: file limit reached)"));
                continue;
            }

            let file_url = hf_repo_file_url(
                &self.config.hf.hub_base_url,
                &source.repo_id,
                &source.resolved_revision,
                &path,
            )?;
            let head = client
                .head(file_url.clone())
                .send()
                .wrap_err_with(|| format!("query HF file headers from {file_url}"))?;
            if !head.status().is_success() {
                skipped_files.push(format!("{path} (skipped: HEAD returned {})", head.status()));
                continue;
            }
            let Some(content_length) = head
                .headers()
                .get(reqwest::header::CONTENT_LENGTH)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.parse::<u64>().ok())
            else {
                skipped_files.push(format!("{path} (skipped: missing Content-Length)"));
                continue;
            };
            if content_length > self.config.hf.import_max_file_bytes {
                skipped_files.push(format!(
                    "{path} (skipped: {content_length} bytes exceeds per-file cap {})",
                    self.config.hf.import_max_file_bytes
                ));
                continue;
            }
            let next_total = imported_total_bytes.saturating_add(content_length);
            if next_total > self.config.hf.import_max_total_bytes {
                skipped_files.push(format!(
                    "{path} (skipped: aggregate import cap {} bytes reached)",
                    self.config.hf.import_max_total_bytes
                ));
                continue;
            }

            let response = client
                .get(file_url.clone())
                .send()
                .wrap_err_with(|| format!("download HF file from {file_url}"))?;
            if !response.status().is_success() {
                skipped_files.push(format!(
                    "{path} (skipped: GET returned {})",
                    response.status()
                ));
                continue;
            }
            let body = read_soracloud_http_response_bounded(
                response,
                content_length.max(1),
                "Hugging Face file",
            )
            .wrap_err_with(|| format!("read HF file response from {file_url}"))?;
            let actual_len = u64::try_from(body.len()).unwrap_or(u64::MAX);
            if actual_len != content_length {
                skipped_files.push(format!(
                    "{path} (skipped: body length {actual_len} bytes did not match HEAD length {content_length})"
                ));
                continue;
            }

            let relative_path = sanitized_relative_material_path(&path)
                .map_err(|error| eyre::eyre!("sanitize HF repo path `{path}`: {error}"))?;
            let local_path = source_root.join("files").join(&relative_path);
            if let Some(parent) = local_path.parent() {
                fs::create_dir_all(parent)
                    .wrap_err_with(|| format!("create {}", parent.display()))?;
            }
            write_bytes_atomic(&local_path, &body)
                .wrap_err_with(|| format!("write {}", local_path.display()))?;
            imported_total_bytes = next_total;
            imported_files.push(HfImportedFileV1 {
                path,
                content_length: actual_len,
                payload_hash: Hash::new(&body).to_string(),
                local_path: local_path.display().to_string(),
            });
        }

        let manifest = HfLocalImportManifestV1 {
            schema_version: HF_LOCAL_IMPORT_SCHEMA_VERSION_V1,
            source_id: source_id.to_owned(),
            repo_id: source.repo_id.clone(),
            requested_revision: source.resolved_revision.clone(),
            resolved_commit,
            model_name: source.model_name.clone(),
            adapter_id: source.adapter_id.clone(),
            pipeline_tag,
            library_name,
            tags,
            imported_at_ms: source.updated_at_ms,
            imported_files,
            skipped_files,
            raw_model_info_path: Some(raw_model_info_path.display().to_string()),
            import_error: None,
        };
        write_json_atomic(&manifest_path, &manifest)
            .wrap_err_with(|| format!("write {}", manifest_path.display()))?;
        Ok(())
    }

    fn write_hf_import_error_manifest(
        &self,
        source_id: &str,
        source: &iroha_data_model::soracloud::SoraHfSourceRecordV1,
        error: &str,
    ) -> eyre::Result<()> {
        let source_root = self.hf_source_root(source_id);
        fs::create_dir_all(&source_root)
            .wrap_err_with(|| format!("create {}", source_root.display()))?;
        let manifest = HfLocalImportManifestV1 {
            schema_version: HF_LOCAL_IMPORT_SCHEMA_VERSION_V1,
            source_id: source_id.to_owned(),
            repo_id: source.repo_id.clone(),
            requested_revision: source.resolved_revision.clone(),
            resolved_commit: None,
            model_name: source.model_name.clone(),
            adapter_id: source.adapter_id.clone(),
            pipeline_tag: None,
            library_name: None,
            tags: Vec::new(),
            imported_at_ms: source.updated_at_ms,
            imported_files: Vec::new(),
            skipped_files: Vec::new(),
            raw_model_info_path: None,
            import_error: Some(error.to_owned()),
        };
        let manifest_path = source_root.join("import_manifest.json");
        write_json_atomic(&manifest_path, &manifest)
            .wrap_err_with(|| format!("write {}", manifest_path.display()))?;
        Ok(())
    }

    fn hydrate_missing_artifacts(
        &self,
        view: &StateView<'_>,
        snapshot: &SoracloudRuntimeSnapshot,
        bundle_registry: &BTreeMap<(String, String), SoraDeploymentBundleV1>,
    ) -> eyre::Result<()> {
        let stored_manifests = if let Some(sorafs_node) = self.sorafs_node.as_ref() {
            if sorafs_node.is_enabled() {
                sorafs_node
                    .stored_manifests()
                    .wrap_err("list stored SoraFS manifests for Soracloud hydration")?
            } else {
                Vec::new()
            }
        } else {
            Vec::new()
        };
        let remote_sources = collect_remote_hydration_sources(view, &self.state);
        let mut required = BTreeMap::<String, (Hash, String, u64)>::new();
        let mut hydrated_payloads = BTreeMap::<Hash, Option<Vec<u8>>>::new();
        for (service_name, versions) in &snapshot.services {
            for (service_version, plan) in versions {
                if let Some(bundle) =
                    bundle_registry.get(&(service_name.clone(), service_version.clone()))
                    && let Some(payload) =
                        soracloud_hf_generated_bundle_payload_if_applicable(bundle)
                {
                    hydrated_payloads
                        .entry(bundle.container.bundle_hash)
                        .or_insert(Some(payload));
                }
                for artifact in &plan.artifacts {
                    let artifact_hash =
                        Hash::from_str(&artifact.artifact_hash).wrap_err_with(|| {
                            format!("parse Soracloud artifact hash `{}`", artifact.artifact_hash)
                        })?;
                    let maximum_bytes =
                        runtime_cache_budget_for_kind(artifact.kind, &self.config.cache_budgets);
                    required
                        .entry(artifact.local_cache_path.clone())
                        .and_modify(|entry| {
                            entry.2 = entry.2.min(maximum_bytes);
                        })
                        .or_insert((artifact_hash, artifact.artifact_path.clone(), maximum_bytes));
                }
            }
        }

        for (local_cache_path, (artifact_hash, artifact_path, maximum_bytes)) in required {
            let cache_path = PathBuf::from(&local_cache_path);
            if verify_cached_soracloud_artifact(&cache_path, artifact_hash, maximum_bytes).is_ok() {
                continue;
            }
            let payload = if let Some(cached) = hydrated_payloads.get(&artifact_hash) {
                cached.clone()
            } else {
                let resolved = self.read_committed_sorafs_payload(
                    view,
                    &stored_manifests,
                    &remote_sources,
                    artifact_hash,
                )?;
                hydrated_payloads.insert(artifact_hash, resolved.clone());
                resolved
            };
            let Some(payload) = payload else {
                continue;
            };
            if u64::try_from(payload.len()).unwrap_or(u64::MAX) > maximum_bytes {
                return Err(eyre::eyre!(
                    "hydrated Soracloud artifact `{artifact_path}` requires {} bytes, exceeding its configured {maximum_bytes}-byte cache limit",
                    payload.len()
                ));
            }
            write_bytes_atomic(&cache_path, &payload).wrap_err_with(|| {
                format!(
                    "persist hydrated Soracloud artifact `{artifact_path}` at {}",
                    cache_path.display()
                )
            })?;
            verify_cached_soracloud_artifact(&cache_path, artifact_hash, maximum_bytes).map_err(
                |error| {
                    eyre::eyre!(
                        "verify hydrated Soracloud artifact `{artifact_path}` at {} after persistence: {}",
                        cache_path.display(),
                        error.message
                    )
                },
            )?;
        }

        Ok(())
    }

    fn read_committed_sorafs_payload(
        &self,
        _view: &StateView<'_>,
        stored_manifests: &[StoredManifest],
        remote_sources: &[RemoteHydrationSource],
        expected_hash: Hash,
    ) -> eyre::Result<Option<Vec<u8>>> {
        let maximum_payload_bytes = self.remote_hydration_payload_limit();
        if let Some(sorafs_node) = self.sorafs_node.as_ref() {
            for manifest in stored_manifests {
                if manifest.content_length() == 0
                    || manifest.content_length() > maximum_payload_bytes
                {
                    iroha_logger::warn!(
                        manifest_id = %manifest.manifest_id(),
                        content_length = manifest.content_length(),
                        maximum_payload_bytes,
                        "skipping Soracloud hydration candidate outside the configured payload limit"
                    );
                    continue;
                }
                let Ok(content_length) = usize::try_from(manifest.content_length()) else {
                    iroha_logger::warn!(
                        manifest_id = %manifest.manifest_id(),
                        content_length = manifest.content_length(),
                        "skipping Soracloud hydration candidate with oversized SoraFS payload"
                    );
                    continue;
                };
                let payload =
                    match sorafs_node.read_payload_range(manifest.manifest_id(), 0, content_length)
                    {
                        Ok(payload) => payload,
                        Err(error) => {
                            iroha_logger::warn!(
                                ?error,
                                manifest_id = %manifest.manifest_id(),
                                "failed to read committed SoraFS payload during Soracloud hydration"
                            );
                            continue;
                        }
                    };
                if payload.len() != content_length
                    || blake3::hash(&payload).as_bytes() != manifest.payload_digest()
                {
                    iroha_logger::warn!(
                        manifest_id = %manifest.manifest_id(),
                        "skipping corrupt local SoraFS hydration payload"
                    );
                    continue;
                }
                if Hash::new(&payload) == expected_hash {
                    return Ok(Some(payload));
                }
            }
        }
        if let Some(payload) =
            self.read_committed_remote_sorafs_payload(remote_sources, expected_hash)?
        {
            return Ok(Some(payload));
        }
        Ok(None)
    }

    fn read_committed_remote_sorafs_payload(
        &self,
        remote_sources: &[RemoteHydrationSource],
        expected_hash: Hash,
    ) -> eyre::Result<Option<Vec<u8>>> {
        let Some(_cache) = self.sorafs_provider_cache.as_ref() else {
            return Ok(None);
        };
        if remote_sources.is_empty() {
            return Ok(None);
        }

        let client = build_remote_hydration_http_client()?;

        for source in remote_sources {
            for provider_id in &source.provider_ids {
                let Some(base_url) = self.remote_provider_base_url(provider_id) else {
                    continue;
                };
                let Some(manifest) =
                    self.fetch_remote_manifest_metadata(&client, &base_url, source)
                else {
                    continue;
                };
                if let Some(expected_chunker) = source.chunker_handle.as_ref()
                    && !manifest
                        .chunker_handle
                        .eq_ignore_ascii_case(expected_chunker)
                {
                    continue;
                }

                let Some(plan) = self.fetch_remote_hydration_plan(&client, &base_url, &manifest)
                else {
                    continue;
                };
                if !plan
                    .chunker_handle
                    .eq_ignore_ascii_case(&manifest.chunker_handle)
                {
                    continue;
                }

                let client_id = "soracloud-runtime-hydration";
                let nonce =
                    remote_hydration_nonce(&source.manifest_cid_hex, provider_id, expected_hash);
                let Some(stream_token) = self.fetch_remote_stream_token(
                    &client,
                    &base_url,
                    &source.manifest_cid_hex,
                    provider_id,
                    &plan,
                    client_id,
                    &nonce,
                ) else {
                    continue;
                };

                let Ok(capacity) = usize::try_from(plan.content_length) else {
                    iroha_logger::warn!(
                        manifest_digest = %source.manifest_digest_hex,
                        manifest_cid = %source.manifest_cid_hex,
                        provider_id_hex = %hex::encode(provider_id),
                        content_length = plan.content_length,
                        "skipping remote Soracloud hydration candidate with oversized payload"
                    );
                    continue;
                };

                let Some(payload) = self.fetch_verified_remote_payload(
                    &client,
                    &base_url,
                    &plan,
                    &manifest,
                    &stream_token,
                    client_id,
                    &nonce,
                    capacity,
                ) else {
                    continue;
                };
                if Hash::new(&payload) == expected_hash {
                    return Ok(Some(payload));
                }
            }
        }

        Ok(None)
    }

    fn read_committed_sorafs_directory_payload_by_digest(
        &self,
        view: &StateView<'_>,
        remote_sources: &[RemoteHydrationSource],
        manifest_digest: [u8; 32],
        expected_manifest_cid: &[u8],
    ) -> eyre::Result<Option<(Vec<u8>, Vec<SorafsHydratedFileLayout>)>> {
        if let Some(sorafs_node) = self.sorafs_node.as_ref()
            && sorafs_node.is_enabled()
            && let Ok(manifest) = sorafs_node.manifest_metadata_by_digest(&manifest_digest)
        {
            if manifest.manifest_cid() != expected_manifest_cid {
                eyre::bail!(
                    "local SoraFS manifest CID does not match the signed Inrou artifact reference"
                );
            }
            if manifest.content_length() == 0
                || manifest.content_length() > self.remote_hydration_payload_limit()
            {
                eyre::bail!(
                    "local SoraFS guest-image payload is empty or exceeds the configured hydration limit"
                );
            }
            if manifest.files().is_empty()
                || manifest.files().len()
                    > usize::try_from(self.config.hf.import_max_files).unwrap_or(usize::MAX)
            {
                eyre::bail!(
                    "local SoraFS guest-image manifest file count is outside the configured range"
                );
            }
            let content_length =
                usize::try_from(manifest.content_length()).wrap_err_with(|| {
                    format!(
                        "convert committed SoraFS manifest {} content length to usize",
                        hex::encode(manifest_digest)
                    )
                })?;
            let payload = sorafs_node
                .read_payload_range(manifest.manifest_id(), 0, content_length)
                .wrap_err_with(|| {
                    format!(
                        "read committed SoraFS payload for manifest {}",
                        hex::encode(manifest_digest)
                    )
                })?;
            if payload.len() != content_length
                || blake3::hash(&payload).as_bytes() != manifest.payload_digest()
            {
                eyre::bail!(
                    "local SoraFS guest-image payload does not match committed storage metadata"
                );
            }
            let files = manifest
                .files()
                .iter()
                .map(|file| SorafsHydratedFileLayout {
                    path: file.path.clone(),
                    offset: file.offset,
                    size: file.size,
                })
                .collect();
            return Ok(Some((payload, files)));
        }

        if !manifest_is_committed(view, &self.state, &manifest_digest) {
            return Ok(None);
        }

        self.read_committed_remote_sorafs_directory_payload(
            remote_sources,
            &hex::encode(manifest_digest),
            expected_manifest_cid,
        )
    }

    fn read_committed_remote_sorafs_directory_payload(
        &self,
        remote_sources: &[RemoteHydrationSource],
        manifest_digest_hex: &str,
        expected_manifest_cid: &[u8],
    ) -> eyre::Result<Option<(Vec<u8>, Vec<SorafsHydratedFileLayout>)>> {
        let Some(_cache) = self.sorafs_provider_cache.as_ref() else {
            return Ok(None);
        };
        if remote_sources.is_empty() {
            return Ok(None);
        }

        let client = build_remote_hydration_http_client()
            .wrap_err("build Soracloud remote directory hydration HTTP client")?;

        for source in remote_sources {
            if !source
                .manifest_digest_hex
                .eq_ignore_ascii_case(manifest_digest_hex)
                || source.manifest_cid_hex != hex::encode(expected_manifest_cid)
            {
                continue;
            }
            for provider_id in &source.provider_ids {
                let Some(base_url) = self.remote_provider_base_url(provider_id) else {
                    continue;
                };
                let Some(manifest) =
                    self.fetch_remote_manifest_metadata(&client, &base_url, source)
                else {
                    continue;
                };
                if let Some(expected_chunker) = source.chunker_handle.as_ref()
                    && !manifest
                        .chunker_handle
                        .eq_ignore_ascii_case(expected_chunker)
                {
                    continue;
                }

                let Some(plan) = self.fetch_remote_hydration_plan(&client, &base_url, &manifest)
                else {
                    continue;
                };
                if !plan
                    .chunker_handle
                    .eq_ignore_ascii_case(&manifest.chunker_handle)
                {
                    continue;
                }

                let client_id = "soracloud-runtime-directory-hydration";
                let nonce = remote_hydration_nonce(
                    &source.manifest_cid_hex,
                    provider_id,
                    Hash::new(&manifest.manifest_digest),
                );
                let Some(stream_token) = self.fetch_remote_stream_token(
                    &client,
                    &base_url,
                    &source.manifest_cid_hex,
                    provider_id,
                    &plan,
                    client_id,
                    &nonce,
                ) else {
                    continue;
                };

                let Ok(capacity) = usize::try_from(plan.content_length) else {
                    continue;
                };
                let Some(payload) = self.fetch_verified_remote_payload(
                    &client,
                    &base_url,
                    &plan,
                    &manifest,
                    &stream_token,
                    client_id,
                    &nonce,
                    capacity,
                ) else {
                    continue;
                };
                let car_plan = remote_hydration_car_plan(&plan, &manifest)?;
                let files = canonical_remote_hydration_file_layouts(&plan, &car_plan)?;
                return Ok(Some((payload, files)));
            }
        }

        Ok(None)
    }

    fn hydrate_published_inrou_guest_image_artifact(
        &self,
        bundle_root: &Path,
        bundle: &SoraDeploymentBundleV1,
        plan: &SoracloudRuntimeInrouPlan,
    ) -> eyre::Result<()> {
        let Some(inrou) = bundle.container.inrou.as_ref() else {
            return Ok(());
        };
        let Some(image) = inrou.guest_images.get(&plan.selected_guest_isa) else {
            return Ok(());
        };
        if image.kernel_image_path != plan.kernel_image_path
            || image.rootfs_image_path != plan.rootfs_image_path
            || image.initrd_image_path != plan.initrd_image_path
        {
            eyre::bail!(
                "selected Inrou runtime plan guest-image members do not match the signed deployment bundle"
            );
        }
        let Some(artifact) = image.published_artifact.as_ref() else {
            return Ok(());
        };
        let manifest_digest = parse_sorafs_manifest_digest_hex(&artifact.manifest_digest_hex)?;
        let manifest_cid = parse_canonical_sorafs_content_cid(&artifact.content_cid)?;
        if let Some(manifest_id_hex) = artifact.manifest_id_hex.as_deref()
            && parse_sorafs_manifest_digest_hex(manifest_id_hex)? != manifest_digest
        {
            eyre::bail!(
                "published Inrou guest-image storage manifest identifier does not match its manifest digest"
            );
        }

        let view = self.state.view();
        let remote_sources = collect_remote_hydration_sources(&view, &self.state);
        let hydrated = self.read_committed_sorafs_directory_payload_by_digest(
            &view,
            &remote_sources,
            manifest_digest,
            &manifest_cid,
        )?;
        drop(view);

        if let Some((payload, files)) = hydrated {
            validate_published_inrou_guest_image_files(plan, &files)?;
            let inrou_root = bundle_root.join("inrou");
            materialize_sorafs_payload_files(
                &payload,
                &files,
                &inrou_root,
                self.config.hf.import_max_files,
                self.remote_hydration_payload_limit(),
                self.remote_hydration_payload_limit(),
            )
            .wrap_err_with(|| {
                format!(
                    "hydrate published Inrou guest-image artifact {} into {}",
                    artifact.manifest_digest_hex,
                    inrou_root.display()
                )
            })?;
            return Ok(());
        }

        Err(eyre::eyre!(
            "published Inrou guest-image artifact {} for {} is not available in local or remote SoraFS storage",
            artifact.manifest_digest_hex,
            plan.selected_guest_isa.as_str()
        ))
    }

    fn remote_provider_base_url(&self, provider_id: &[u8; 32]) -> Option<reqwest::Url> {
        let cache = self.sorafs_provider_cache.as_ref()?;
        let guard = cache.try_read().ok()?;
        let record = guard.record_by_provider(provider_id)?;
        let advert = record.advert();
        let now = current_unix_time_secs()?;
        if !provider_advert_is_fresh(advert, now) {
            return None;
        }
        let supports_torii_http_range =
            advert.body.transport_hints.as_ref().map_or(true, |hints| {
                hints
                    .iter()
                    .any(|hint| hint.protocol == TransportProtocol::ToriiHttpRange)
            });
        if !supports_torii_http_range {
            return None;
        }
        let endpoint = advert
            .body
            .endpoints
            .iter()
            .find(|endpoint| endpoint.kind == EndpointKind::Torii)?;
        normalize_remote_provider_base_url(&endpoint.host_pattern)
    }

    fn remote_hydration_payload_limit(&self) -> u64 {
        [
            self.config.cache_budgets.bundle_bytes.get(),
            self.config.cache_budgets.static_asset_bytes.get(),
            self.config.cache_budgets.journal_bytes.get(),
            self.config.cache_budgets.checkpoint_bytes.get(),
            self.config.cache_budgets.model_artifact_bytes.get(),
            self.config.cache_budgets.model_weight_bytes.get(),
            self.config.hf.import_max_total_bytes,
        ]
        .into_iter()
        .max()
        .expect("Soracloud runtime cache budgets are nonempty")
    }

    fn fetch_remote_manifest_metadata(
        &self,
        client: &reqwest::blocking::Client,
        base_url: &reqwest::Url,
        source: &RemoteHydrationSource,
    ) -> Option<VerifiedRemoteManifest> {
        let mut url = match base_url.join(&format!(
            "v1/sorafs/storage/manifest/{}",
            source.manifest_cid_hex
        )) {
            Ok(url) => url,
            Err(error) => {
                iroha_logger::debug!(
                    ?error,
                    base_url = %base_url,
                    manifest_cid = %source.manifest_cid_hex,
                    "failed to build remote Soracloud hydration manifest URL"
                );
                return None;
            }
        };
        url.query_pairs_mut().append_pair("limit", "1");
        let response = match client.get(url.clone()).send() {
            Ok(response) => response,
            Err(error) => {
                iroha_logger::debug!(
                    ?error,
                    url = %url,
                    "remote Soracloud hydration manifest request failed"
                );
                return None;
            }
        };
        if !response.status().is_success() {
            return None;
        }
        let body = match read_soracloud_http_response_bounded(
            response,
            SORACLOUD_REMOTE_MANIFEST_MAX_RESPONSE_BYTES,
            "remote Soracloud hydration manifest",
        ) {
            Ok(body) => body,
            Err(error) => {
                iroha_logger::debug!(
                    ?error,
                    url = %url,
                    "failed to read remote Soracloud hydration manifest body"
                );
                return None;
            }
        };
        match norito::json::from_slice::<StorageManifestResponseDto>(&body) {
            Ok(dto) => validate_remote_manifest_response(
                source,
                dto,
                self.remote_hydration_payload_limit(),
            )
            .inspect_err(|error| {
                iroha_logger::debug!(
                    ?error,
                    url = %url,
                    "remote Soracloud hydration manifest failed canonical validation"
                );
            })
            .ok(),
            Err(error) => {
                iroha_logger::debug!(
                    ?error,
                    url = %url,
                    "failed to decode remote Soracloud hydration manifest response"
                );
                None
            }
        }
    }

    fn fetch_remote_hydration_plan(
        &self,
        client: &reqwest::blocking::Client,
        base_url: &reqwest::Url,
        manifest: &VerifiedRemoteManifest,
    ) -> Option<RemoteHydrationPlan> {
        fetch_remote_hydration_plan_pages(
            client,
            base_url,
            manifest,
            self.config.hf.import_max_files,
        )
        .inspect_err(|error| {
            iroha_logger::debug!(
                ?error,
                base_url = %base_url,
                manifest_id = %manifest.manifest_id_hex,
                "failed to fetch complete remote Soracloud hydration plan"
            );
        })
        .ok()
    }

    fn fetch_remote_stream_token(
        &self,
        client: &reqwest::blocking::Client,
        base_url: &reqwest::Url,
        manifest_id_hex: &str,
        provider_id: &[u8; 32],
        plan: &RemoteHydrationPlan,
        client_id: &str,
        nonce: &str,
    ) -> Option<String> {
        let url = match base_url.join("v1/sorafs/storage/token") {
            Ok(url) => url,
            Err(error) => {
                iroha_logger::debug!(
                    ?error,
                    base_url = %base_url,
                    "failed to build remote Soracloud hydration token URL"
                );
                return None;
            }
        };
        let max_chunk_len = plan
            .chunks
            .iter()
            .map(|chunk| u64::from(chunk.length))
            .max()
            .unwrap_or(0);
        let mut request_body = norito::json::native::Map::new();
        request_body.insert(
            "manifest_id_hex".into(),
            norito::json::Value::from(manifest_id_hex),
        );
        request_body.insert(
            "provider_id_hex".into(),
            norito::json::Value::from(hex::encode(provider_id)),
        );
        request_body.insert("ttl_secs".into(), norito::json::Value::from(60_u64));
        request_body.insert("max_streams".into(), norito::json::Value::from(1_u16));
        request_body.insert(
            "rate_limit_bytes".into(),
            norito::json::Value::from(max_chunk_len.max(1)),
        );
        request_body.insert(
            "requests_per_minute".into(),
            norito::json::Value::from(
                u32::try_from(plan.chunks.len().saturating_add(8)).unwrap_or(u32::MAX),
            ),
        );
        let request_body = norito::json::Value::Object(request_body);
        let request_body = match norito::json::to_vec(&request_body) {
            Ok(body) => body,
            Err(error) => {
                iroha_logger::debug!(
                    ?error,
                    url = %url,
                    "failed to encode remote Soracloud hydration token request"
                );
                return None;
            }
        };
        let response = match client
            .post(url.clone())
            .header("X-SoraFS-Client", client_id)
            .header("X-SoraFS-Nonce", nonce)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(request_body)
            .send()
        {
            Ok(response) => response,
            Err(error) => {
                iroha_logger::debug!(
                    ?error,
                    url = %url,
                    "remote Soracloud hydration token request failed"
                );
                return None;
            }
        };
        if !response.status().is_success() {
            return None;
        }
        let body = match read_soracloud_http_response_bounded(
            response,
            SORACLOUD_REMOTE_STREAM_TOKEN_MAX_RESPONSE_BYTES,
            "remote Soracloud hydration token",
        ) {
            Ok(body) => body,
            Err(error) => {
                iroha_logger::debug!(
                    ?error,
                    url = %url,
                    "failed to read remote Soracloud hydration token body"
                );
                return None;
            }
        };
        let value: norito::json::Value = match norito::json::from_slice(&body) {
            Ok(value) => value,
            Err(error) => {
                iroha_logger::debug!(
                    ?error,
                    url = %url,
                    "failed to decode remote Soracloud hydration token response"
                );
                return None;
            }
        };
        value
            .get("token_base64")
            .and_then(norito::json::Value::as_str)
            .map(ToOwned::to_owned)
    }

    fn fetch_remote_chunk(
        &self,
        client: &reqwest::blocking::Client,
        base_url: &reqwest::Url,
        plan: &RemoteHydrationPlan,
        chunk: &RemoteHydrationChunk,
        stream_token: &str,
        client_id: &str,
        nonce: &str,
    ) -> Option<Vec<u8>> {
        let expected_length = u64::from(chunk.length);
        if expected_length == 0 || expected_length > SORACLOUD_REMOTE_CHUNK_MAX_RESPONSE_BYTES {
            iroha_logger::debug!(
                chunk_length = expected_length,
                maximum = SORACLOUD_REMOTE_CHUNK_MAX_RESPONSE_BYTES,
                "remote Soracloud hydration chunk length is outside the supported range"
            );
            return None;
        }
        let chunk_digest_hex = hex::encode(chunk.digest);
        let url = match base_url.join(&format!(
            "v1/sorafs/storage/chunk/{}/{}",
            plan.manifest_id_hex, chunk_digest_hex
        )) {
            Ok(url) => url,
            Err(error) => {
                iroha_logger::debug!(
                    ?error,
                    base_url = %base_url,
                    manifest_id = %plan.manifest_id_hex,
                    chunk_digest = %chunk_digest_hex,
                    "failed to build remote Soracloud hydration chunk URL"
                );
                return None;
            }
        };
        let response = match client
            .get(url.clone())
            .header("X-SoraFS-Stream-Token", stream_token)
            .header("X-SoraFS-Chunker", &plan.chunker_handle)
            .header("X-SoraFS-Client", client_id)
            .header("X-SoraFS-Nonce", nonce)
            .send()
        {
            Ok(response) => response,
            Err(error) => {
                iroha_logger::debug!(
                    ?error,
                    url = %url,
                    "remote Soracloud hydration chunk request failed"
                );
                return None;
            }
        };
        if !response.status().is_success() {
            return None;
        }
        match read_soracloud_http_response_bounded(
            response,
            expected_length,
            "remote Soracloud hydration chunk",
        ) {
            Ok(bytes) => Some(bytes),
            Err(error) => {
                iroha_logger::debug!(
                    ?error,
                    url = %url,
                    "failed to read remote Soracloud hydration chunk body"
                );
                None
            }
        }
    }

    fn fetch_verified_remote_payload(
        &self,
        client: &reqwest::blocking::Client,
        base_url: &reqwest::Url,
        plan: &RemoteHydrationPlan,
        manifest: &VerifiedRemoteManifest,
        stream_token: &str,
        client_id: &str,
        nonce: &str,
        capacity: usize,
    ) -> Option<Vec<u8>> {
        let mut payload = Vec::new();
        payload.try_reserve_exact(capacity).ok()?;
        let mut cursor = 0_u64;
        for chunk in &plan.chunks {
            if chunk.offset != cursor {
                return None;
            }
            let bytes = self.fetch_remote_chunk(
                client,
                base_url,
                plan,
                chunk,
                stream_token,
                client_id,
                nonce,
            )?;
            if bytes.len() != usize::try_from(chunk.length).unwrap_or(usize::MAX)
                || blake3::hash(&bytes).as_bytes() != &chunk.digest
            {
                return None;
            }
            cursor = cursor.checked_add(u64::try_from(bytes.len()).ok()?)?;
            payload.extend_from_slice(&bytes);
        }
        (cursor == plan.content_length
            && verify_remote_hydration_payload(&payload, plan, manifest).is_ok())
        .then_some(payload)
    }

    fn enforce_cache_budgets(
        &self,
        view: &StateView<'_>,
        snapshot: &SoracloudRuntimeSnapshot,
    ) -> eyre::Result<()> {
        let artifact_observations = collect_artifact_cache_observations(view, snapshot);
        let artifact_candidates = collect_artifact_cache_candidates(
            self.artifacts_root().as_path(),
            &artifact_observations,
        )?;
        let journal_sequences = collect_runtime_receipt_artifact_sequences(view, |receipt| {
            receipt.journal_artifact_hash
        });
        let checkpoint_sequences = collect_runtime_receipt_artifact_sequences(view, |receipt| {
            receipt.checkpoint_artifact_hash
        });

        prune_cache_bucket(
            artifact_candidates.bundle,
            self.config.cache_budgets.bundle_bytes.get(),
        )?;
        prune_cache_bucket(
            artifact_candidates.static_asset,
            self.config.cache_budgets.static_asset_bytes.get(),
        )?;
        let mut journal_candidates = artifact_candidates.journal;
        journal_candidates.extend(collect_fixed_bucket_candidates(
            self.journals_root().as_path(),
            "journals",
            &journal_sequences,
        )?);
        prune_cache_bucket(
            journal_candidates,
            self.config.cache_budgets.journal_bytes.get(),
        )?;
        let mut checkpoint_candidates = artifact_candidates.checkpoint;
        checkpoint_candidates.extend(collect_fixed_bucket_candidates(
            self.checkpoints_root().as_path(),
            "checkpoints",
            &checkpoint_sequences,
        )?);
        prune_cache_bucket(
            checkpoint_candidates,
            self.config.cache_budgets.checkpoint_bytes.get(),
        )?;
        prune_cache_bucket(
            artifact_candidates.model_artifact,
            self.config.cache_budgets.model_artifact_bytes.get(),
        )?;
        prune_cache_bucket(
            artifact_candidates.model_weight,
            self.config.cache_budgets.model_weight_bytes.get(),
        )?;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CacheObservationMetadata {
    bucket: RuntimeCacheBucket,
    observation_sequence: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum RuntimeCacheBucket {
    Bundle,
    StaticAsset,
    Journal,
    Checkpoint,
    ModelArtifact,
    ModelWeight,
}

impl RuntimeCacheBucket {
    const fn priority(self) -> u8 {
        match self {
            Self::Bundle => 5,
            Self::ModelWeight => 4,
            Self::ModelArtifact => 3,
            Self::Journal => 2,
            Self::Checkpoint => 2,
            Self::StaticAsset => 1,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CachePruneCandidate {
    path: PathBuf,
    stable_key: String,
    bytes: u64,
    observation_sequence: u64,
}

#[derive(Default)]
struct ArtifactCacheCandidates {
    bundle: Vec<CachePruneCandidate>,
    static_asset: Vec<CachePruneCandidate>,
    journal: Vec<CachePruneCandidate>,
    checkpoint: Vec<CachePruneCandidate>,
    model_artifact: Vec<CachePruneCandidate>,
    model_weight: Vec<CachePruneCandidate>,
}

impl ArtifactCacheCandidates {
    fn bucket_mut(&mut self, bucket: RuntimeCacheBucket) -> &mut Vec<CachePruneCandidate> {
        match bucket {
            RuntimeCacheBucket::Bundle => &mut self.bundle,
            RuntimeCacheBucket::StaticAsset => &mut self.static_asset,
            RuntimeCacheBucket::Journal => &mut self.journal,
            RuntimeCacheBucket::Checkpoint => &mut self.checkpoint,
            RuntimeCacheBucket::ModelArtifact => &mut self.model_artifact,
            RuntimeCacheBucket::ModelWeight => &mut self.model_weight,
        }
    }
}

fn collect_artifact_cache_observations(
    view: &StateView<'_>,
    snapshot: &SoracloudRuntimeSnapshot,
) -> BTreeMap<String, CacheObservationMetadata> {
    let world = view.world();
    let mut observations = BTreeMap::new();

    for (service_name, deployment) in world.soracloud_service_deployments().iter() {
        let service_name = service_name.to_string();
        let Some(versions) = snapshot.services.get(&service_name) else {
            continue;
        };
        for (_service_version, plan) in versions {
            let observation_sequence = match plan.role {
                SoracloudRuntimeRevisionRole::Active => deployment.process_started_sequence,
                SoracloudRuntimeRevisionRole::CanaryCandidate => deployment
                    .active_rollout
                    .as_ref()
                    .map_or(deployment.process_started_sequence, |rollout| {
                        rollout.updated_sequence
                    }),
            };
            for artifact in &plan.artifacts {
                upsert_cache_observation(
                    &mut observations,
                    sanitize_path_component(&artifact.artifact_hash),
                    runtime_cache_bucket_for_kind(artifact.kind),
                    observation_sequence,
                );
            }
        }
    }

    for (_, record) in world.soracloud_model_weight_versions().iter() {
        upsert_cache_observation(
            &mut observations,
            hash_cache_name(record.weight_artifact_hash),
            RuntimeCacheBucket::ModelWeight,
            record
                .promoted_sequence
                .unwrap_or(record.registered_sequence),
        );
    }

    for (_, record) in world.soracloud_model_artifacts().iter() {
        upsert_cache_observation(
            &mut observations,
            hash_cache_name(record.weight_artifact_hash),
            RuntimeCacheBucket::ModelArtifact,
            record.registered_sequence,
        );
    }

    observations
}

fn runtime_cache_bucket_for_kind(kind: SoraArtifactKindV1) -> RuntimeCacheBucket {
    match kind {
        SoraArtifactKindV1::Bundle => RuntimeCacheBucket::Bundle,
        SoraArtifactKindV1::StaticAsset => RuntimeCacheBucket::StaticAsset,
        SoraArtifactKindV1::Journal => RuntimeCacheBucket::Journal,
        SoraArtifactKindV1::Checkpoint => RuntimeCacheBucket::Checkpoint,
        SoraArtifactKindV1::ModelArtifact => RuntimeCacheBucket::ModelArtifact,
        SoraArtifactKindV1::ModelWeights => RuntimeCacheBucket::ModelWeight,
    }
}

fn upsert_cache_observation(
    observations: &mut BTreeMap<String, CacheObservationMetadata>,
    key: String,
    bucket: RuntimeCacheBucket,
    observation_sequence: u64,
) {
    match observations.entry(key) {
        std::collections::btree_map::Entry::Occupied(mut entry) => {
            let existing = entry.get_mut();
            existing.observation_sequence = existing.observation_sequence.max(observation_sequence);
            if bucket.priority() > existing.bucket.priority() {
                existing.bucket = bucket;
            }
        }
        std::collections::btree_map::Entry::Vacant(entry) => {
            entry.insert(CacheObservationMetadata {
                bucket,
                observation_sequence,
            });
        }
    }
}

fn collect_artifact_cache_candidates(
    root: &Path,
    observations: &BTreeMap<String, CacheObservationMetadata>,
) -> eyre::Result<ArtifactCacheCandidates> {
    let mut candidates = ArtifactCacheCandidates::default();
    if !root.exists() {
        return Ok(candidates);
    }

    for entry in fs::read_dir(root).wrap_err_with(|| format!("read {}", root.display()))? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let file_name = entry.file_name().to_string_lossy().into_owned();
        let observation =
            observations
                .get(&file_name)
                .copied()
                .unwrap_or(CacheObservationMetadata {
                    bucket: RuntimeCacheBucket::StaticAsset,
                    observation_sequence: 0,
                });
        candidates
            .bucket_mut(observation.bucket)
            .push(CachePruneCandidate {
                path: entry.path(),
                stable_key: format!("artifacts/{file_name}"),
                bytes: entry.metadata()?.len(),
                observation_sequence: observation.observation_sequence,
            });
    }

    Ok(candidates)
}

fn collect_runtime_receipt_artifact_sequences(
    view: &StateView<'_>,
    select_hash: impl Fn(&SoraRuntimeReceiptV1) -> Option<Hash>,
) -> BTreeMap<String, u64> {
    let mut sequences = BTreeMap::new();
    for (_, receipt) in view.world().soracloud_runtime_receipts().iter() {
        let Some(hash) = select_hash(receipt) else {
            continue;
        };
        let key = hash_cache_name(hash);
        sequences
            .entry(key)
            .and_modify(|sequence: &mut u64| {
                *sequence = (*sequence).max(receipt.emitted_sequence);
            })
            .or_insert(receipt.emitted_sequence);
    }
    sequences
}

fn collect_fixed_bucket_candidates(
    root: &Path,
    bucket_name: &str,
    observation_sequences: &BTreeMap<String, u64>,
) -> eyre::Result<Vec<CachePruneCandidate>> {
    let mut candidates = Vec::new();
    if !root.exists() {
        return Ok(candidates);
    }

    for entry in fs::read_dir(root).wrap_err_with(|| format!("read {}", root.display()))? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let file_name = entry.file_name().to_string_lossy().into_owned();
        candidates.push(CachePruneCandidate {
            path: entry.path(),
            stable_key: format!("{bucket_name}/{file_name}"),
            bytes: entry.metadata()?.len(),
            observation_sequence: observation_sequences.get(&file_name).copied().unwrap_or(0),
        });
    }

    Ok(candidates)
}

fn prune_cache_bucket(
    mut candidates: Vec<CachePruneCandidate>,
    budget_bytes: u64,
) -> eyre::Result<()> {
    let mut retained_bytes = candidates.iter().fold(0u64, |total, candidate| {
        total.saturating_add(candidate.bytes)
    });
    if retained_bytes <= budget_bytes {
        return Ok(());
    }

    candidates.sort_by(|left, right| {
        left.observation_sequence
            .cmp(&right.observation_sequence)
            .then_with(|| left.stable_key.cmp(&right.stable_key))
    });

    for candidate in candidates {
        if retained_bytes <= budget_bytes {
            break;
        }
        fs::remove_file(&candidate.path).wrap_err_with(|| {
            format!("prune Soracloud runtime cache {}", candidate.path.display())
        })?;
        retained_bytes = retained_bytes.saturating_sub(candidate.bytes);
    }

    Ok(())
}

fn execute_asset_local_read(
    request: &SoracloudLocalReadRequest,
    context: &ResolvedLocalReadContext,
    state_dir: &Path,
    maximum_artifact_bytes: u64,
) -> Result<SoracloudLocalReadResponse, SoracloudRuntimeExecutionError> {
    let Some(artifact) =
        resolve_asset_artifact(&context.bundle, &context.handler, &request.handler_path)
    else {
        return Err(SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::InvalidRequest,
            format!(
                "asset handler `{}` on service `{}` cannot resolve request path `{}`",
                context.handler.handler_name, request.service_name, request.handler_path
            ),
        ));
    };
    let cache_path = state_dir
        .join("artifacts")
        .join(hash_cache_name(artifact.artifact_hash));
    let response_bytes = read_and_verify_cached_artifact(
        &cache_path,
        artifact.artifact_hash,
        maximum_artifact_bytes,
    )?;
    let result_commitment = asset_result_commitment(artifact.artifact_hash, &response_bytes);
    let runtime_receipt = match context.handler.certified_response {
        SoraCertifiedResponsePolicyV1::AuditReceipt => Some(context_local_read_receipt(
            request,
            context,
            result_commitment,
        )),
        SoraCertifiedResponsePolicyV1::StateCommitment => None,
        SoraCertifiedResponsePolicyV1::None => {
            return Err(SoracloudRuntimeExecutionError::new(
                SoracloudRuntimeExecutionErrorKind::InvalidRequest,
                format!(
                    "asset handler `{}` cannot serve an uncertified fast-path response",
                    context.handler.handler_name
                ),
            ));
        }
    };

    Ok(SoracloudLocalReadResponse {
        response_bytes,
        content_type: Some(content_type_for_path(&artifact.artifact_path).to_owned()),
        content_encoding: None,
        cache_control: Some("public, max-age=60".to_owned()),
        bindings: vec![iroha_core::soracloud_runtime::SoracloudLocalReadBinding {
            binding_name: None,
            state_key: None,
            payload_commitment: None,
            artifact_hash: Some(artifact.artifact_hash),
        }],
        result_commitment,
        certified_by: context.handler.certified_response,
        runtime_receipt,
    })
}

fn execute_query_local_read(
    view: &StateView<'_>,
    request: &SoracloudLocalReadRequest,
    context: &ResolvedLocalReadContext,
    state_dir: &Path,
    egress: &iroha_config::parameters::actual::SoracloudRuntimeEgress,
    hf_config: &iroha_config::parameters::actual::SoracloudRuntimeHuggingFace,
    hf_inference_credential_provider: Option<
        &dyn crate::soracloud_hf_credential::SoracloudHfInferenceCredentialProviderV1,
    >,
    hf_local_workers: &SharedHfLocalRunnerWorkers,
    host_violation_reporter: &Arc<SoracloudModelHostViolationReporter>,
    ivm_runtime_cache: &SoracloudPreparedRuntimeCache,
) -> Result<SoracloudLocalReadResponse, SoracloudRuntimeExecutionError> {
    if let Some(binding) =
        iroha_core::soracloud_runtime::soracloud_hf_generated_source_binding(&context.bundle)
    {
        return execute_generated_hf_local_read(
            view,
            request,
            context,
            state_dir,
            hf_config,
            hf_inference_credential_provider,
            hf_local_workers,
            host_violation_reporter,
            &binding,
        );
    }

    let bundle_cache_path = state_dir
        .join("artifacts")
        .join(hash_cache_name(context.bundle.container.bundle_hash));
    let prepared = ivm_runtime_cache
        .prepare(&bundle_cache_path, context.bundle.container.bundle_hash)
        .map_err(|error| {
            SoracloudRuntimeExecutionError::new(
                error.kind,
                format!(
                    "prepare Soracloud query bundle for service `{}` revision `{}`: {}",
                    request.service_name, request.service_version, error.message,
                ),
            )
        })?;
    let Some(entry_pc) = prepared.entrypoint_pc(context.handler.entrypoint.as_ref()) else {
        return Err(SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Internal,
            format!(
                "query handler `{}` on service `{}` revision `{}` is missing entrypoint `{}`",
                context.handler.handler_name,
                request.service_name,
                request.service_version,
                context.handler.entrypoint,
            ),
        ));
    };
    let mut vm = ivm_runtime_cache.checkout(&prepared).map_err(|error| {
        SoracloudRuntimeExecutionError::new(
            error.kind,
            format!(
                "checkout Soracloud query runtime for service `{}` revision `{}`: {}",
                request.service_name, request.service_version, error.message,
            ),
        )
    })?;

    let body_tlv = local_read_request_body_tlv_bytes(request).map_err(|error| {
        SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::InvalidRequest,
            format!(
                "encode Soracloud query body for service `{}` handler `{}`: {}",
                request.service_name,
                request.handler_name,
                vm_error_label(&error),
            ),
        )
    })?;
    let metadata_tlv = local_read_request_metadata_tlv_bytes(request)?;
    let public_inputs = local_read_public_inputs(&body_tlv, &metadata_tlv, request.observed_height)
        .map_err(|error| {
            SoracloudRuntimeExecutionError::new(
                SoracloudRuntimeExecutionErrorKind::Internal,
                format!(
                    "prepare Soracloud query public inputs for service `{}` handler `{}`: {}",
                    request.service_name,
                    request.handler_name,
                    vm_error_label(&error),
                ),
            )
        })?;

    let committed_entries =
        collect_committed_service_state_entries(view, request.service_name.as_str());
    let host = SoracloudIvmHost::new(
        local_read_execution_request(request, context),
        state_dir.to_path_buf(),
        egress.clone(),
        committed_entries,
    )
    .with_public_inputs(public_inputs);
    vm.set_host(host);
    vm.set_program_counter(entry_pc).map_err(|error| {
        SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Internal,
            format!(
                "position Soracloud query bundle entrypoint `{}` for service `{}` revision `{}`: {}",
                context.handler.entrypoint,
                request.service_name,
                request.service_version,
                vm_error_label(&error),
            ),
        )
    })?;

    let body_ptr = vm.alloc_host_tlv(&body_tlv).map_err(|error| {
        SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Internal,
            format!(
                "stage Soracloud query body for service `{}` handler `{}`: {}",
                request.service_name,
                request.handler_name,
                vm_error_label(&error),
            ),
        )
    })?;
    let metadata_ptr = vm.alloc_host_tlv(&metadata_tlv).map_err(|error| {
        SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Internal,
            format!(
                "stage Soracloud query metadata for service `{}` handler `{}`: {}",
                request.service_name,
                request.handler_name,
                vm_error_label(&error),
            ),
        )
    })?;
    vm.set_register(10, body_ptr);
    vm.set_register(11, metadata_ptr);
    vm.set_register(12, request.observed_height);
    vm.run().map_err(|error| {
        let error_label = vm_error_label(&error);
        let error_detail = vm
            .last_diagnostic()
            .and_then(|diagnostic| diagnostic.context.syscall)
            .map_or_else(
                || error_label.to_owned(),
                |syscall| format!("{error_label}(0x{syscall:02x})"),
            );
        SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Internal,
            format!(
                "execute Soracloud query handler `{}` on service `{}` revision `{}`: {}",
                context.handler.handler_name,
                request.service_name,
                request.service_version,
                error_detail,
            ),
        )
    })?;

    let (response_bytes, content_type) = decode_local_read_vm_output(&vm, request, context)?;
    let Some(host) = vm
        .host_mut_any()
        .and_then(|host| host.downcast_mut::<SoracloudIvmHost>())
    else {
        return Err(SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Internal,
            format!(
                "local Soracloud query host for service `{}` handler `{}` is unavailable after execution",
                request.service_name, request.handler_name
            ),
        ));
    };
    if host.has_local_read_side_effects() {
        return Err(SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Internal,
            format!(
                "query handler `{}` on service `{}` attempted to mutate Soracloud runtime state during a public local read",
                context.handler.handler_name, request.service_name
            ),
        ));
    }
    let bindings = host.local_read_bindings();
    let result_commitment = Hash::new(&response_bytes);
    let runtime_receipt = match context.handler.certified_response {
        SoraCertifiedResponsePolicyV1::AuditReceipt => Some(context_local_read_receipt(
            request,
            context,
            result_commitment,
        )),
        SoraCertifiedResponsePolicyV1::StateCommitment => None,
        SoraCertifiedResponsePolicyV1::None => {
            return Err(SoracloudRuntimeExecutionError::new(
                SoracloudRuntimeExecutionErrorKind::InvalidRequest,
                format!(
                    "query handler `{}` cannot serve an uncertified fast-path response",
                    context.handler.handler_name
                ),
            ));
        }
    };

    Ok(SoracloudLocalReadResponse {
        response_bytes,
        content_type,
        content_encoding: None,
        cache_control: Some("no-store".to_owned()),
        bindings,
        result_commitment,
        certified_by: context.handler.certified_response,
        runtime_receipt,
    })
}

fn local_read_execution_request(
    request: &SoracloudLocalReadRequest,
    context: &ResolvedLocalReadContext,
) -> SoracloudOrderedMailboxExecutionRequest {
    let execution_sequence = next_authoritative_observation_sequence_from_view(
        request.service_name.as_str(),
        request.observed_height,
    );
    let mailbox_message = SoraServiceMailboxMessageV1 {
        schema_version: SORA_SERVICE_MAILBOX_MESSAGE_VERSION_V1,
        message_id: Hash::new(Encode::encode(&(
            "soracloud:local-read:v1",
            request.service_name.as_str(),
            request.service_version.as_str(),
            request.handler_name.as_str(),
            request.request_commitment,
        ))),
        from_service: context.deployment.service_name.clone(),
        from_handler: context.handler.handler_name.clone(),
        to_service: context.deployment.service_name.clone(),
        to_handler: context.handler.handler_name.clone(),
        payload_bytes: request.request_body.clone(),
        payload_commitment: request.request_commitment,
        enqueue_sequence: execution_sequence,
        available_after_sequence: execution_sequence,
        expires_at_sequence: None,
    };
    SoracloudOrderedMailboxExecutionRequest {
        observed_height: request.observed_height,
        observed_block_hash: request.observed_block_hash,
        execution_sequence,
        deployment: context.deployment.clone(),
        bundle: context.bundle.clone(),
        handler: Some(context.handler.clone()),
        mailbox_message,
        runtime_state: None,
        authoritative_pending_mailbox_messages: 0,
    }
}

fn local_read_request_body_tlv_bytes(
    request: &SoracloudLocalReadRequest,
) -> Result<Vec<u8>, VMError> {
    mailbox_payload_tlv_bytes(&request.request_body)
}

fn local_read_request_metadata_tlv_bytes(
    request: &SoracloudLocalReadRequest,
) -> Result<Vec<u8>, SoracloudRuntimeExecutionError> {
    let request_headers = request
        .request_headers
        .iter()
        .map(|(key, value)| (key.clone(), norito::json::Value::from(value.clone())))
        .collect::<norito::json::Map>();
    let mut metadata = norito::json::Map::new();
    metadata.insert(
        "schema_version".to_owned(),
        norito::json::Value::from(u64::from(1_u16)),
    );
    metadata.insert(
        "observed_height".to_owned(),
        norito::json::Value::from(request.observed_height),
    );
    metadata.insert(
        "observed_block_hash".to_owned(),
        request
            .observed_block_hash
            .map(|hash| norito::json::Value::from(hash.to_string()))
            .unwrap_or(norito::json::Value::Null),
    );
    metadata.insert(
        "service_name".to_owned(),
        norito::json::Value::from(request.service_name.clone()),
    );
    metadata.insert(
        "service_version".to_owned(),
        norito::json::Value::from(request.service_version.clone()),
    );
    metadata.insert(
        "handler_name".to_owned(),
        norito::json::Value::from(request.handler_name.clone()),
    );
    metadata.insert(
        "request_method".to_owned(),
        norito::json::Value::from(request.request_method.clone()),
    );
    metadata.insert(
        "request_path".to_owned(),
        norito::json::Value::from(request.request_path.clone()),
    );
    metadata.insert(
        "handler_path".to_owned(),
        norito::json::Value::from(request.handler_path.clone()),
    );
    metadata.insert(
        "request_query".to_owned(),
        request
            .request_query
            .clone()
            .map(norito::json::Value::from)
            .unwrap_or(norito::json::Value::Null),
    );
    metadata.insert(
        "request_headers".to_owned(),
        norito::json::Value::Object(request_headers),
    );
    metadata.insert(
        "request_commitment".to_owned(),
        norito::json::Value::from(request.request_commitment.to_string()),
    );
    metadata.insert(
        "request_body_bytes".to_owned(),
        norito::json::Value::from(u64::try_from(request.request_body.len()).unwrap_or(u64::MAX)),
    );
    metadata.insert(
        "request_body_is_tlv".to_owned(),
        norito::json::Value::from(
            ivm::pointer_abi::validate_tlv_bytes(&request.request_body).is_ok(),
        ),
    );
    let metadata_value = norito::json::Value::Object(metadata);
    let metadata_json = Json::from_norito_value_ref(&metadata_value).map_err(|error| {
        SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Internal,
            format!(
                "serialize Soracloud query metadata JSON for service `{}` handler `{}`: {error}",
                request.service_name, request.handler_name
            ),
        )
    })?;
    let metadata_bytes = norito::to_bytes(&metadata_json).map_err(|error| {
        SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Internal,
            format!(
                "serialize Soracloud query metadata for service `{}` handler `{}`: {error}",
                request.service_name, request.handler_name
            ),
        )
    })?;
    Ok(make_pointer_tlv(PointerType::Json, &metadata_bytes))
}

fn public_input_name(name: &str) -> Result<Name, VMError> {
    Name::from_str(name).map_err(|_| VMError::NoritoInvalid)
}

fn public_input_int_tlv(value: u64) -> Result<Vec<u8>, VMError> {
    let value = i64::try_from(value).unwrap_or(i64::MAX);
    let bytes = norito::to_bytes(&value).map_err(|_| VMError::NoritoInvalid)?;
    Ok(make_pointer_tlv(PointerType::NoritoBytes, &bytes))
}

fn insert_public_input_aliases(
    inputs: &mut BTreeMap<Name, Vec<u8>>,
    aliases: &[&str],
    value: &[u8],
) -> Result<(), VMError> {
    for alias in aliases {
        inputs.insert(public_input_name(alias)?, value.to_vec());
    }
    Ok(())
}

fn pointer_tlv_payload(tlv_bytes: &[u8]) -> &[u8] {
    ivm::pointer_abi::validate_tlv_bytes(tlv_bytes)
        .map(|tlv| tlv.payload)
        .unwrap_or(tlv_bytes)
}

fn json_value_from_tlv(tlv_bytes: &[u8]) -> Result<norito::json::Value, VMError> {
    let tlv = ivm::pointer_abi::validate_tlv_bytes(tlv_bytes).map_err(|_| VMError::DecodeError)?;
    if tlv.type_id != PointerType::Json {
        return Err(VMError::DecodeError);
    }
    match norito::decode_from_bytes::<Json>(tlv.payload) {
        Ok(json) => json
            .try_into_any_norito::<norito::json::Value>()
            .map_err(|_| VMError::DecodeError),
        Err(_) => {
            let value = norito::json::from_slice::<norito::json::Value>(tlv.payload)
                .map_err(|_| VMError::DecodeError)?;
            Ok(value)
        }
    }
}

fn json_pointer_response_payload(payload: &[u8]) -> Vec<u8> {
    norito::decode_from_bytes::<Json>(payload)
        .map_or_else(|_| payload.to_vec(), |json| json.get().as_bytes().to_vec())
}

fn trigger_event_json_tlv(fields: norito::json::Map) -> Result<Vec<u8>, VMError> {
    let value = norito::json::Value::Object(fields);
    let json = Json::from_norito_value_ref(&value).map_err(|_| VMError::DecodeError)?;
    let bytes = norito::to_bytes(&json).map_err(|_| VMError::NoritoInvalid)?;
    Ok(make_pointer_tlv(PointerType::Json, &bytes))
}

fn local_read_public_inputs(
    body_tlv: &[u8],
    metadata_tlv: &[u8],
    observed_height: u64,
) -> Result<BTreeMap<Name, Vec<u8>>, VMError> {
    let mut inputs = BTreeMap::new();
    let mut trigger_event = norito::json::Map::new();
    trigger_event.insert(
        "_request_body".to_owned(),
        norito::json::Value::from(hex::encode(pointer_tlv_payload(body_tlv))),
    );
    trigger_event.insert(
        "_request_meta".to_owned(),
        json_value_from_tlv(metadata_tlv)?,
    );
    trigger_event.insert(
        "observed_height".to_owned(),
        norito::json::Value::from(observed_height),
    );
    let trigger_event_tlv = trigger_event_json_tlv(trigger_event)?;
    insert_public_input_aliases(
        &mut inputs,
        &["trigger_event_json", "event", "entrypoint_payload"],
        &trigger_event_tlv,
    )?;
    insert_public_input_aliases(
        &mut inputs,
        &[
            "_request_body",
            "request_body",
            "body",
            "payload",
            "arg0",
            "param0",
        ],
        body_tlv,
    )?;
    insert_public_input_aliases(
        &mut inputs,
        &[
            "_request_meta",
            "request_meta",
            "metadata",
            "meta",
            "arg1",
            "param1",
        ],
        metadata_tlv,
    )?;
    let observed_height_tlv = public_input_int_tlv(observed_height)?;
    insert_public_input_aliases(
        &mut inputs,
        &["observed_height", "height", "arg2", "param2"],
        &observed_height_tlv,
    )?;
    Ok(inputs)
}

fn ordered_mailbox_public_inputs(
    payload_tlv: &[u8],
    execution_sequence: u64,
    observed_height: u64,
) -> Result<BTreeMap<Name, Vec<u8>>, VMError> {
    let mut inputs = BTreeMap::new();
    let mut trigger_event = norito::json::Map::new();
    trigger_event.insert(
        "_request_body".to_owned(),
        norito::json::Value::from(hex::encode(pointer_tlv_payload(payload_tlv))),
    );
    trigger_event.insert(
        "execution_sequence".to_owned(),
        norito::json::Value::from(execution_sequence),
    );
    trigger_event.insert(
        "observed_height".to_owned(),
        norito::json::Value::from(observed_height),
    );
    let trigger_event_tlv = trigger_event_json_tlv(trigger_event)?;
    insert_public_input_aliases(
        &mut inputs,
        &["trigger_event_json", "event", "entrypoint_payload"],
        &trigger_event_tlv,
    )?;
    insert_public_input_aliases(
        &mut inputs,
        &[
            "_request_body",
            "request_body",
            "body",
            "payload",
            "arg0",
            "param0",
        ],
        payload_tlv,
    )?;
    let execution_sequence_tlv = public_input_int_tlv(execution_sequence)?;
    insert_public_input_aliases(
        &mut inputs,
        &["execution_sequence", "sequence", "arg1", "param1"],
        &execution_sequence_tlv,
    )?;
    let observed_height_tlv = public_input_int_tlv(observed_height)?;
    insert_public_input_aliases(
        &mut inputs,
        &["observed_height", "height", "arg2", "param2"],
        &observed_height_tlv,
    )?;
    Ok(inputs)
}

fn decode_local_read_vm_output(
    vm: &IVM,
    request: &SoracloudLocalReadRequest,
    context: &ResolvedLocalReadContext,
) -> Result<(Vec<u8>, Option<String>), SoracloudRuntimeExecutionError> {
    decode_vm_output(
        vm,
        "query",
        context.handler.handler_name.as_ref(),
        request.service_name.as_str(),
        request.service_version.as_str(),
    )
}

fn decode_ordered_mailbox_vm_output(
    vm: &IVM,
    request: &SoracloudOrderedMailboxExecutionRequest,
) -> Result<(Vec<u8>, Option<String>), SoracloudRuntimeExecutionError> {
    let handler_name = request
        .handler
        .as_ref()
        .map(|handler| handler.handler_name.as_ref())
        .unwrap_or_else(|| request.mailbox_message.to_handler.as_ref());
    let execution_kind = match request
        .handler
        .as_ref()
        .map(|handler| handler.class)
        .unwrap_or(SoraServiceHandlerClassV1::Update)
    {
        SoraServiceHandlerClassV1::Update => "update",
        SoraServiceHandlerClassV1::PrivateUpdate => "private update",
        SoraServiceHandlerClassV1::Query => "query",
        SoraServiceHandlerClassV1::Asset => "asset",
    };
    decode_vm_output(
        vm,
        execution_kind,
        handler_name,
        request.deployment.service_name.as_ref(),
        request.deployment.current_service_version.as_str(),
    )
}

fn decode_vm_output(
    vm: &IVM,
    execution_kind: &str,
    handler_name: &str,
    service_name: &str,
    service_version: &str,
) -> Result<(Vec<u8>, Option<String>), SoracloudRuntimeExecutionError> {
    let response_ptr = vm.register(10);
    if response_ptr == 0 {
        return Ok((Vec::new(), None));
    }
    let tlv = vm.validate_tlv(response_ptr).map_err(|error| {
        SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Internal,
            format!(
                "{execution_kind} handler `{handler_name}` on service `{service_name}` revision `{service_version}` returned an invalid pointer: {}",
                vm_error_label(&error),
            ),
        )
    })?;
    let (response_bytes, content_type) = match tlv.type_id {
        PointerType::Json => (
            json_pointer_response_payload(tlv.payload),
            Some("application/json".to_owned()),
        ),
        PointerType::Blob => (
            tlv.payload.to_vec(),
            Some("application/octet-stream".to_owned()),
        ),
        PointerType::NoritoBytes => (
            tlv.payload.to_vec(),
            Some("application/x-norito".to_owned()),
        ),
        other => {
            return Err(SoracloudRuntimeExecutionError::new(
                SoracloudRuntimeExecutionErrorKind::Internal,
                format!(
                    "{execution_kind} handler `{handler_name}` on service `{service_name}` revision `{service_version}` returned unsupported pointer type {:?}",
                    other,
                ),
            ));
        }
    };
    Ok((response_bytes, content_type))
}

fn execute_generated_hf_local_read(
    view: &StateView<'_>,
    request: &SoracloudLocalReadRequest,
    context: &ResolvedLocalReadContext,
    state_dir: &Path,
    hf_config: &iroha_config::parameters::actual::SoracloudRuntimeHuggingFace,
    hf_inference_credential_provider: Option<
        &dyn crate::soracloud_hf_credential::SoracloudHfInferenceCredentialProviderV1,
    >,
    hf_local_workers: &SharedHfLocalRunnerWorkers,
    host_violation_reporter: &Arc<SoracloudModelHostViolationReporter>,
    binding: &iroha_core::soracloud_runtime::SoracloudHfGeneratedSourceBinding,
) -> Result<SoracloudLocalReadResponse, SoracloudRuntimeExecutionError> {
    match context.handler.handler_name.as_ref() {
        "metadata" => execute_generated_hf_metadata_local_read(
            request, context, state_dir, hf_config, binding,
        ),
        "infer" => execute_generated_hf_infer_local_read(
            view,
            request,
            context,
            state_dir,
            hf_config,
            hf_inference_credential_provider,
            hf_local_workers,
            host_violation_reporter,
            binding,
        ),
        other => Err(SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::InvalidRequest,
            format!("unsupported generated HF handler `{other}`"),
        )),
    }
}

fn execute_generated_hf_metadata_local_read(
    request: &SoracloudLocalReadRequest,
    context: &ResolvedLocalReadContext,
    state_dir: &Path,
    hf_config: &iroha_config::parameters::actual::SoracloudRuntimeHuggingFace,
    binding: &iroha_core::soracloud_runtime::SoracloudHfGeneratedSourceBinding,
) -> Result<SoracloudLocalReadResponse, SoracloudRuntimeExecutionError> {
    ensure_generated_hf_execution_host_ready(
        context.hf_execution_host.as_ref(),
        false,
        request.service_name.as_str(),
        &binding.source_id,
    )?;
    let import_manifest =
        read_hf_import_manifest(state_dir, &binding.source_id).map_err(|error| {
            SoracloudRuntimeExecutionError::new(
                SoracloudRuntimeExecutionErrorKind::Internal,
                format!(
                    "read generated HF import manifest for source `{}`: {error}",
                    binding.source_id
                ),
            )
        })?;
    let imported_total_bytes = import_manifest.as_ref().map_or(0, |manifest| {
        manifest.imported_files.iter().fold(0_u64, |total, file| {
            total.saturating_add(file.content_length)
        })
    });
    let response = HfGeneratedMetadataResponse {
        schema_version: HF_LOCAL_IMPORT_SCHEMA_VERSION_V1,
        source_id: binding.source_id.clone(),
        repo_id: binding.repo_id.clone(),
        requested_revision: binding.resolved_revision.clone(),
        resolved_commit: import_manifest
            .as_ref()
            .and_then(|manifest| manifest.resolved_commit.clone()),
        model_name: binding.model_name.clone(),
        adapter_id: import_manifest
            .as_ref()
            .map(|manifest| manifest.adapter_id.clone())
            .unwrap_or_else(|| "hf.shared.v1".to_owned()),
        pipeline_tag: import_manifest
            .as_ref()
            .and_then(|manifest| manifest.pipeline_tag.clone()),
        library_name: import_manifest
            .as_ref()
            .and_then(|manifest| manifest.library_name.clone()),
        tags: import_manifest
            .as_ref()
            .map(|manifest| manifest.tags.clone())
            .unwrap_or_default(),
        imported: import_manifest.is_some(),
        imported_at_ms: import_manifest
            .as_ref()
            .map(|manifest| manifest.imported_at_ms),
        imported_file_count: import_manifest
            .as_ref()
            .map(|manifest| u32::try_from(manifest.imported_files.len()).unwrap_or(u32::MAX))
            .unwrap_or(0),
        imported_total_bytes,
        imported_files: import_manifest
            .as_ref()
            .map(|manifest| manifest.imported_files.clone())
            .unwrap_or_default(),
        skipped_files: import_manifest
            .as_ref()
            .map(|manifest| manifest.skipped_files.clone())
            .unwrap_or_default(),
        import_error: import_manifest
            .as_ref()
            .and_then(|manifest| manifest.import_error.clone()),
        inference_local_enabled: hf_config.local_execution_enabled,
        inference_bridge_enabled: hf_config.allow_inference_bridge_fallback
            && hf_config.inference_credential_provider.is_some(),
    };
    let response_bytes = norito::json::to_vec(&response).map_err(|error| {
        SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Internal,
            format!("serialize generated HF metadata response: {error}"),
        )
    })?;
    let result_commitment = Hash::new(&response_bytes);
    Ok(SoracloudLocalReadResponse {
        response_bytes,
        content_type: Some("application/json".to_owned()),
        content_encoding: None,
        cache_control: Some("no-store".to_owned()),
        bindings: Vec::new(),
        result_commitment,
        certified_by: context.handler.certified_response,
        runtime_receipt: Some(context_local_read_receipt(
            request,
            context,
            result_commitment,
        )),
    })
}

fn execute_generated_hf_infer_local_read(
    view: &StateView<'_>,
    request: &SoracloudLocalReadRequest,
    context: &ResolvedLocalReadContext,
    state_dir: &Path,
    hf_config: &iroha_config::parameters::actual::SoracloudRuntimeHuggingFace,
    hf_inference_credential_provider: Option<
        &dyn crate::soracloud_hf_credential::SoracloudHfInferenceCredentialProviderV1,
    >,
    hf_local_workers: &SharedHfLocalRunnerWorkers,
    host_violation_reporter: &Arc<SoracloudModelHostViolationReporter>,
    binding: &iroha_core::soracloud_runtime::SoracloudHfGeneratedSourceBinding,
) -> Result<SoracloudLocalReadResponse, SoracloudRuntimeExecutionError> {
    if !request.request_method.eq_ignore_ascii_case("POST") {
        return Err(SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::InvalidRequest,
            "generated HF `/infer` only supports POST requests",
        ));
    }
    ensure_generated_hf_execution_host_ready(
        context.hf_execution_host.as_ref(),
        true,
        request.service_name.as_str(),
        &binding.source_id,
    )?;
    let bridge_fallback_opt_in = request
        .request_headers
        .get(HF_ALLOW_BRIDGE_FALLBACK_HEADER_V1)
        .is_some_and(|value| {
            value.eq_ignore_ascii_case("1")
                || value.eq_ignore_ascii_case("true")
                || value.eq_ignore_ascii_case("yes")
        });
    let local_error = if hf_config.local_execution_enabled {
        match execute_generated_hf_local_runner(
            request,
            context,
            state_dir,
            hf_config,
            hf_local_workers,
            binding,
        ) {
            Ok(response) => return Ok(response),
            Err(error) => {
                report_generated_hf_runtime_execution_failure(
                    host_violation_reporter,
                    view,
                    context.hf_execution_host.as_ref(),
                    binding.source_id.as_str(),
                    &error,
                );
                Some(error)
            }
        }
    } else {
        None
    };

    let bridge_response = if hf_config.allow_inference_bridge_fallback && bridge_fallback_opt_in {
        Some(execute_generated_hf_inference_bridge_local_read(
            request,
            context,
            hf_config,
            hf_inference_credential_provider,
            binding,
        ))
    } else {
        None
    };

    match (local_error, bridge_response) {
        (_, Some(Ok(response))) => Ok(response),
        (Some(local_error), Some(Err(bridge_error))) => Err(SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Unavailable,
            format!(
                "generated HF local execution for source `{}` failed: {}; bridge fallback also failed: {}",
                binding.source_id, local_error.message, bridge_error.message
            ),
        )),
        (Some(local_error), None) => Err(local_error),
        (None, Some(Err(bridge_error))) => Err(bridge_error),
        (None, None) => Err(SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Unavailable,
            format!(
                "generated HF inference for source `{}` has no enabled runtime backend",
                binding.source_id
            ),
        )),
    }
}

fn prepare_hf_local_runner(
    state_dir: &Path,
    hf_config: &iroha_config::parameters::actual::SoracloudRuntimeHuggingFace,
    source: HfLocalRunnerSource<'_>,
    operation: &str,
) -> Result<PreparedHfLocalRunner, SoracloudRuntimeExecutionError> {
    let Some(import_manifest) =
        read_hf_import_manifest(state_dir, source.source_id).map_err(|error| {
            SoracloudRuntimeExecutionError::new(
                SoracloudRuntimeExecutionErrorKind::Internal,
                format!(
                    "read generated HF import manifest for source `{}` before {operation}: {error}",
                    source.source_id
                ),
            )
        })?
    else {
        return Err(SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Unavailable,
            format!(
                "generated HF source `{}` is not imported into the local cache yet",
                source.source_id
            ),
        ));
    };
    if let Some(import_error) = import_manifest.import_error.as_ref() {
        return Err(SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Unavailable,
            format!(
                "generated HF source `{}` is blocked by a local import error: {import_error}",
                source.source_id
            ),
        ));
    }

    let runner_script_path = ensure_hf_local_runner_script(state_dir).map_err(|error| {
        SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Internal,
            format!(
                "materialize embedded HF local runner for source `{}`: {error}",
                source.source_id
            ),
        )
    })?;
    let source_files_dir = hf_local_source_files_root(state_dir, source.source_id);
    let nullable_string = |value: Option<String>| {
        value
            .map(norito::json::Value::from)
            .unwrap_or(norito::json::Value::Null)
    };
    let request_fields = norito::json::Map::from_iter([
        (
            "schema_version".to_owned(),
            norito::json::Value::from(HF_LOCAL_RUNNER_REQUEST_SCHEMA_VERSION_V1),
        ),
        (
            "source_id".to_owned(),
            norito::json::Value::from(source.source_id.to_owned()),
        ),
        (
            "repo_id".to_owned(),
            norito::json::Value::from(source.repo_id.to_owned()),
        ),
        (
            "resolved_revision".to_owned(),
            norito::json::Value::from(source.resolved_revision.to_owned()),
        ),
        (
            "model_name".to_owned(),
            norito::json::Value::from(source.model_name.to_owned()),
        ),
        (
            "adapter_id".to_owned(),
            norito::json::Value::from(import_manifest.adapter_id.clone()),
        ),
        (
            "pipeline_tag".to_owned(),
            nullable_string(import_manifest.pipeline_tag.clone()),
        ),
        (
            "library_name".to_owned(),
            nullable_string(import_manifest.library_name.clone()),
        ),
        (
            "source_files_dir".to_owned(),
            norito::json::Value::from(source_files_dir.display().to_string()),
        ),
    ]);
    let worker_cache_key = HfLocalRunnerWorkerCacheKey {
        source_id: source.source_id.to_owned(),
        repo_id: source.repo_id.to_owned(),
        resolved_revision: source.resolved_revision.to_owned(),
        model_name: source.model_name.to_owned(),
        adapter_id: import_manifest.adapter_id,
        pipeline_tag: import_manifest.pipeline_tag,
        library_name: import_manifest.library_name,
        imported_at_ms: import_manifest.imported_at_ms,
        source_files_dir,
        runner_program: hf_config.local_runner_program.trim().to_owned(),
        runner_script_path,
        runner_script_revision: Hash::new(HF_LOCAL_RUNNER_SCRIPT_V1.as_bytes()).to_string(),
    };
    Ok(PreparedHfLocalRunner {
        request_fields,
        worker_cache_key,
    })
}

fn execute_generated_hf_local_runner(
    request: &SoracloudLocalReadRequest,
    context: &ResolvedLocalReadContext,
    state_dir: &Path,
    hf_config: &iroha_config::parameters::actual::SoracloudRuntimeHuggingFace,
    hf_local_workers: &SharedHfLocalRunnerWorkers,
    binding: &iroha_core::soracloud_runtime::SoracloudHfGeneratedSourceBinding,
) -> Result<SoracloudLocalReadResponse, SoracloudRuntimeExecutionError> {
    let mut prepared = prepare_hf_local_runner(
        state_dir,
        hf_config,
        HfLocalRunnerSource {
            source_id: &binding.source_id,
            repo_id: &binding.repo_id,
            resolved_revision: &binding.resolved_revision,
            model_name: &binding.model_name,
        },
        "local execution",
    )?;

    let request_body = if request.request_body.is_empty() {
        norito::json::Value::Object(norito::json::Map::new())
    } else {
        norito::json::from_slice::<norito::json::Value>(&request.request_body).map_err(|error| {
            SoracloudRuntimeExecutionError::new(
                SoracloudRuntimeExecutionErrorKind::InvalidRequest,
                format!("generated HF local inference expects a JSON request body: {error}"),
            )
        })?
    };

    prepared.request_fields.insert(
        "request_method".to_owned(),
        norito::json::Value::from(request.request_method.clone()),
    );
    prepared.request_fields.insert(
        "request_path".to_owned(),
        norito::json::Value::from(request.request_path.clone()),
    );
    prepared.request_fields.insert(
        "request_query".to_owned(),
        request
            .request_query
            .clone()
            .map(norito::json::Value::from)
            .unwrap_or(norito::json::Value::Null),
    );
    let request_headers = request
        .request_headers
        .iter()
        .map(|(key, value)| (key.clone(), norito::json::Value::from(value.clone())))
        .collect::<norito::json::Map>();
    prepared.request_fields.insert(
        "request_headers".to_owned(),
        norito::json::Value::Object(request_headers),
    );
    prepared
        .request_fields
        .insert("request_body".to_owned(), request_body);
    let runner_request = norito::json::Value::Object(prepared.request_fields);
    let runner_request_bytes = norito::json::to_vec(&runner_request).map_err(|error| {
        SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Internal,
            format!(
                "serialize local HF runner request for source `{}`: {error}",
                binding.source_id
            ),
        )
    })?;
    let output = execute_hf_local_runner_request(
        hf_local_workers,
        prepared.worker_cache_key,
        hf_config.local_runner_timeout,
        &runner_request_bytes,
    )?;
    let runner_response: norito::json::Value =
        norito::json::from_slice(&output).map_err(|error| {
            SoracloudRuntimeExecutionError::new(
                SoracloudRuntimeExecutionErrorKind::Internal,
                format!(
                    "decode local HF runner response for source `{}` as JSON: {error}",
                    binding.source_id
                ),
            )
        })?;
    let ok = runner_response
        .get("ok")
        .and_then(norito::json::Value::as_bool)
        .unwrap_or(false);
    if !ok {
        let message = runner_response
            .get("error")
            .and_then(norito::json::Value::as_object)
            .and_then(|error| error.get("message"))
            .and_then(norito::json::Value::as_str)
            .unwrap_or("local HF runner failed without an error message");
        return Err(SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Unavailable,
            format!(
                "generated HF local execution for source `{}` failed: {message}",
                binding.source_id
            ),
        ));
    }
    let response_json = runner_response
        .get("response_json")
        .cloned()
        .ok_or_else(|| {
            SoracloudRuntimeExecutionError::new(
                SoracloudRuntimeExecutionErrorKind::Internal,
                format!(
                    "local HF runner for source `{}` did not return `response_json`",
                    binding.source_id
                ),
            )
        })?;
    let response_bytes = norito::json::to_vec(&response_json).map_err(|error| {
        SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Internal,
            format!(
                "serialize local HF runner JSON response for source `{}`: {error}",
                binding.source_id
            ),
        )
    })?;
    let result_commitment = Hash::new(&response_bytes);
    Ok(SoracloudLocalReadResponse {
        response_bytes,
        content_type: runner_response
            .get("content_type")
            .and_then(norito::json::Value::as_str)
            .map(ToOwned::to_owned)
            .or_else(|| Some("application/json".to_owned())),
        content_encoding: None,
        cache_control: Some("no-store".to_owned()),
        bindings: Vec::new(),
        result_commitment,
        certified_by: context.handler.certified_response,
        runtime_receipt: Some(context_local_read_receipt(
            request,
            context,
            result_commitment,
        )),
    })
}

fn probe_hf_local_runner_for_source(
    state_dir: &Path,
    hf_config: &iroha_config::parameters::actual::SoracloudRuntimeHuggingFace,
    hf_local_workers: &SharedHfLocalRunnerWorkers,
    source_id: &str,
    source: &iroha_data_model::soracloud::SoraHfSourceRecordV1,
) -> Result<(), SoracloudRuntimeExecutionError> {
    if !hf_config.local_execution_enabled {
        return Err(SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Unavailable,
            format!(
                "generated HF local execution for source `{source_id}` requires `soracloud_runtime.hf.local_execution_enabled = true`"
            ),
        ));
    }
    let mut prepared = prepare_hf_local_runner(
        state_dir,
        hf_config,
        HfLocalRunnerSource {
            source_id,
            repo_id: &source.repo_id,
            resolved_revision: &source.resolved_revision,
            model_name: &source.model_name,
        },
        "local worker probe",
    )?;
    prepared.request_fields.insert(
        "request_method".to_owned(),
        norito::json::Value::from("GET"),
    );
    prepared.request_fields.insert(
        "request_path".to_owned(),
        norito::json::Value::from("/health"),
    );
    prepared
        .request_fields
        .insert("request_query".to_owned(), norito::json::Value::Null);
    prepared.request_fields.insert(
        "request_headers".to_owned(),
        norito::json::Value::Object(norito::json::Map::new()),
    );
    prepared.request_fields.insert(
        "request_body".to_owned(),
        norito::json::Value::Object(norito::json::Map::new()),
    );
    prepared
        .request_fields
        .insert("probe_only".to_owned(), norito::json::Value::Bool(true));
    let runner_request = norito::json::Value::Object(prepared.request_fields);
    let runner_request_bytes = norito::json::to_vec(&runner_request).map_err(|error| {
        SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Internal,
            format!("serialize local HF worker probe request for source `{source_id}`: {error}"),
        )
    })?;
    let output = execute_hf_local_runner_request(
        hf_local_workers,
        prepared.worker_cache_key,
        hf_config.local_runner_timeout,
        &runner_request_bytes,
    )?;
    let runner_response: norito::json::Value =
        norito::json::from_slice(&output).map_err(|error| {
            SoracloudRuntimeExecutionError::new(
                SoracloudRuntimeExecutionErrorKind::Internal,
                format!(
                    "decode local HF worker probe response for source `{source_id}` as JSON: {error}"
                ),
            )
        })?;
    let ok = runner_response
        .get("ok")
        .and_then(norito::json::Value::as_bool)
        .unwrap_or(false);
    if !ok {
        let message = runner_response
            .get("error")
            .and_then(norito::json::Value::as_object)
            .and_then(|error| error.get("message"))
            .and_then(norito::json::Value::as_str)
            .unwrap_or("local HF worker probe failed without an error message");
        return Err(SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Unavailable,
            format!("generated HF local worker probe for source `{source_id}` failed: {message}"),
        ));
    }
    Ok(())
}

fn execute_generated_hf_inference_bridge_local_read(
    request: &SoracloudLocalReadRequest,
    context: &ResolvedLocalReadContext,
    hf_config: &iroha_config::parameters::actual::SoracloudRuntimeHuggingFace,
    hf_inference_credential_provider: Option<
        &dyn crate::soracloud_hf_credential::SoracloudHfInferenceCredentialProviderV1,
    >,
    binding: &iroha_core::soracloud_runtime::SoracloudHfGeneratedSourceBinding,
) -> Result<SoracloudLocalReadResponse, SoracloudRuntimeExecutionError> {
    let Some(provider) = hf_inference_credential_provider else {
        return Err(SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Unavailable,
            format!(
                "generated HF inference for source `{}` requires a qualified runtime credential provider",
                binding.source_id
            ),
        ));
    };
    let mut url =
        hf_inference_url(&hf_config.inference_base_url, &binding.repo_id).map_err(|error| {
            SoracloudRuntimeExecutionError::new(
                SoracloudRuntimeExecutionErrorKind::Internal,
                format!("build generated HF inference URL: {error}"),
            )
        })?;
    url.set_query(request.request_query.as_deref());
    let provider_request =
        crate::soracloud_hf_credential::SoracloudHfAuthenticatedInferenceRequestV1::try_new(
            url.to_string(),
            request
                .request_headers
                .get("content-type")
                .cloned()
                .unwrap_or_else(|| "application/json".to_owned()),
            request.request_headers.get("accept").cloned(),
            request.request_body.clone(),
            hf_config.inference_max_response_bytes,
        )
        .map_err(|_| {
            SoracloudRuntimeExecutionError::new(
                SoracloudRuntimeExecutionErrorKind::InvalidRequest,
                "generated HF inference request exceeds the credential-provider boundary"
                    .to_owned(),
            )
        })?;
    let provider_response = provider
        .execute_authenticated(&provider_request)
        .map_err(|error| {
            use crate::soracloud_hf_credential::SoracloudHfCredentialProviderOperationErrorV1 as Error;
            let kind = if error == Error::Refused {
                SoracloudRuntimeExecutionErrorKind::InvalidRequest
            } else {
                SoracloudRuntimeExecutionErrorKind::Unavailable
            };
            SoracloudRuntimeExecutionError::new(
                kind,
                "authenticated HF inference provider refused or could not complete the request"
                    .to_owned(),
            )
        })?;
    let status = provider_response.status();
    let content_type = provider_response.content_type().map(ToOwned::to_owned);
    let content_encoding = provider_response.content_encoding().map(ToOwned::to_owned);
    if !(200..=299).contains(&status) {
        return Err(SoracloudRuntimeExecutionError::new(
            if (400..=499).contains(&status) {
                SoracloudRuntimeExecutionErrorKind::InvalidRequest
            } else {
                SoracloudRuntimeExecutionErrorKind::Unavailable
            },
            format!(
                "authenticated HF inference request for `{}` failed with status {}",
                binding.repo_id, status
            ),
        ));
    }
    let response_bytes = provider_response.into_body();
    let result_commitment = Hash::new(&response_bytes);
    Ok(SoracloudLocalReadResponse {
        response_bytes,
        content_type,
        content_encoding,
        cache_control: Some("no-store".to_owned()),
        bindings: Vec::new(),
        result_commitment,
        certified_by: context.handler.certified_response,
        runtime_receipt: Some(context_local_read_receipt(
            request,
            context,
            result_commitment,
        )),
    })
}

fn validate_local_runtime_snapshot(
    view: &StateView<'_>,
    snapshot: &SoracloudRuntimeSnapshot,
    request: &SoracloudLocalReadRequest,
) -> Result<(), SoracloudRuntimeExecutionError> {
    let committed_height = committed_height(view);
    let committed_block_hash = committed_block_hash(view);
    if request.observed_height != committed_height
        || request.observed_block_hash != committed_block_hash
    {
        return Err(SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Unavailable,
            format!(
                "local read snapshot is stale: request observed height/hash {:?}/{:?}, committed {:?}/{:?}",
                request.observed_height,
                request.observed_block_hash,
                committed_height,
                committed_block_hash
            ),
        ));
    }
    let snapshot_block_hash = parse_snapshot_hash(snapshot.observed_block_hash.as_deref())?;
    if !local_read_snapshot_covers_committed_state(
        snapshot.observed_height,
        snapshot_block_hash,
        committed_height,
        committed_block_hash,
    ) {
        return Err(SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Unavailable,
            format!(
                "runtime-manager hydration is behind committed state for service `{}`",
                request.service_name
            ),
        ));
    }
    let Some(service_versions) = snapshot.services.get(&request.service_name) else {
        return Err(SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Unavailable,
            format!(
                "service `{}` is not materialized in the node-local runtime snapshot",
                request.service_name
            ),
        ));
    };
    let Some(plan) = service_versions.get(&request.service_version) else {
        return Err(SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Unavailable,
            format!(
                "service `{}` revision `{}` is not materialized locally",
                request.service_name, request.service_version
            ),
        ));
    };
    if !plan.bundle_available_locally {
        return Err(SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Unavailable,
            format!(
                "service `{}` revision `{}` is not hydrated locally",
                request.service_name, request.service_version
            ),
        ));
    }
    Ok(())
}

fn local_read_snapshot_covers_committed_state(
    snapshot_height: u64,
    snapshot_block_hash: Option<Hash>,
    committed_height: u64,
    committed_block_hash: Option<Hash>,
) -> bool {
    if snapshot_height == committed_height {
        return snapshot_block_hash == committed_block_hash;
    }
    if snapshot_height > committed_height {
        return false;
    }
    committed_height.saturating_sub(snapshot_height) <= SORACLOUD_LOCAL_READ_MAX_SNAPSHOT_LAG_BLOCKS
}

fn validate_apartment_snapshot(
    view: &StateView<'_>,
    snapshot: &SoracloudRuntimeSnapshot,
    request: &SoracloudApartmentExecutionRequest,
) -> Result<(), SoracloudRuntimeExecutionError> {
    let committed_height = committed_height(view);
    let committed_block_hash = committed_block_hash(view);
    if request.observed_height != committed_height
        || request.observed_block_hash != committed_block_hash
    {
        return Err(SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Unavailable,
            format!(
                "apartment execution snapshot is stale: request observed height/hash {:?}/{:?}, committed {:?}/{:?}",
                request.observed_height,
                request.observed_block_hash,
                committed_height,
                committed_block_hash
            ),
        ));
    }
    if snapshot.observed_height != committed_height
        || parse_snapshot_hash(snapshot.observed_block_hash.as_deref())? != committed_block_hash
    {
        return Err(SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Unavailable,
            format!(
                "runtime-manager apartment snapshot is behind committed state for `{}`",
                request.apartment_name
            ),
        ));
    }
    if !snapshot.apartments.contains_key(&request.apartment_name) {
        return Err(SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Unavailable,
            format!(
                "apartment `{}` is not materialized in the node-local runtime snapshot",
                request.apartment_name
            ),
        ));
    }
    Ok(())
}

fn parse_apartment_autonomy_run_id(operation: &str) -> Option<&str> {
    let run_id = operation.strip_prefix(APARTMENT_AUTONOMY_OPERATION_PREFIX_V1)?;
    (!run_id.trim().is_empty()).then_some(run_id)
}

fn apartment_declares_hf_infer(record: &SoraAgentApartmentRecordV1) -> bool {
    record
        .manifest
        .tool_capabilities
        .iter()
        .any(|capability| capability.tool == "soracloud.hf.infer")
}

fn execute_apartment_autonomy_run(
    handle: &SoracloudRuntimeManagerHandle,
    view: &StateView<'_>,
    record: &SoraAgentApartmentRecordV1,
    request: SoracloudApartmentExecutionRequest,
    run_id: &str,
) -> Result<SoracloudApartmentExecutionResult, SoracloudRuntimeExecutionError> {
    if !apartment_declares_hf_infer(record) {
        return Ok(SoracloudApartmentExecutionResult {
            status: record.status,
            checkpoint_artifact_hash: None,
            journal_artifact_hash: None,
            result_commitment: apartment_result_commitment(
                &request.apartment_name,
                request.process_generation,
                &request.operation,
                request.request_commitment,
                record.status,
            ),
        });
    }

    if let Some((summary, journal_hash)) = read_apartment_autonomy_execution_summary(
        &handle.state_dir,
        &request.apartment_name,
        run_id,
    )? && summary.succeeded
    {
        return Ok(apartment_execution_result_from_summary(
            record.status,
            summary,
            journal_hash,
        ));
    }

    let run = record
        .autonomy_run_history
        .iter()
        .find(|run| run.run_id == run_id)
        .ok_or_else(|| {
            SoracloudRuntimeExecutionError::new(
                SoracloudRuntimeExecutionErrorKind::InvalidRequest,
                format!(
                    "apartment `{}` does not have approved autonomy run `{run_id}`",
                    request.apartment_name
                ),
            )
        })?;

    let resolved_service = resolve_generated_hf_apartment_service(view, record);
    let summary = if let Some((service_name, service_version)) = resolved_service {
        match execute_apartment_autonomy_service_request(
            handle,
            &request,
            run,
            &service_name,
            &service_version,
        ) {
            Ok((response, workflow_steps)) => successful_apartment_autonomy_summary(
                &request.apartment_name,
                run_id,
                &service_name,
                &service_version,
                response,
                request.process_generation,
                request.request_commitment,
                workflow_steps,
            ),
            Err(error) => failed_apartment_autonomy_summary(
                &request.apartment_name,
                run_id,
                Some(service_name),
                Some(service_version),
                error.message,
                request.process_generation,
                request.request_commitment,
                error.workflow_steps,
            ),
        }
    } else {
        failed_apartment_autonomy_summary(
            &request.apartment_name,
            run_id,
            None,
            None,
            "generated HF apartment does not have a locally resolved bound inference service"
                .to_owned(),
            request.process_generation,
            request.request_commitment,
            Vec::new(),
        )
    };

    let (summary, journal_hash) =
        persist_apartment_autonomy_execution_summary(&handle.state_dir, &summary)?;
    Ok(apartment_execution_result_from_summary(
        record.status,
        summary,
        journal_hash,
    ))
}

fn resolve_generated_hf_apartment_service(
    view: &StateView<'_>,
    record: &SoraAgentApartmentRecordV1,
) -> Option<(String, String)> {
    let SoraNetworkPolicyV1::Allowlist(allowed_hosts) = &record.manifest.network_egress else {
        return None;
    };
    let world = view.world();
    world
        .soracloud_service_deployments()
        .iter()
        .find_map(|(service_name, deployment)| {
            let service_label = service_name.to_string();
            let bundle = world.soracloud_service_revisions().get(&(
                service_label.clone(),
                deployment.current_service_version.clone(),
            ))?;
            let route = bundle.service.route.as_ref()?;
            if !allowed_hosts
                .iter()
                .any(|allowed| allowed.matches_host(&route.host))
            {
                return None;
            }
            if bundle.container_manifest_hash() != record.manifest.container.manifest_hash {
                return None;
            }
            soracloud_hf_generated_source_binding(bundle)?;
            Some((service_label, deployment.current_service_version.clone()))
        })
}

fn apartment_autonomy_local_read_request_with_value(
    request: &SoracloudApartmentExecutionRequest,
    service_name: &str,
    service_version: &str,
    request_value: &norito::json::Value,
    allow_bridge_fallback: bool,
) -> SoracloudLocalReadRequest {
    let request_body = norito::json::to_vec(request_value)
        .expect("Soracloud apartment request JSON encoding should be infallible");
    let request_headers = BTreeMap::from([
        ("accept".to_owned(), "application/json".to_owned()),
        ("content-type".to_owned(), "application/json".to_owned()),
        (
            HF_ALLOW_BRIDGE_FALLBACK_HEADER_V1.to_owned(),
            if allow_bridge_fallback {
                "1".to_owned()
            } else {
                "0".to_owned()
            },
        ),
    ]);
    let mut local_read = SoracloudLocalReadRequest {
        observed_height: request.observed_height,
        observed_block_hash: request.observed_block_hash,
        service_name: service_name.to_owned(),
        service_version: service_version.to_owned(),
        handler_name: APARTMENT_AUTONOMY_HANDLER_NAME_V1.to_owned(),
        handler_class: iroha_core::soracloud_runtime::SoracloudLocalReadKind::Query,
        request_method: "POST".to_owned(),
        request_path: APARTMENT_AUTONOMY_HANDLER_PATH_V1.to_owned(),
        handler_path: APARTMENT_AUTONOMY_HANDLER_PATH_V1.to_owned(),
        request_query: None,
        request_headers,
        request_body,
        request_commitment: Hash::new(b""),
    };
    local_read.request_commitment = apartment_autonomy_local_read_request_commitment(&local_read);
    local_read
}

fn apartment_autonomy_request_value(
    apartment_name: &str,
    run: &iroha_data_model::soracloud::SoraAgentAutonomyRunRecordV1,
) -> Result<norito::json::Value, norito::json::Error> {
    if let Some(workflow_input_json) = run.workflow_input_json.as_deref() {
        return norito::json::from_str::<norito::json::Value>(workflow_input_json);
    }
    let mut parameters = norito::json::Map::new();
    parameters.insert(
        "artifact_hash".to_owned(),
        norito::json::Value::String(run.artifact_hash.clone()),
    );
    if let Some(provenance_hash) = run.provenance_hash.as_ref() {
        parameters.insert(
            "provenance_hash".to_owned(),
            norito::json::Value::String(provenance_hash.clone()),
        );
    }
    parameters.insert(
        "budget_units".to_owned(),
        norito::json::Value::from(run.budget_units),
    );
    parameters.insert(
        "run_id".to_owned(),
        norito::json::Value::String(run.run_id.clone()),
    );
    parameters.insert(
        "apartment_name".to_owned(),
        norito::json::Value::String(apartment_name.to_owned()),
    );

    let mut payload = norito::json::Map::new();
    payload.insert(
        "inputs".to_owned(),
        norito::json::Value::String(run.run_label.clone()),
    );
    payload.insert(
        "parameters".to_owned(),
        norito::json::Value::Object(parameters),
    );
    Ok(norito::json::Value::Object(payload))
}

fn parse_apartment_autonomy_workflow_spec(
    request_value: &norito::json::Value,
) -> Result<Option<Vec<ApartmentAutonomyWorkflowStepSpec>>, SoracloudRuntimeExecutionError> {
    let Some(object) = request_value.as_object() else {
        return Ok(None);
    };
    if !object.contains_key("workflow_version") && !object.contains_key("steps") {
        return Ok(None);
    }
    let workflow_version = object
        .get("workflow_version")
        .and_then(norito::json::Value::as_u64)
        .ok_or_else(|| {
            SoracloudRuntimeExecutionError::new(
                SoracloudRuntimeExecutionErrorKind::InvalidRequest,
                "apartment autonomy workflow requires integer `workflow_version`",
            )
        })?;
    if workflow_version != APARTMENT_AUTONOMY_WORKFLOW_VERSION_V1 {
        return Err(SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::InvalidRequest,
            format!(
                "unsupported apartment autonomy workflow_version `{workflow_version}`; expected {APARTMENT_AUTONOMY_WORKFLOW_VERSION_V1}"
            ),
        ));
    }
    let steps = object
        .get("steps")
        .and_then(norito::json::Value::as_array)
        .ok_or_else(|| {
            SoracloudRuntimeExecutionError::new(
                SoracloudRuntimeExecutionErrorKind::InvalidRequest,
                "apartment autonomy workflow requires `steps` to be a JSON array",
            )
        })?;
    if steps.is_empty() {
        return Err(SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::InvalidRequest,
            "apartment autonomy workflow requires at least one step",
        ));
    }
    let mut seen_step_ids = BTreeSet::new();
    let mut parsed = Vec::with_capacity(steps.len());
    for (step_index, step) in steps.iter().enumerate() {
        let step_object = step.as_object().ok_or_else(|| {
            SoracloudRuntimeExecutionError::new(
                SoracloudRuntimeExecutionErrorKind::InvalidRequest,
                format!("workflow step {step_index} must be a JSON object"),
            )
        })?;
        let step_id = match step_object.get("step_id") {
            Some(value) => {
                let step_id = value.as_str().ok_or_else(|| {
                    SoracloudRuntimeExecutionError::new(
                        SoracloudRuntimeExecutionErrorKind::InvalidRequest,
                        format!("workflow step {step_index} field `step_id` must be a string"),
                    )
                })?;
                let normalized = step_id.trim();
                if normalized.is_empty() {
                    return Err(SoracloudRuntimeExecutionError::new(
                        SoracloudRuntimeExecutionErrorKind::InvalidRequest,
                        format!("workflow step {step_index} field `step_id` must not be empty"),
                    ));
                }
                if !seen_step_ids.insert(normalized.to_owned()) {
                    return Err(SoracloudRuntimeExecutionError::new(
                        SoracloudRuntimeExecutionErrorKind::InvalidRequest,
                        format!("workflow step_id `{normalized}` is duplicated"),
                    ));
                }
                Some(normalized.to_owned())
            }
            None => None,
        };
        let request = step_object.get("request").cloned().ok_or_else(|| {
            SoracloudRuntimeExecutionError::new(
                SoracloudRuntimeExecutionErrorKind::InvalidRequest,
                format!("workflow step {step_index} must define `request`"),
            )
        })?;
        let allow_bridge_fallback = step_object
            .get("allow_bridge_fallback")
            .and_then(norito::json::Value::as_bool)
            .unwrap_or(false);
        parsed.push(ApartmentAutonomyWorkflowStepSpec {
            step_index: u32::try_from(step_index).unwrap_or(u32::MAX),
            step_id,
            request,
            allow_bridge_fallback,
        });
    }
    Ok(Some(parsed))
}

fn resolve_apartment_autonomy_workflow_placeholder(
    placeholder: &str,
    apartment_name: &str,
    run: &iroha_data_model::soracloud::SoraAgentAutonomyRunRecordV1,
    workflow_steps: &[SoracloudApartmentAutonomyWorkflowStepSummaryV1],
) -> Result<norito::json::Value, SoracloudRuntimeExecutionError> {
    fn workflow_step_text(
        step: &SoracloudApartmentAutonomyWorkflowStepSummaryV1,
    ) -> Option<String> {
        step.response_json
            .as_ref()
            .and_then(|value| value.get("text"))
            .and_then(norito::json::Value::as_str)
            .map(ToOwned::to_owned)
            .or_else(|| step.response_text.clone())
    }

    let parts = placeholder.split('.').collect::<Vec<_>>();
    match parts.as_slice() {
        ["run", "apartment_name"] => Ok(norito::json::Value::String(apartment_name.to_owned())),
        ["run", "run_id"] => Ok(norito::json::Value::String(run.run_id.clone())),
        ["run", "run_label"] => Ok(norito::json::Value::String(run.run_label.clone())),
        ["run", "artifact_hash"] => Ok(norito::json::Value::String(run.artifact_hash.clone())),
        ["run", "provenance_hash"] => Ok(run
            .provenance_hash
            .clone()
            .map(norito::json::Value::String)
            .unwrap_or(norito::json::Value::Null)),
        ["run", "budget_units"] => Ok(norito::json::Value::from(run.budget_units)),
        ["previous", "text"] => workflow_steps
            .last()
            .and_then(workflow_step_text)
            .map(norito::json::Value::String)
            .ok_or_else(|| {
                SoracloudRuntimeExecutionError::new(
                    SoracloudRuntimeExecutionErrorKind::InvalidRequest,
                    format!("workflow placeholder `{placeholder}` is unavailable"),
                )
            }),
        ["previous", "json"] => workflow_steps
            .last()
            .and_then(|step| step.response_json.clone())
            .ok_or_else(|| {
                SoracloudRuntimeExecutionError::new(
                    SoracloudRuntimeExecutionErrorKind::InvalidRequest,
                    format!("workflow placeholder `{placeholder}` is unavailable"),
                )
            }),
        ["previous", "result_commitment"] => workflow_steps
            .last()
            .map(|step| norito::json::Value::String(step.result_commitment.to_string()))
            .ok_or_else(|| {
                SoracloudRuntimeExecutionError::new(
                    SoracloudRuntimeExecutionErrorKind::InvalidRequest,
                    format!("workflow placeholder `{placeholder}` is unavailable"),
                )
            }),
        ["steps", step_id, "text"] => workflow_steps
            .iter()
            .find(|step| step.step_id.as_deref() == Some(*step_id))
            .and_then(workflow_step_text)
            .map(norito::json::Value::String)
            .ok_or_else(|| {
                SoracloudRuntimeExecutionError::new(
                    SoracloudRuntimeExecutionErrorKind::InvalidRequest,
                    format!("workflow placeholder `{placeholder}` is unavailable"),
                )
            }),
        ["steps", step_id, "json"] => workflow_steps
            .iter()
            .find(|step| step.step_id.as_deref() == Some(*step_id))
            .and_then(|step| step.response_json.clone())
            .ok_or_else(|| {
                SoracloudRuntimeExecutionError::new(
                    SoracloudRuntimeExecutionErrorKind::InvalidRequest,
                    format!("workflow placeholder `{placeholder}` is unavailable"),
                )
            }),
        ["steps", step_id, "result_commitment"] => workflow_steps
            .iter()
            .find(|step| step.step_id.as_deref() == Some(*step_id))
            .map(|step| norito::json::Value::String(step.result_commitment.to_string()))
            .ok_or_else(|| {
                SoracloudRuntimeExecutionError::new(
                    SoracloudRuntimeExecutionErrorKind::InvalidRequest,
                    format!("workflow placeholder `{placeholder}` is unavailable"),
                )
            }),
        _ => Err(SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::InvalidRequest,
            format!("unsupported workflow placeholder `{placeholder}`"),
        )),
    }
}

fn resolve_apartment_autonomy_workflow_template(
    value: &norito::json::Value,
    apartment_name: &str,
    run: &iroha_data_model::soracloud::SoraAgentAutonomyRunRecordV1,
    workflow_steps: &[SoracloudApartmentAutonomyWorkflowStepSummaryV1],
) -> Result<norito::json::Value, SoracloudRuntimeExecutionError> {
    match value {
        norito::json::Value::String(raw)
            if raw.starts_with("${") && raw.ends_with('}') && raw.len() > 3 =>
        {
            resolve_apartment_autonomy_workflow_placeholder(
                &raw[2..raw.len() - 1],
                apartment_name,
                run,
                workflow_steps,
            )
        }
        norito::json::Value::Array(items) => Ok(norito::json::Value::Array(
            items
                .iter()
                .map(|item| {
                    resolve_apartment_autonomy_workflow_template(
                        item,
                        apartment_name,
                        run,
                        workflow_steps,
                    )
                })
                .collect::<Result<Vec<_>, _>>()?,
        )),
        norito::json::Value::Object(object) => {
            let mut resolved = norito::json::Map::new();
            for (key, item) in object {
                resolved.insert(
                    key.clone(),
                    resolve_apartment_autonomy_workflow_template(
                        item,
                        apartment_name,
                        run,
                        workflow_steps,
                    )?,
                );
            }
            Ok(norito::json::Value::Object(resolved))
        }
        _ => Ok(value.clone()),
    }
}

fn apartment_autonomy_workflow_response_json(
    apartment_name: &str,
    run_id: &str,
    workflow_steps: &[SoracloudApartmentAutonomyWorkflowStepSummaryV1],
) -> norito::json::Value {
    let final_response = workflow_steps
        .last()
        .map_or(norito::json::Value::Null, |step| {
            step.response_json
                .clone()
                .or_else(|| {
                    step.response_text
                        .as_ref()
                        .map(|text| norito::json::Value::String(text.clone()))
                })
                .unwrap_or(norito::json::Value::Null)
        });
    let steps = workflow_steps
        .iter()
        .map(|step| {
            let mut entry = norito::json::Map::new();
            entry.insert(
                "step_index".to_owned(),
                norito::json::Value::from(step.step_index),
            );
            entry.insert(
                "request_commitment".to_owned(),
                norito::json::Value::String(step.request_commitment.to_string()),
            );
            entry.insert(
                "result_commitment".to_owned(),
                norito::json::Value::String(step.result_commitment.to_string()),
            );
            entry.insert(
                "step_id".to_owned(),
                step.step_id
                    .clone()
                    .map(norito::json::Value::String)
                    .unwrap_or(norito::json::Value::Null),
            );
            entry.insert(
                "content_type".to_owned(),
                step.content_type
                    .clone()
                    .map(norito::json::Value::String)
                    .unwrap_or(norito::json::Value::Null),
            );
            entry.insert(
                "response_json".to_owned(),
                step.response_json
                    .clone()
                    .unwrap_or(norito::json::Value::Null),
            );
            entry.insert(
                "response_text".to_owned(),
                step.response_text
                    .clone()
                    .map(norito::json::Value::String)
                    .unwrap_or(norito::json::Value::Null),
            );
            if let Some(runtime_receipt) = step.runtime_receipt.as_ref() {
                entry.insert(
                    "runtime_receipt_id".to_owned(),
                    norito::json::Value::String(runtime_receipt.receipt_id.to_string()),
                );
            }
            norito::json::Value::Object(entry)
        })
        .collect::<Vec<_>>();

    let mut payload = norito::json::Map::new();
    payload.insert(
        "workflow_version".to_owned(),
        norito::json::Value::from(APARTMENT_AUTONOMY_WORKFLOW_VERSION_V1),
    );
    payload.insert(
        "apartment_name".to_owned(),
        norito::json::Value::String(apartment_name.to_owned()),
    );
    payload.insert(
        "run_id".to_owned(),
        norito::json::Value::String(run_id.to_owned()),
    );
    payload.insert(
        "step_count".to_owned(),
        norito::json::Value::from(u64::try_from(workflow_steps.len()).unwrap_or(u64::MAX)),
    );
    payload.insert("steps".to_owned(), norito::json::Value::Array(steps));
    payload.insert("final_response".to_owned(), final_response);
    norito::json::Value::Object(payload)
}

fn execute_apartment_autonomy_service_request(
    handle: &SoracloudRuntimeManagerHandle,
    request: &SoracloudApartmentExecutionRequest,
    run: &iroha_data_model::soracloud::SoraAgentAutonomyRunRecordV1,
    service_name: &str,
    service_version: &str,
) -> Result<
    (
        SoracloudLocalReadResponse,
        Vec<SoracloudApartmentAutonomyWorkflowStepSummaryV1>,
    ),
    ApartmentAutonomyWorkflowExecutionError,
> {
    let request_value =
        apartment_autonomy_request_value(&request.apartment_name, run).map_err(|error| {
            ApartmentAutonomyWorkflowExecutionError {
                message: format!(
                    "failed to decode autonomy request body for apartment `{}` run `{}`: {error}",
                    request.apartment_name, run.run_id
                ),
                workflow_steps: Vec::new(),
            }
        })?;
    let Some(workflow_steps) =
        parse_apartment_autonomy_workflow_spec(&request_value).map_err(|error| {
            ApartmentAutonomyWorkflowExecutionError {
                message: error.message,
                workflow_steps: Vec::new(),
            }
        })?
    else {
        let local_read_request = apartment_autonomy_local_read_request_with_value(
            request,
            service_name,
            service_version,
            &request_value,
            false,
        );
        return handle
            .execute_local_read(local_read_request)
            .map(|response| (response, Vec::new()))
            .map_err(|error| ApartmentAutonomyWorkflowExecutionError {
                message: error.message,
                workflow_steps: Vec::new(),
            });
    };

    let mut executed_steps = Vec::with_capacity(workflow_steps.len());
    let mut final_response: Option<SoracloudLocalReadResponse> = None;
    for step in workflow_steps {
        let resolved_request = resolve_apartment_autonomy_workflow_template(
            &step.request,
            &request.apartment_name,
            run,
            &executed_steps,
        )
        .map_err(|error| ApartmentAutonomyWorkflowExecutionError {
            message: format!(
                "workflow step {}{} template resolution failed: {}",
                step.step_index,
                step.step_id
                    .as_ref()
                    .map(|step_id| format!(" (`{step_id}`)"))
                    .unwrap_or_default(),
                error.message
            ),
            workflow_steps: executed_steps.clone(),
        })?;
        let local_read_request = apartment_autonomy_local_read_request_with_value(
            request,
            service_name,
            service_version,
            &resolved_request,
            step.allow_bridge_fallback,
        );
        let response = handle
            .execute_local_read(local_read_request.clone())
            .map_err(|error| ApartmentAutonomyWorkflowExecutionError {
                message: format!(
                    "workflow step {}{} failed: {}",
                    step.step_index,
                    step.step_id
                        .as_ref()
                        .map(|step_id| format!(" (`{step_id}`)"))
                        .unwrap_or_default(),
                    error.message
                ),
                workflow_steps: executed_steps.clone(),
            })?;
        let (response_json, response_text) = decode_apartment_autonomy_response_body(
            response.content_type.as_deref(),
            &response.response_bytes,
        );
        executed_steps.push(SoracloudApartmentAutonomyWorkflowStepSummaryV1 {
            step_index: step.step_index,
            step_id: step.step_id,
            request_commitment: local_read_request.request_commitment,
            result_commitment: response.result_commitment,
            runtime_receipt: response.runtime_receipt.clone(),
            content_type: response.content_type.clone(),
            response_json,
            response_text,
        });
        final_response = Some(response);
    }
    let final_response = final_response.expect("workflow steps are not empty");
    let response_json = apartment_autonomy_workflow_response_json(
        &request.apartment_name,
        &run.run_id,
        &executed_steps,
    );
    let response_bytes = norito::json::to_vec(&response_json).map_err(|error| {
        ApartmentAutonomyWorkflowExecutionError {
            message: format!(
                "serialize workflow response for apartment `{}` run `{}`: {error}",
                request.apartment_name, run.run_id
            ),
            workflow_steps: executed_steps.clone(),
        }
    })?;
    Ok((
        SoracloudLocalReadResponse {
            response_bytes: response_bytes.clone(),
            content_type: Some("application/json".to_owned()),
            content_encoding: None,
            cache_control: Some("no-store".to_owned()),
            bindings: Vec::new(),
            result_commitment: Hash::new(&response_bytes),
            certified_by: final_response.certified_by,
            runtime_receipt: final_response.runtime_receipt,
        },
        executed_steps,
    ))
}

fn apartment_autonomy_local_read_request_commitment(request: &SoracloudLocalReadRequest) -> Hash {
    Hash::new(
        norito::to_bytes(&(
            request.observed_height,
            request.observed_block_hash,
            request.service_name.as_str(),
            request.service_version.as_str(),
            request.handler_name.as_str(),
            request.handler_class.handler_class(),
            request.request_method.as_str(),
            request.request_path.as_str(),
            request.handler_path.as_str(),
            request.request_query.clone(),
            request.request_headers.clone(),
            request.request_body.clone(),
        ))
        .expect("Soracloud apartment local-read commitment encoding should be infallible"),
    )
}

fn successful_apartment_autonomy_summary(
    apartment_name: &str,
    run_id: &str,
    service_name: &str,
    service_version: &str,
    response: SoracloudLocalReadResponse,
    process_generation: u64,
    request_commitment: Hash,
    workflow_steps: Vec<SoracloudApartmentAutonomyWorkflowStepSummaryV1>,
) -> SoracloudApartmentAutonomyExecutionSummaryV1 {
    let checkpoint_artifact_hash = Some(Hash::new(&response.response_bytes));
    let (response_json, response_text) = decode_apartment_autonomy_response_body(
        response.content_type.as_deref(),
        &response.response_bytes,
    );
    let runtime_receipt = response.runtime_receipt.clone();
    SoracloudApartmentAutonomyExecutionSummaryV1 {
        schema_version: SORACLOUD_APARTMENT_AUTONOMY_EXECUTION_SUMMARY_VERSION_V1,
        apartment_name: apartment_name.to_owned(),
        run_id: run_id.to_owned(),
        service_name: Some(service_name.to_owned()),
        service_version: Some(service_version.to_owned()),
        handler_name: Some(APARTMENT_AUTONOMY_HANDLER_NAME_V1.to_owned()),
        succeeded: true,
        result_commitment: apartment_autonomy_result_commitment(
            apartment_name,
            process_generation,
            run_id,
            request_commitment,
            checkpoint_artifact_hash,
            response_text.as_deref(),
            response_json.as_ref(),
            &workflow_steps,
            None,
        ),
        checkpoint_artifact_hash,
        runtime_receipt,
        workflow_steps,
        content_type: response.content_type,
        response_json,
        response_text,
        error: None,
    }
}

fn failed_apartment_autonomy_summary(
    apartment_name: &str,
    run_id: &str,
    service_name: Option<String>,
    service_version: Option<String>,
    error: String,
    process_generation: u64,
    request_commitment: Hash,
    workflow_steps: Vec<SoracloudApartmentAutonomyWorkflowStepSummaryV1>,
) -> SoracloudApartmentAutonomyExecutionSummaryV1 {
    SoracloudApartmentAutonomyExecutionSummaryV1 {
        schema_version: SORACLOUD_APARTMENT_AUTONOMY_EXECUTION_SUMMARY_VERSION_V1,
        apartment_name: apartment_name.to_owned(),
        run_id: run_id.to_owned(),
        service_name,
        service_version,
        handler_name: Some(APARTMENT_AUTONOMY_HANDLER_NAME_V1.to_owned()),
        succeeded: false,
        result_commitment: apartment_autonomy_result_commitment(
            apartment_name,
            process_generation,
            run_id,
            request_commitment,
            None,
            None,
            None,
            &workflow_steps,
            Some(error.as_str()),
        ),
        checkpoint_artifact_hash: None,
        runtime_receipt: None,
        workflow_steps,
        content_type: None,
        response_json: None,
        response_text: None,
        error: Some(error),
    }
}

fn decode_apartment_autonomy_response_body(
    content_type: Option<&str>,
    response_bytes: &[u8],
) -> (Option<norito::json::Value>, Option<String>) {
    let response_text = std::str::from_utf8(response_bytes)
        .ok()
        .map(ToOwned::to_owned);
    if content_type.is_some_and(|content_type| {
        content_type
            .split(';')
            .next()
            .is_some_and(|value| value.trim().eq_ignore_ascii_case("application/json"))
    }) {
        if let Ok(value) = norito::json::from_slice(response_bytes) {
            return (Some(value), response_text);
        }
    }
    (None, response_text)
}

fn apartment_autonomy_result_commitment(
    apartment_name: &str,
    process_generation: u64,
    run_id: &str,
    request_commitment: Hash,
    checkpoint_artifact_hash: Option<Hash>,
    response_text: Option<&str>,
    response_json: Option<&norito::json::Value>,
    workflow_steps: &[SoracloudApartmentAutonomyWorkflowStepSummaryV1],
    error: Option<&str>,
) -> Hash {
    let workflow_steps_commitment = workflow_steps
        .iter()
        .map(|step| {
            (
                step.step_index,
                step.step_id.as_deref(),
                step.request_commitment,
                step.result_commitment,
                step.content_type.as_deref(),
                step.response_text.as_deref(),
                step.response_json
                    .as_ref()
                    .map(norito::json::to_string)
                    .transpose()
                    .ok()
                    .flatten(),
            )
        })
        .collect::<Vec<_>>();
    Hash::new(Encode::encode(&(
        "soracloud.apartment.autonomy.v1",
        apartment_name,
        process_generation,
        run_id,
        request_commitment,
        checkpoint_artifact_hash,
        response_text,
        response_json
            .map(norito::json::to_string)
            .transpose()
            .ok()
            .flatten(),
        workflow_steps_commitment,
        error,
    )))
}

fn read_apartment_autonomy_execution_summary(
    state_dir: &Path,
    apartment_name: &str,
    run_id: &str,
) -> Result<
    Option<(SoracloudApartmentAutonomyExecutionSummaryV1, Hash)>,
    SoracloudRuntimeExecutionError,
> {
    let summary_path = apartment_autonomy_summary_path(state_dir, apartment_name, run_id);
    let Some(summary_bytes) = fs::read(&summary_path)
        .ok()
        .filter(|bytes| !bytes.is_empty())
    else {
        return Ok(None);
    };
    let summary =
        norito::json::from_slice::<SoracloudApartmentAutonomyExecutionSummaryV1>(&summary_bytes)
            .map_err(|error| {
                SoracloudRuntimeExecutionError::new(
                    SoracloudRuntimeExecutionErrorKind::Internal,
                    format!(
                        "failed to decode autonomy execution summary at {}: {error}",
                        summary_path.display()
                    ),
                )
            })?;
    Ok(Some((summary, Hash::new(&summary_bytes))))
}

fn persist_apartment_autonomy_execution_summary(
    state_dir: &Path,
    summary: &SoracloudApartmentAutonomyExecutionSummaryV1,
) -> Result<(SoracloudApartmentAutonomyExecutionSummaryV1, Hash), SoracloudRuntimeExecutionError> {
    let run_root = apartment_autonomy_run_root(state_dir, &summary.apartment_name, &summary.run_id);
    fs::create_dir_all(&run_root).map_err(|error| {
        SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Internal,
            format!(
                "failed to create autonomy run root {}: {error}",
                run_root.display()
            ),
        )
    })?;

    if summary.succeeded {
        if let Some(checkpoint_hash) = summary.checkpoint_artifact_hash {
            let checkpoint_path = apartment_autonomy_checkpoint_path(
                state_dir,
                &summary.apartment_name,
                &summary.run_id,
            );
            let checkpoint_bytes = if let Some(response_text) = summary.response_text.as_ref() {
                response_text.as_bytes().to_vec()
            } else if let Some(response_json) = summary.response_json.as_ref() {
                norito::json::to_vec(response_json).map_err(|error| {
                    SoracloudRuntimeExecutionError::new(
                        SoracloudRuntimeExecutionErrorKind::Internal,
                        format!(
                            "failed to encode autonomy checkpoint JSON for apartment `{}` run `{}`: {error}",
                            summary.apartment_name, summary.run_id
                        ),
                    )
                })?
            } else {
                Vec::new()
            };
            if Hash::new(&checkpoint_bytes) != checkpoint_hash {
                return Err(SoracloudRuntimeExecutionError::new(
                    SoracloudRuntimeExecutionErrorKind::Internal,
                    format!(
                        "autonomy checkpoint bytes hash mismatch for apartment `{}` run `{}`",
                        summary.apartment_name, summary.run_id
                    ),
                ));
            }
            write_bytes_atomic(&checkpoint_path, &checkpoint_bytes).map_err(|error| {
                SoracloudRuntimeExecutionError::new(
                    SoracloudRuntimeExecutionErrorKind::Internal,
                    format!(
                        "failed to persist autonomy checkpoint {}: {error}",
                        checkpoint_path.display()
                    ),
                )
            })?;
        }
    } else {
        let checkpoint_path =
            apartment_autonomy_checkpoint_path(state_dir, &summary.apartment_name, &summary.run_id);
        if checkpoint_path.exists() {
            fs::remove_file(&checkpoint_path).map_err(|error| {
                SoracloudRuntimeExecutionError::new(
                    SoracloudRuntimeExecutionErrorKind::Internal,
                    format!(
                        "failed to clear stale autonomy checkpoint {}: {error}",
                        checkpoint_path.display()
                    ),
                )
            })?;
        }
    }

    let summary_path =
        apartment_autonomy_summary_path(state_dir, &summary.apartment_name, &summary.run_id);
    let summary_bytes = norito::json::to_vec_pretty(summary).map_err(|error| {
        SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Internal,
            format!(
                "failed to encode autonomy execution summary for apartment `{}` run `{}`: {error}",
                summary.apartment_name, summary.run_id
            ),
        )
    })?;
    write_bytes_atomic(&summary_path, &summary_bytes).map_err(|error| {
        SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Internal,
            format!(
                "failed to persist autonomy execution summary {}: {error}",
                summary_path.display()
            ),
        )
    })?;
    Ok((summary.clone(), Hash::new(&summary_bytes)))
}

fn apartment_execution_result_from_summary(
    status: SoraAgentRuntimeStatusV1,
    summary: SoracloudApartmentAutonomyExecutionSummaryV1,
    journal_hash: Hash,
) -> SoracloudApartmentExecutionResult {
    SoracloudApartmentExecutionResult {
        status,
        checkpoint_artifact_hash: summary.checkpoint_artifact_hash,
        journal_artifact_hash: Some(journal_hash),
        result_commitment: summary.result_commitment,
    }
}

fn apartment_autonomy_run_root(state_dir: &Path, apartment_name: &str, run_id: &str) -> PathBuf {
    state_dir
        .join("apartments")
        .join(sanitize_path_component(apartment_name))
        .join("runs")
        .join(sanitize_path_component(run_id))
}

fn apartment_autonomy_summary_path(
    state_dir: &Path,
    apartment_name: &str,
    run_id: &str,
) -> PathBuf {
    apartment_autonomy_run_root(state_dir, apartment_name, run_id)
        .join(APARTMENT_AUTONOMY_SUMMARY_FILE_V1)
}

fn apartment_autonomy_checkpoint_path(
    state_dir: &Path,
    apartment_name: &str,
    run_id: &str,
) -> PathBuf {
    apartment_autonomy_run_root(state_dir, apartment_name, run_id)
        .join(APARTMENT_AUTONOMY_CHECKPOINT_FILE_V1)
}

fn resolve_local_read_context(
    view: &StateView<'_>,
    request: &SoracloudLocalReadRequest,
    config: &SoracloudRuntimeManagerConfig,
) -> Result<ResolvedLocalReadContext, SoracloudRuntimeExecutionError> {
    let service_id: Name = request.service_name.parse().map_err(|error| {
        SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::InvalidRequest,
            format!(
                "invalid Soracloud service name `{}`: {error}",
                request.service_name
            ),
        )
    })?;
    let Some(deployment) = view
        .world()
        .soracloud_service_deployments()
        .get(&service_id)
        .cloned()
    else {
        return Err(SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::InvalidRequest,
            format!("unknown Soracloud service `{}`", request.service_name),
        ));
    };
    if deployment.current_service_version != request.service_version {
        return Err(SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Unavailable,
            format!(
                "service `{}` active version `{}` does not match requested local-read version `{}`",
                request.service_name, deployment.current_service_version, request.service_version
            ),
        ));
    }
    let Some(bundle) = view
        .world()
        .soracloud_service_revisions()
        .get(&(
            request.service_name.clone(),
            request.service_version.clone(),
        ))
        .cloned()
    else {
        return Err(SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::InvalidRequest,
            format!(
                "missing admitted Soracloud revision `{}` for service `{}`",
                request.service_version, request.service_name
            ),
        ));
    };
    ensure_ivm_runtime(
        bundle.service.execution_plane,
        bundle.container.runtime,
        request.service_name.as_str(),
        request.service_version.as_str(),
    )
    .map_err(|message| {
        SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::InvalidRequest,
            message,
        )
    })?;
    let route = bundle.service.route.as_ref().ok_or_else(|| {
        SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::InvalidRequest,
            format!(
                "service `{}` revision `{}` does not expose a public local-read route",
                request.service_name, request.service_version
            ),
        )
    })?;
    if route.visibility != SoraRouteVisibilityV1::Public {
        return Err(SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::InvalidRequest,
            format!(
                "service `{}` revision `{}` local-read route is not public",
                request.service_name, request.service_version
            ),
        ));
    }
    let Some(handler) = bundle
        .service
        .handlers
        .iter()
        .find(|handler| {
            handler.handler_name.as_ref() == request.handler_name
                && handler.class == request.handler_class.handler_class()
        })
        .cloned()
    else {
        return Err(SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::InvalidRequest,
            format!(
                "service `{}` revision `{}` does not expose handler `{}` for {:?}",
                request.service_name,
                request.service_version,
                request.handler_name,
                request.handler_class
            ),
        ));
    };
    if !matches!(
        handler.class,
        SoraServiceHandlerClassV1::Asset | SoraServiceHandlerClassV1::Query
    ) {
        return Err(SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::InvalidRequest,
            format!(
                "service `{}` revision `{}` handler `{}` is not publicly routable",
                request.service_name, request.service_version, request.handler_name
            ),
        ));
    }
    let hf_execution_host = if let Some(binding) = soracloud_hf_generated_source_binding(&bundle) {
        resolve_local_hf_execution_host(
            view,
            request.service_name.as_str(),
            &binding.source_id,
            config,
        )?
    } else {
        None
    };

    Ok(ResolvedLocalReadContext {
        deployment,
        bundle,
        handler,
        hf_execution_host,
    })
}

fn hf_local_host_identity_is_configured(config: &SoracloudRuntimeManagerConfig) -> bool {
    config.local_validator_account_id.is_some() || config.local_peer_id.is_some()
}

fn hf_assignment_matches_local_host(
    config: &SoracloudRuntimeManagerConfig,
    assignment: &SoraHfPlacementHostAssignmentV1,
) -> bool {
    if !hf_local_host_identity_is_configured(config) {
        return false;
    }
    config
        .local_validator_account_id
        .as_ref()
        .is_none_or(|validator_account_id| assignment.validator_account_id == *validator_account_id)
        && config
            .local_peer_id
            .as_deref()
            .is_none_or(|peer_id| assignment.peer_id == peer_id)
}

fn local_hf_source_execution_hosts(
    view: &StateView<'_>,
    source_id: &str,
    config: &SoracloudRuntimeManagerConfig,
) -> Vec<ResolvedHfPlacementExecutionHost> {
    if !hf_local_host_identity_is_configured(config) {
        return Vec::new();
    }
    view.world()
        .soracloud_hf_placements()
        .iter()
        .filter(|(pool_id, placement)| {
            placement.source_id.to_string() == source_id
                && placement.status != iroha_data_model::soracloud::SoraHfPlacementStatusV1::Retired
                && view
                    .world()
                    .soracloud_hf_shared_lease_pools()
                    .get(pool_id)
                    .is_some_and(|pool| {
                        matches!(
                            pool.status,
                            SoraHfSharedLeaseStatusV1::Active | SoraHfSharedLeaseStatusV1::Draining
                        )
                    })
        })
        .flat_map(|(_pool_id, placement)| {
            placement.assigned_hosts.iter().filter_map(|assignment| {
                if !hf_assignment_matches_local_host(config, assignment)
                    || matches!(
                        assignment.status,
                        SoraHfPlacementHostStatusV1::Unavailable
                            | SoraHfPlacementHostStatusV1::Retired
                    )
                {
                    return None;
                }
                Some(ResolvedHfPlacementExecutionHost {
                    placement_id: placement.placement_id,
                    validator_account_id: assignment.validator_account_id.clone(),
                    peer_id: assignment.peer_id.clone(),
                    role: assignment.role,
                    status: assignment.status,
                })
            })
        })
        .collect()
}

fn resolve_active_hf_placement_for_service(
    view: &StateView<'_>,
    service_name: &str,
    source_id: &str,
) -> Result<Option<SoraHfPlacementRecordV1>, SoracloudRuntimeExecutionError> {
    iroha_core::soracloud_runtime::resolve_generated_hf_active_placement(
        view.world(),
        service_name,
        source_id,
    )
    .map_err(|message| {
        SoracloudRuntimeExecutionError::new(SoracloudRuntimeExecutionErrorKind::Internal, message)
    })
}

fn resolve_local_hf_execution_host(
    view: &StateView<'_>,
    service_name: &str,
    source_id: &str,
    config: &SoracloudRuntimeManagerConfig,
) -> Result<Option<ResolvedHfPlacementExecutionHost>, SoracloudRuntimeExecutionError> {
    if !hf_local_host_identity_is_configured(config) {
        return Ok(None);
    }
    let Some(placement) = resolve_active_hf_placement_for_service(view, service_name, source_id)?
    else {
        return Err(SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Unavailable,
            format!(
                "generated HF service `{service_name}` has no active placement for source `{source_id}`"
            ),
        ));
    };
    let Some(assignment) = placement
        .assigned_hosts
        .iter()
        .find(|assignment| hf_assignment_matches_local_host(config, assignment))
    else {
        return Err(SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Unavailable,
            format!(
                "generated HF service `{service_name}` source `{source_id}` is not assigned to this validator host"
            ),
        ));
    };
    Ok(Some(ResolvedHfPlacementExecutionHost {
        placement_id: placement.placement_id,
        validator_account_id: assignment.validator_account_id.clone(),
        peer_id: assignment.peer_id.clone(),
        role: assignment.role,
        status: assignment.status,
    }))
}

fn ensure_generated_hf_execution_host_ready(
    host: Option<&ResolvedHfPlacementExecutionHost>,
    require_primary: bool,
    service_name: &str,
    source_id: &str,
) -> Result<(), SoracloudRuntimeExecutionError> {
    let Some(host) = host else {
        return Ok(());
    };
    if matches!(
        host.status,
        SoraHfPlacementHostStatusV1::Unavailable | SoraHfPlacementHostStatusV1::Retired
    ) {
        return Err(SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Unavailable,
            format!(
                "generated HF service `{service_name}` source `{source_id}` is assigned locally but the placement host is not currently available"
            ),
        ));
    }
    if require_primary && host.role != SoraHfPlacementHostRoleV1::Primary {
        return Err(SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Unavailable,
            format!(
                "generated HF service `{service_name}` source `{source_id}` is assigned locally as a replica; proxy-to-primary routing is still required"
            ),
        ));
    }
    if require_primary && host.status != SoraHfPlacementHostStatusV1::Warm {
        return Err(SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Unavailable,
            format!(
                "generated HF service `{service_name}` source `{source_id}` is not warm on the local primary host yet"
            ),
        ));
    }
    Ok(())
}

fn report_generated_hf_runtime_execution_failure(
    host_violation_reporter: &Arc<SoracloudModelHostViolationReporter>,
    view: &StateView<'_>,
    host: Option<&ResolvedHfPlacementExecutionHost>,
    source_id: &str,
    error: &SoracloudRuntimeExecutionError,
) {
    let Some(host) = host else {
        return;
    };
    if host.role != SoraHfPlacementHostRoleV1::Primary
        || host.status != SoraHfPlacementHostStatusV1::Warm
        || error.kind == SoracloudRuntimeExecutionErrorKind::InvalidRequest
    {
        return;
    }
    host_violation_reporter.report(
        view,
        &host.validator_account_id,
        SoraModelHostViolationKindV1::AssignedHeartbeatMiss,
        Some(host.placement_id),
        Some(format!(
            "local HF execution for source `{source_id}` failed on the assigned primary host: {}",
            error.message
        )),
    );
}

fn resolve_asset_artifact<'a>(
    bundle: &'a SoraDeploymentBundleV1,
    handler: &SoraServiceHandlerV1,
    handler_path: &str,
) -> Option<&'a iroha_data_model::soracloud::SoraArtifactRefV1> {
    let normalized_handler_path = if handler_path.is_empty() {
        "/"
    } else {
        handler_path
    };
    let mut candidates = bundle
        .service
        .artifacts
        .iter()
        .filter(|artifact| {
            artifact.kind == SoraArtifactKindV1::StaticAsset
                && artifact
                    .handler_name
                    .as_ref()
                    .is_some_and(|name| name == &handler.handler_name)
        })
        .collect::<Vec<_>>();
    candidates.sort_by(|left, right| left.artifact_path.cmp(&right.artifact_path));
    if normalized_handler_path == "/" {
        return candidates
            .iter()
            .copied()
            .find(|artifact| artifact.artifact_path.ends_with("/index.html"))
            .or_else(|| candidates.into_iter().next());
    }

    candidates
        .iter()
        .copied()
        .find(|artifact| artifact.artifact_path == normalized_handler_path)
        .or_else(|| {
            candidates
                .iter()
                .copied()
                .find(|artifact| artifact.artifact_path.ends_with(normalized_handler_path))
        })
}

fn read_and_verify_cached_artifact(
    cache_path: &Path,
    expected_hash: Hash,
    maximum_bytes: u64,
) -> Result<Vec<u8>, SoracloudRuntimeExecutionError> {
    let (file, fingerprint) = open_soracloud_artifact_for_validation(cache_path)?;
    let response_bytes =
        read_opened_soracloud_artifact_bounded(file, cache_path, &fingerprint, maximum_bytes)?;
    let actual_hash = Hash::new(&response_bytes);
    verify_hydrated_artifact_hash(cache_path, expected_hash, actual_hash)?;
    Ok(response_bytes)
}

fn verify_hydrated_artifact_hash(
    cache_path: &Path,
    expected_hash: Hash,
    actual_hash: Hash,
) -> Result<(), SoracloudRuntimeExecutionError> {
    if actual_hash == expected_hash {
        return Ok(());
    }
    Err(SoracloudRuntimeExecutionError::new(
        SoracloudRuntimeExecutionErrorKind::Internal,
        format!(
            "hydrated Soracloud artifact cache {} failed hash verification: expected {}, found {}",
            cache_path.display(),
            expected_hash,
            actual_hash
        ),
    ))
}

fn asset_result_commitment(artifact_hash: Hash, response_bytes: &[u8]) -> Hash {
    let mut payload = Vec::with_capacity(Hash::LENGTH + response_bytes.len());
    payload.extend_from_slice(artifact_hash.as_ref());
    payload.extend_from_slice(response_bytes);
    Hash::new(payload)
}

fn state_entry_binding(
    entry: &SoraServiceStateEntryV1,
) -> iroha_core::soracloud_runtime::SoracloudLocalReadBinding {
    iroha_core::soracloud_runtime::SoracloudLocalReadBinding {
        binding_name: Some(entry.binding_name.to_string()),
        state_key: Some(entry.state_key.clone()),
        payload_commitment: Some(entry.payload_commitment),
        artifact_hash: None,
    }
}

fn context_local_read_receipt(
    request: &SoracloudLocalReadRequest,
    context: &ResolvedLocalReadContext,
    result_commitment: Hash,
) -> SoraRuntimeReceiptV1 {
    local_read_receipt(
        request,
        &context.deployment,
        &context.handler,
        result_commitment,
        context.handler.certified_response,
        None,
        context.hf_execution_host.as_ref(),
    )
}

fn local_read_receipt(
    request: &SoracloudLocalReadRequest,
    deployment: &SoraServiceDeploymentStateV1,
    handler: &SoraServiceHandlerV1,
    result_commitment: Hash,
    certified_by: SoraCertifiedResponsePolicyV1,
    mailbox_message_id: Option<Hash>,
    placement_host: Option<&ResolvedHfPlacementExecutionHost>,
) -> SoraRuntimeReceiptV1 {
    let placement_id = placement_host.map(|host| host.placement_id);
    let selected_validator_account_id =
        placement_host.map(|host| host.validator_account_id.clone());
    let selected_peer_id = placement_host.map(|host| host.peer_id.clone());
    let emitted_sequence = next_authoritative_observation_sequence_from_view(
        deployment.service_name.as_ref(),
        request.observed_height,
    );
    SoraRuntimeReceiptV1 {
        schema_version: iroha_data_model::soracloud::SORA_RUNTIME_RECEIPT_VERSION_V1,
        receipt_id: Hash::new(Encode::encode(&(
            "soracloud:local-read",
            deployment.service_name.as_ref(),
            deployment.current_service_version.as_str(),
            handler.handler_name.as_ref(),
            request.request_commitment,
            result_commitment,
            certified_by,
            placement_id,
            selected_validator_account_id.clone(),
            selected_peer_id.clone(),
        ))),
        service_name: deployment.service_name.clone(),
        service_version: deployment.current_service_version.clone(),
        handler_name: handler.handler_name.clone(),
        handler_class: handler.class,
        request_commitment: request.request_commitment,
        result_commitment,
        certified_by,
        emitted_sequence,
        mailbox_message_id,
        journal_artifact_hash: None,
        checkpoint_artifact_hash: None,
        placement_id,
        selected_validator_account_id,
        selected_peer_id,
    }
}

fn next_authoritative_observation_sequence_from_view(
    _service_name: &str,
    observed_height: u64,
) -> u64 {
    observed_height.max(1)
}

fn soracloud_runtime_observed_at_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(1)
        .max(1)
}

fn desired_model_host_heartbeat_expiry_ms(
    now_ms: u64,
    config: &SoracloudRuntimeManagerConfig,
) -> u64 {
    let ttl_ms = u64::try_from(config.hf.model_host_heartbeat_ttl.as_millis()).unwrap_or(u64::MAX);
    now_ms.saturating_add(ttl_ms.max(1))
}

fn desired_inrou_host_heartbeat_expiry_ms(
    now_ms: u64,
    config: &SoracloudRuntimeManagerConfig,
) -> u64 {
    now_ms.saturating_add(inrou_host_heartbeat_ttl_ms(config))
}

fn inrou_host_heartbeat_ttl_ms(config: &SoracloudRuntimeManagerConfig) -> u64 {
    let interval_ms = u64::try_from(config.reconcile_interval.as_millis()).unwrap_or(u64::MAX);
    interval_ms
        .saturating_mul(4)
        .max(INROU_HOST_HEARTBEAT_TTL_FLOOR_MS)
}

fn inrou_host_heartbeat_refresh_margin_ms(config: &SoracloudRuntimeManagerConfig) -> u64 {
    let interval_ms = u64::try_from(config.reconcile_interval.as_millis()).unwrap_or(u64::MAX);
    inrou_host_heartbeat_ttl_ms(config).min(
        interval_ms
            .saturating_mul(2)
            .max(INROU_HOST_HEARTBEAT_REFRESH_MARGIN_FLOOR_MS),
    )
}

fn inrou_host_heartbeat_refresh_due(
    existing: &SoraInrouHostCapabilityRecordV1,
    now_ms: u64,
    config: &SoracloudRuntimeManagerConfig,
) -> bool {
    existing.heartbeat_expires_at_ms
        <= now_ms.saturating_add(inrou_host_heartbeat_refresh_margin_ms(config))
}

fn should_submit_local_inrou_host_capability(auto_proxy_only: bool) -> bool {
    !auto_proxy_only
}

fn inrou_host_capability_matches(
    existing: &SoraInrouHostCapabilityRecordV1,
    desired: &SoraInrouHostCapabilityRecordV1,
) -> bool {
    existing.validator_account_id == desired.validator_account_id
        && existing.peer_id == desired.peer_id
        && existing.supported_backends == desired.supported_backends
        && existing.supported_guest_isas == desired.supported_guest_isas
        && existing.max_hosted_replica_capacity == desired.max_hosted_replica_capacity
        && existing.max_cpu_millis == desired.max_cpu_millis
        && existing.max_memory_bytes == desired.max_memory_bytes
        && existing.max_storage_bytes == desired.max_storage_bytes
        && existing.proxy_only == desired.proxy_only
}

fn inrou_host_capability_refresh_needed(
    existing: Option<&SoraInrouHostCapabilityRecordV1>,
    desired: &SoraInrouHostCapabilityRecordV1,
    now_ms: u64,
    config: &SoracloudRuntimeManagerConfig,
) -> bool {
    existing.is_none_or(|existing| {
        !inrou_host_capability_matches(existing, desired)
            || !existing.is_active_at(now_ms)
            || inrou_host_heartbeat_refresh_due(existing, now_ms, config)
    })
}

fn apartment_result_commitment(
    apartment_name: &str,
    process_generation: u64,
    operation: &str,
    request_commitment: Hash,
    status: iroha_data_model::soracloud::SoraAgentRuntimeStatusV1,
) -> Hash {
    Hash::new(Encode::encode(&(
        "soracloud:apartment",
        apartment_name,
        process_generation,
        operation,
        request_commitment,
        status,
    )))
}

fn committed_height(view: &StateView<'_>) -> u64 {
    u64::try_from(view.height()).unwrap_or(u64::MAX)
}

fn committed_block_hash(view: &StateView<'_>) -> Option<Hash> {
    view.latest_block_hash().map(Hash::from)
}

fn parse_snapshot_hash(
    snapshot_hash: Option<&str>,
) -> Result<Option<Hash>, SoracloudRuntimeExecutionError> {
    snapshot_hash
        .map(Hash::from_str)
        .transpose()
        .map_err(|error| {
            SoracloudRuntimeExecutionError::new(
                SoracloudRuntimeExecutionErrorKind::Internal,
                format!("invalid Soracloud runtime snapshot block hash: {error}"),
            )
        })
}

fn content_type_for_path(path: &str) -> &'static str {
    match Path::new(path)
        .extension()
        .and_then(|extension| extension.to_str())
        .map(|extension| extension.to_ascii_lowercase())
        .as_deref()
    {
        Some("css") => "text/css; charset=utf-8",
        Some("csv") => "text/csv; charset=utf-8",
        Some("html") | Some("htm") => "text/html; charset=utf-8",
        Some("js") => "application/javascript; charset=utf-8",
        Some("json") => "application/json",
        Some("mjs") => "application/javascript; charset=utf-8",
        Some("png") => "image/png",
        Some("svg") => "image/svg+xml",
        Some("txt") => "text/plain; charset=utf-8",
        Some("wasm") => "application/wasm",
        Some("xml") => "application/xml",
        _ => "application/octet-stream",
    }
}

fn current_soracloud_service_sequence(world: &impl WorldReadOnly) -> u64 {
    world
        .soracloud_service_audit_events()
        .iter()
        .map(|(sequence, _event)| *sequence)
        .max()
        .unwrap_or(0)
}

fn build_lease_volume_plans(
    bundle: &SoraDeploymentBundleV1,
    deployment: &SoraServiceDeploymentStateV1,
    state_dir: &Path,
    service_name: &str,
    service_version: &str,
) -> Vec<SoracloudRuntimeLeaseVolumePlan> {
    bundle
        .service
        .lease_volumes
        .iter()
        .map(|volume| {
            let authoritative = deployment
                .lease_volume_states
                .iter()
                .find(|state| state.volume_name == volume.volume_name);
            let local_materialization_dir = build_hosted_http_service_volume_dir(
                state_dir,
                service_name,
                service_version,
                authoritative.map_or(volume.kind, |state| state.kind),
                volume.volume_name.as_ref(),
            );
            SoracloudRuntimeLeaseVolumePlan {
                volume_name: volume.volume_name.to_string(),
                kind: authoritative.map_or(volume.kind, |state| state.kind),
                storage_class: authoritative
                    .map_or(volume.storage_class, |state| state.storage_class),
                mount_path: authoritative.map_or_else(
                    || volume.mount_path.clone(),
                    |state| state.mount_path.clone(),
                ),
                max_total_bytes: authoritative
                    .map_or(volume.max_total_bytes.get(), |state| state.max_total_bytes),
                lease_expires_sequence: authoritative.map_or(
                    deployment
                        .service_lease
                        .as_ref()
                        .map_or(u64::MAX, |lease| lease.lease_expires_sequence),
                    |state| state.lease_expires_sequence,
                ),
                authoritative_generation: authoritative
                    .map_or(1, |state| state.authoritative_generation),
                local_materialization_dir: local_materialization_dir.display().to_string(),
            }
        })
        .collect()
}

fn local_inrou_replica_placements(
    world: &impl WorldReadOnly,
    service_name: &str,
    service_version: &str,
    local_validator_account_id: Option<&AccountId>,
    local_peer_id: Option<&str>,
) -> Vec<SoraInrouReplicaPlacementV1> {
    let Some(local_validator_account_id) = local_validator_account_id else {
        return Vec::new();
    };
    let Some(local_peer_id) = local_peer_id else {
        return Vec::new();
    };
    let Some(record) = world
        .soracloud_inrou_service_placements()
        .get(&(service_name.to_owned(), service_version.to_owned()))
    else {
        return Vec::new();
    };

    let mut placements = record
        .placements
        .iter()
        .filter(|placement| {
            &placement.validator_account_id == local_validator_account_id
                && placement.peer_id == local_peer_id
        })
        .cloned()
        .collect::<Vec<_>>();
    placements.sort_by_key(|placement| placement.replica_slot);
    placements
}

fn build_inrou_runtime_plan(
    bundle: &SoraDeploymentBundleV1,
    local_assignment: Option<&SoraInrouReplicaPlacementV1>,
) -> Option<SoracloudRuntimeInrouPlan> {
    let inrou = bundle.container.inrou.as_ref()?;
    let root_volume = bundle
        .service
        .lease_volumes
        .iter()
        .find(|volume| volume.kind == SoraLeaseVolumeKindV1::PersistentRootLeaseVolume)?;
    let selected_backend = local_assignment?.selected_backend;
    let selected_guest_isa = local_assignment?.selected_guest_isa;
    let guest_image = inrou.guest_images.get(&selected_guest_isa)?;

    Some(SoracloudRuntimeInrouPlan {
        guest_os: inrou.guest_os,
        selected_backend,
        selected_guest_isa,
        kernel_image_path: guest_image.kernel_image_path.clone(),
        rootfs_image_path: guest_image.rootfs_image_path.clone(),
        initrd_image_path: guest_image.initrd_image_path.clone(),
        bootstrap_user_data_path: inrou.bootstrap_user_data_path.clone(),
        ssh_authorized_keys: inrou.ssh_authorized_keys.clone(),
        root_volume_name: root_volume.volume_name.to_string(),
    })
}

fn build_runtime_snapshot(
    view: &StateView<'_>,
    bundle_registry: &BTreeMap<(String, String), SoraDeploymentBundleV1>,
    state_dir: &Path,
    artifacts_root: PathBuf,
    cache_budgets: &iroha_config::parameters::actual::SoracloudRuntimeCacheBudgets,
    local_validator_account_id: Option<&AccountId>,
    local_peer_id: Option<&str>,
    local_inrou_hosting_enabled: bool,
) -> eyre::Result<SoracloudRuntimeSnapshot> {
    let mut services = BTreeMap::new();
    let world = view.world();
    let current_sequence = current_soracloud_service_sequence(world);
    let authoritative_pending = authoritative_mailbox_counts(
        world.soracloud_mailbox_messages(),
        world.soracloud_runtime_receipts(),
    );

    for (service_name, deployment) in world.soracloud_service_deployments().iter() {
        let service_name_key = service_name.clone();
        let service_name = service_name_key.to_string();
        let versions = collect_active_versions(deployment);
        let runtime_state = world.soracloud_service_runtime().get(&service_name_key);
        let mut version_plans = BTreeMap::new();
        for (service_version, role, traffic_percent) in versions {
            let bundle = bundle_registry
                .get(&(service_name.clone(), service_version.clone()))
                .ok_or_else(|| {
                    eyre::eyre!(
                        "deployment for service `{service_name}` references missing admitted revision `{service_version}`"
                    )
                })?;
            let is_runtime_active = runtime_state
                .as_ref()
                .is_some_and(|state| state.active_service_version == service_version);
            let service_dir = state_dir
                .join("services")
                .join(sanitize_path_component(&service_name))
                .join(sanitize_path_component(&service_version));
            let config_dir = service_dir.join("configs");
            let config_exports_dir = service_dir.join("config_exports");
            let effective_env_path = service_dir.join("effective_env.json");
            let secret_envelopes_dir = service_dir.join("secret_envelopes");
            let secret_payload_dir = state_dir
                .join("secrets")
                .join(sanitize_path_component(&service_name))
                .join(sanitize_path_component(&service_version));
            let service_data_dir = build_native_service_data_dir(state_dir, &service_name);
            let bundle_cache_path =
                artifacts_root.join(hash_cache_name(bundle.container.bundle_hash));
            let active_runtime_state = runtime_state
                .as_ref()
                .filter(|state| state.active_service_version == service_version);
            let artifact_plans = build_artifact_plans(bundle, &artifacts_root, cache_budgets);
            let bundle_available_locally = artifact_plans.first().is_some_and(|artifact| {
                artifact.kind == SoraArtifactKindV1::Bundle && artifact.available_locally
            });
            let supports_private_secret_payload_reads = bundle
                .service
                .handlers
                .iter()
                .any(|handler| handler.class == SoraServiceHandlerClassV1::PrivateUpdate);
            let hydration_complete = artifact_plans
                .iter()
                .all(|artifact| artifact.available_locally);
            let lease_volumes = build_lease_volume_plans(
                bundle,
                deployment,
                state_dir,
                &service_name,
                &service_version,
            );
            let service_lease_status =
                deployment.hosted_service_lease_status_at(current_sequence)?;
            let remaining_runtime_balance =
                deployment.hosted_service_remaining_balance(current_sequence)?;
            let hosted_http_lease_active = bundle.service.execution_plane
                != iroha_data_model::soracloud::SoraServiceExecutionPlaneV1::HttpService
                || (service_lease_status == Some(SoraServiceLeaseStatusV1::Active)
                    && lease_volumes
                        .iter()
                        .all(|volume| current_sequence < volume.lease_expires_sequence));
            let local_inrou_assignments = if local_inrou_hosting_enabled
                && bundle.container.runtime == SoraContainerRuntimeV1::Inrou
            {
                local_inrou_replica_placements(
                    world,
                    &service_name,
                    &service_version,
                    local_validator_account_id,
                    local_peer_id,
                )
            } else {
                Vec::new()
            };
            let hosted_http_runtime_state = if bundle.container.runtime
                == SoraContainerRuntimeV1::Inrou
                && !local_inrou_assignments.is_empty()
            {
                match read_hosted_http_runtime_state(&service_dir) {
                    Ok(state) => state,
                    Err(error) => {
                        iroha_logger::warn!(
                            ?error,
                            service_name = %service_name,
                            service_version = %service_version,
                            "failed to read hosted-HTTP runtime state while building Soracloud snapshot"
                        );
                        None
                    }
                }
            } else {
                None
            };
            let mut effective_env = build_effective_service_environment(bundle, deployment)?;
            if bundle.container.runtime == SoraContainerRuntimeV1::Inrou {
                effective_env.insert(
                    "SORACLOUD_SERVICE_DATA_DIR".to_owned(),
                    "/var/lib/soracloud/service".to_owned(),
                );
                effective_env.insert(
                    "SORACLOUD_SERVICE_MATERIALIZATION_DIR".to_owned(),
                    "/var/lib/soracloud/materialization".to_owned(),
                );
            } else {
                effective_env.insert(
                    "SORACLOUD_SERVICE_DATA_DIR".to_owned(),
                    service_data_dir.display().to_string(),
                );
                effective_env.insert(
                    "SORACLOUD_SERVICE_MATERIALIZATION_DIR".to_owned(),
                    service_dir.display().to_string(),
                );
            }
            if let Some(lease) = deployment.service_lease.as_ref() {
                effective_env.insert(
                    "SORACLOUD_SERVICE_LEASE_EXPIRES_SEQUENCE".to_owned(),
                    lease.lease_expires_sequence.to_string(),
                );
                effective_env.insert(
                    "SORACLOUD_SERVICE_PREPAID_BALANCE".to_owned(),
                    lease.prepaid_runtime_balance.to_string(),
                );
                effective_env.insert(
                    "SORACLOUD_SERVICE_QUOTA_CLASS".to_owned(),
                    lease.quota_class.clone(),
                );
                effective_env.insert(
                    "SORACLOUD_SERVICE_REMAINING_BALANCE".to_owned(),
                    remaining_runtime_balance
                        .as_ref()
                        .map_or_else(|| "0".to_owned(), ToString::to_string),
                );
            }
            for volume in &lease_volumes {
                let env_suffix = sanitize_env_var_component(&volume.volume_name);
                effective_env.insert(
                    format!("SORACLOUD_LEASE_VOLUME_{env_suffix}_DIR"),
                    if bundle.container.runtime == SoraContainerRuntimeV1::Inrou {
                        volume.mount_path.clone()
                    } else {
                        volume.local_materialization_dir.clone()
                    },
                );
                effective_env.insert(
                    format!("SORACLOUD_LEASE_VOLUME_{env_suffix}_MOUNT_PATH"),
                    volume.mount_path.clone(),
                );
            }
            let local_replicas = if bundle.container.runtime == SoraContainerRuntimeV1::Inrou {
                build_hosted_http_local_replica_plans(
                    &service_dir,
                    &local_inrou_assignments,
                    hosted_http_runtime_state.as_ref(),
                    hydration_complete,
                    hosted_http_lease_active,
                )
            } else {
                Vec::new()
            };
            let hosts_inrou_locally =
                hosted_http_lease_active && !local_inrou_assignments.is_empty();
            let plan = SoracloudRuntimeServicePlan {
                service_name: service_name.clone(),
                service_version: service_version.clone(),
                role,
                traffic_percent,
                runtime: bundle.container.runtime,
                execution_plane: bundle.service.execution_plane,
                bundle_hash: bundle.container.bundle_hash.to_string(),
                bundle_path: bundle.container.bundle_path.clone(),
                entrypoint: bundle.container.entrypoint.clone(),
                inrou: build_inrou_runtime_plan(bundle, local_inrou_assignments.first()),
                bundle_cache_path: bundle_cache_path.display().to_string(),
                bundle_available_locally,
                process_generation: match bundle.container.runtime {
                    iroha_data_model::soracloud::SoraContainerRuntimeV1::Ivm => {
                        is_runtime_active.then_some(deployment.process_generation)
                    }
                    SoraContainerRuntimeV1::Inrou => {
                        hosts_inrou_locally.then_some(deployment.process_generation)
                    }
                },
                desired_replica_count: bundle.service.replicas.get(),
                local_replica_slots: local_replicas
                    .iter()
                    .map(|replica| replica.replica_slot)
                    .collect(),
                local_replicas,
                health_status: if !hydration_complete {
                    SoraServiceHealthStatusV1::Hydrating
                } else {
                    match bundle.container.runtime {
                        iroha_data_model::soracloud::SoraContainerRuntimeV1::Ivm => {
                            hydrated_ivm_service_health_status(
                                active_runtime_state.copied(),
                                bundle.service.execution_plane,
                                bundle.container.runtime,
                                &service_name,
                                &service_version,
                            )
                        }
                        SoraContainerRuntimeV1::Inrou => {
                            if !hosted_http_lease_active {
                                SoraServiceHealthStatusV1::Degraded
                            } else if !hosts_inrou_locally {
                                SoraServiceHealthStatusV1::Unavailable
                            } else {
                                hosted_http_runtime_state
                                    .as_ref()
                                    .filter(|state| {
                                        state.process_generation == deployment.process_generation
                                    })
                                    .map_or(SoraServiceHealthStatusV1::Degraded, |state| {
                                        state.health_status
                                    })
                            }
                        }
                    }
                },
                load_factor_bps: active_runtime_state.map_or(0, |state| state.load_factor_bps),
                reported_pending_mailbox_messages: active_runtime_state
                    .map_or(0, |state| state.pending_mailbox_message_count),
                authoritative_pending_mailbox_messages: authoritative_pending
                    .get(&service_name)
                    .copied()
                    .unwrap_or_default(),
                rollout_handle: deployment
                    .active_rollout
                    .as_ref()
                    .map(|rollout| rollout.rollout_handle.clone()),
                config_generation: deployment.config_generation,
                secret_generation: deployment.secret_generation,
                quota_class: deployment
                    .service_lease
                    .as_ref()
                    .map(|lease| lease.quota_class.clone()),
                service_lease_status,
                lease_expires_sequence: deployment
                    .service_lease
                    .as_ref()
                    .map(|lease| lease.lease_expires_sequence),
                remaining_runtime_balance,
                config_entry_count: u32::try_from(deployment.service_configs.len())
                    .unwrap_or(u32::MAX),
                secret_entry_count: u32::try_from(deployment.service_secrets.len())
                    .unwrap_or(u32::MAX),
                config_exports: bundle.container.config_exports.clone(),
                supports_host_read_config: true,
                supports_host_read_secret_envelope: true,
                supports_private_secret_payload_reads,
                materialization_dir: service_dir.display().to_string(),
                config_materialization_dir: config_dir.display().to_string(),
                effective_env,
                effective_env_materialization_path: effective_env_path.display().to_string(),
                config_exports_materialization_dir: config_exports_dir.display().to_string(),
                secret_envelopes_materialization_dir: secret_envelopes_dir.display().to_string(),
                secret_payload_materialization_dir: secret_payload_dir.display().to_string(),
                lease_volumes,
                mailboxes: bundle
                    .service
                    .handlers
                    .iter()
                    .filter_map(|handler| {
                        handler
                            .mailbox
                            .as_ref()
                            .map(|mailbox| SoracloudRuntimeMailboxPlan {
                                handler_name: handler.handler_name.to_string(),
                                queue_name: mailbox.queue_name.to_string(),
                                max_pending_messages: mailbox.max_pending_messages.get(),
                                max_message_bytes: mailbox.max_message_bytes.get(),
                                retention_blocks: mailbox.retention_blocks.get(),
                            })
                    })
                    .collect(),
                artifacts: artifact_plans,
            };
            version_plans.insert(service_version, plan);
        }
        services.insert(service_name, version_plans);
    }

    let apartments = world
        .soracloud_agent_apartments()
        .iter()
        .map(|(apartment_name, record)| {
            (
                apartment_name.clone(),
                build_apartment_plan(apartment_name, record, state_dir),
            )
        })
        .collect();
    let hf_sources = build_hf_source_plans(world, &services, &apartments, state_dir);

    Ok(SoracloudRuntimeSnapshot {
        schema_version: SoracloudRuntimeSnapshot::default().schema_version,
        observed_height: u64::try_from(view.height()).unwrap_or(u64::MAX),
        observed_block_hash: view.latest_block_hash().map(|hash| hash.to_string()),
        local_peer_id: local_peer_id.map(ToOwned::to_owned),
        services,
        apartments,
        hf_sources,
    })
}

fn build_hf_source_plans(
    world: &impl WorldReadOnly,
    services: &BTreeMap<String, BTreeMap<String, SoracloudRuntimeServicePlan>>,
    apartments: &BTreeMap<String, SoracloudRuntimeApartmentPlan>,
    state_dir: &Path,
) -> BTreeMap<String, SoracloudRuntimeHfSourcePlan> {
    let mut plans = BTreeMap::new();

    for (source_id, source) in world.soracloud_hf_sources().iter() {
        let source_id_string = source_id.to_string();
        let import_manifest = match read_hf_import_manifest(state_dir, &source_id_string) {
            Ok(manifest) => manifest,
            Err(error) => {
                iroha_logger::warn!(
                    ?error,
                    source_id = %source_id_string,
                    "failed to read local HF import manifest while building runtime snapshot"
                );
                None
            }
        };
        let pool_records = world
            .soracloud_hf_shared_lease_pools()
            .iter()
            .filter_map(|(_pool_id, pool)| (pool.source_id == *source_id).then_some(pool))
            .collect::<Vec<_>>();

        let pool_count = u32::try_from(pool_records.len()).unwrap_or(u32::MAX);
        let active_pool_count = u32::try_from(
            pool_records
                .iter()
                .filter(|pool| {
                    matches!(
                        pool.status,
                        SoraHfSharedLeaseStatusV1::Active | SoraHfSharedLeaseStatusV1::Draining
                    )
                })
                .count(),
        )
        .unwrap_or(u32::MAX);
        let mut active_member_count = 0_u32;
        let mut queued_window_count = 0_u32;
        let mut bound_service_names = BTreeSet::new();
        let mut bound_apartment_names = BTreeSet::new();
        let pool_ids = pool_records
            .iter()
            .map(|pool| pool.pool_id.to_string())
            .collect::<BTreeSet<_>>();

        for pool in &pool_records {
            active_member_count = active_member_count.saturating_add(pool.active_member_count);
            if let Some(next_window) = pool.queued_next_window.as_ref() {
                queued_window_count = queued_window_count.saturating_add(1);
                bound_service_names.insert(next_window.service_name.to_string());
                if let Some(apartment_name) = next_window.apartment_name.as_ref() {
                    bound_apartment_names.insert(apartment_name.to_string());
                }
            }
        }
        for ((member_pool_id, _account_id), member) in
            world.soracloud_hf_shared_lease_members().iter()
        {
            if member.status == SoraHfSharedLeaseMemberStatusV1::Active
                && pool_ids.contains(member_pool_id)
            {
                bound_service_names.extend(member.service_bindings.iter().cloned());
                bound_apartment_names.extend(member.apartment_bindings.iter().cloned());
            }
        }

        let bound_service_names = bound_service_names.into_iter().collect::<Vec<_>>();
        let bound_apartment_names = bound_apartment_names.into_iter().collect::<Vec<_>>();
        let mut materialized_service_names = Vec::new();
        let mut materialized_apartment_names = Vec::new();
        let mut hydrating_service_count = 0_u32;
        let mut bundle_cache_miss_count = 0_u32;
        let mut artifact_cache_miss_count = 0_u32;

        for service_name in &bound_service_names {
            let Some(version_plans) = services.get(service_name) else {
                continue;
            };
            materialized_service_names.push(service_name.clone());

            let mut service_hydrating = false;
            for plan in version_plans.values() {
                if !plan.bundle_available_locally {
                    service_hydrating = true;
                    bundle_cache_miss_count = bundle_cache_miss_count.saturating_add(1);
                }
                for artifact in &plan.artifacts {
                    if artifact.available_locally {
                        continue;
                    }
                    service_hydrating = true;
                    artifact_cache_miss_count = artifact_cache_miss_count.saturating_add(1);
                }
            }
            if service_hydrating {
                hydrating_service_count = hydrating_service_count.saturating_add(1);
            }
        }

        for apartment_name in &bound_apartment_names {
            if apartments.contains_key(apartment_name) {
                materialized_apartment_names.push(apartment_name.clone());
            }
        }

        let bound_service_count = u32::try_from(bound_service_names.len()).unwrap_or(u32::MAX);
        let materialized_service_count =
            u32::try_from(materialized_service_names.len()).unwrap_or(u32::MAX);
        let bound_apartment_count = u32::try_from(bound_apartment_names.len()).unwrap_or(u32::MAX);
        let materialized_apartment_count =
            u32::try_from(materialized_apartment_names.len()).unwrap_or(u32::MAX);
        let import_complete = import_manifest
            .as_ref()
            .is_some_and(|manifest| manifest.import_error.is_none());
        let import_failed = import_manifest
            .as_ref()
            .is_some_and(|manifest| manifest.import_error.is_some());

        let runtime_status = derive_hf_runtime_status(
            source.status,
            import_complete,
            import_failed,
            bound_service_count,
            materialized_service_count,
            hydrating_service_count,
            bound_apartment_count,
            materialized_apartment_count,
            bundle_cache_miss_count,
            artifact_cache_miss_count,
        );

        plans.insert(
            source_id_string,
            SoracloudRuntimeHfSourcePlan {
                source_id: source_id.to_string(),
                repo_id: source.repo_id.clone(),
                resolved_revision: source.resolved_revision.clone(),
                model_name: source.model_name.clone(),
                adapter_id: source.adapter_id.clone(),
                authoritative_status: source.status,
                runtime_status,
                pool_count,
                active_pool_count,
                active_member_count,
                queued_window_count,
                bound_service_count,
                bound_service_names,
                materialized_service_count,
                materialized_service_names,
                hydrating_service_count,
                bound_apartment_count,
                bound_apartment_names,
                materialized_apartment_count,
                materialized_apartment_names,
                bundle_cache_miss_count,
                artifact_cache_miss_count,
                last_error: import_manifest
                    .as_ref()
                    .and_then(|manifest| manifest.import_error.clone())
                    .or_else(|| source.last_error.clone()),
            },
        );
    }

    plans
}

fn derive_hf_runtime_status(
    authoritative_status: SoraHfSourceStatusV1,
    import_complete: bool,
    import_failed: bool,
    bound_service_count: u32,
    materialized_service_count: u32,
    hydrating_service_count: u32,
    bound_apartment_count: u32,
    materialized_apartment_count: u32,
    bundle_cache_miss_count: u32,
    artifact_cache_miss_count: u32,
) -> SoracloudRuntimeHfSourceStatus {
    match authoritative_status {
        SoraHfSourceStatusV1::Failed => SoracloudRuntimeHfSourceStatus::Failed,
        SoraHfSourceStatusV1::Retired => SoracloudRuntimeHfSourceStatus::Retired,
        SoraHfSourceStatusV1::PendingImport | SoraHfSourceStatusV1::Ready => {
            if import_failed {
                return SoracloudRuntimeHfSourceStatus::Failed;
            }
            let has_runtime_bindings = bound_service_count > 0 || bound_apartment_count > 0;
            let deployment_missing = materialized_service_count < bound_service_count
                || materialized_apartment_count < bound_apartment_count;
            let hydration_missing = hydrating_service_count > 0
                || bundle_cache_miss_count > 0
                || artifact_cache_miss_count > 0;

            if !import_complete {
                SoracloudRuntimeHfSourceStatus::PendingImport
            } else if !has_runtime_bindings {
                if authoritative_status == SoraHfSourceStatusV1::Ready {
                    SoracloudRuntimeHfSourceStatus::Ready
                } else {
                    SoracloudRuntimeHfSourceStatus::PendingDeployment
                }
            } else if deployment_missing {
                SoracloudRuntimeHfSourceStatus::PendingDeployment
            } else if hydration_missing {
                SoracloudRuntimeHfSourceStatus::Hydrating
            } else {
                SoracloudRuntimeHfSourceStatus::Ready
            }
        }
    }
}

fn build_apartment_plan(
    apartment_name: &str,
    record: &SoraAgentApartmentRecordV1,
    state_dir: &Path,
) -> SoracloudRuntimeApartmentPlan {
    let apartment_root = state_dir
        .join("apartments")
        .join(sanitize_path_component(apartment_name));
    SoracloudRuntimeApartmentPlan {
        apartment_name: apartment_name.to_string(),
        manifest_hash: record.manifest_hash.to_string(),
        status: record.status,
        process_generation: record.process_generation,
        lease_expires_sequence: record.lease_expires_sequence,
        last_active_sequence: record.last_active_sequence,
        materialization_dir: apartment_root.display().to_string(),
        pending_wallet_request_count: u32::try_from(record.pending_wallet_requests.len())
            .unwrap_or(u32::MAX),
        pending_mailbox_message_count: u32::try_from(record.mailbox_queue.len())
            .unwrap_or(u32::MAX),
        autonomy_budget_remaining_units: record.autonomy_budget_remaining_units,
        approved_artifact_count: u32::try_from(record.artifact_allowlist.len()).unwrap_or(u32::MAX),
        autonomy_run_count: u32::try_from(record.autonomy_run_history.len()).unwrap_or(u32::MAX),
        revoked_policy_capability_count: u32::try_from(record.revoked_policy_capabilities.len())
            .unwrap_or(u32::MAX),
    }
}

fn build_artifact_plans(
    bundle: &SoraDeploymentBundleV1,
    artifacts_root: &Path,
    cache_budgets: &iroha_config::parameters::actual::SoracloudRuntimeCacheBudgets,
) -> Vec<SoracloudRuntimeArtifactPlan> {
    let mut artifacts = Vec::with_capacity(bundle.service.artifacts.len().saturating_add(1));
    let bundle_cache_path = artifacts_root.join(hash_cache_name(bundle.container.bundle_hash));
    artifacts.push(SoracloudRuntimeArtifactPlan {
        kind: SoraArtifactKindV1::Bundle,
        artifact_hash: bundle.container.bundle_hash.to_string(),
        artifact_path: bundle.container.bundle_path.clone(),
        handler_name: None,
        local_cache_path: bundle_cache_path.display().to_string(),
        available_locally: verify_cached_soracloud_artifact(
            &bundle_cache_path,
            bundle.container.bundle_hash,
            runtime_cache_budget_for_kind(SoraArtifactKindV1::Bundle, cache_budgets),
        )
        .is_ok(),
    });
    artifacts.extend(bundle.service.artifacts.iter().map(|artifact| {
        let cache_path = artifacts_root.join(hash_cache_name(artifact.artifact_hash));
        SoracloudRuntimeArtifactPlan {
            kind: artifact.kind,
            artifact_hash: artifact.artifact_hash.to_string(),
            artifact_path: artifact.artifact_path.clone(),
            handler_name: artifact.handler_name.as_ref().map(ToString::to_string),
            local_cache_path: cache_path.display().to_string(),
            available_locally: verify_cached_soracloud_artifact(
                &cache_path,
                artifact.artifact_hash,
                runtime_cache_budget_for_kind(artifact.kind, cache_budgets),
            )
            .is_ok(),
        }
    }));
    artifacts
}

fn runtime_cache_budget_for_kind(
    kind: SoraArtifactKindV1,
    cache_budgets: &iroha_config::parameters::actual::SoracloudRuntimeCacheBudgets,
) -> u64 {
    match kind {
        SoraArtifactKindV1::Bundle => cache_budgets.bundle_bytes.get(),
        SoraArtifactKindV1::StaticAsset => cache_budgets.static_asset_bytes.get(),
        SoraArtifactKindV1::Journal => cache_budgets.journal_bytes.get(),
        SoraArtifactKindV1::Checkpoint => cache_budgets.checkpoint_bytes.get(),
        SoraArtifactKindV1::ModelArtifact => cache_budgets.model_artifact_bytes.get(),
        SoraArtifactKindV1::ModelWeights => cache_budgets.model_weight_bytes.get(),
    }
}

fn collect_service_revision_registry(
    view: &StateView<'_>,
) -> BTreeMap<(String, String), SoraDeploymentBundleV1> {
    view.world()
        .soracloud_service_revisions()
        .iter()
        .map(|((service_name, service_version), bundle)| {
            (
                (service_name.clone(), service_version.clone()),
                bundle.clone(),
            )
        })
        .collect()
}

fn collect_active_versions(
    deployment: &SoraServiceDeploymentStateV1,
) -> Vec<(String, SoracloudRuntimeRevisionRole, u8)> {
    let mut versions = Vec::new();
    if let Some(rollout) = deployment.active_rollout.as_ref() {
        let traffic_percent = rollout.traffic_percent.min(100);
        let baseline_percent = 100u8.saturating_sub(traffic_percent);
        versions.push((
            deployment.current_service_version.clone(),
            SoracloudRuntimeRevisionRole::Active,
            baseline_percent,
        ));
        if rollout.candidate_version != deployment.current_service_version {
            versions.push((
                rollout.candidate_version.clone(),
                SoracloudRuntimeRevisionRole::CanaryCandidate,
                traffic_percent,
            ));
        }
    } else {
        versions.push((
            deployment.current_service_version.clone(),
            SoracloudRuntimeRevisionRole::Active,
            100,
        ));
    }
    versions
}

fn hydrated_ivm_service_health_status(
    runtime_state: Option<&SoraServiceRuntimeStateV1>,
    execution_plane: iroha_data_model::soracloud::SoraServiceExecutionPlaneV1,
    runtime: iroha_data_model::soracloud::SoraContainerRuntimeV1,
    service_name: &str,
    service_version: &str,
) -> SoraServiceHealthStatusV1 {
    if let Some(state) = runtime_state {
        return state.health_status;
    }
    if ensure_ivm_runtime(execution_plane, runtime, service_name, service_version).is_ok() {
        SoraServiceHealthStatusV1::Healthy
    } else {
        SoraServiceHealthStatusV1::Degraded
    }
}

fn authoritative_mailbox_counts(
    messages: &impl StorageReadOnly<Hash, SoraServiceMailboxMessageV1>,
    receipts: &impl StorageReadOnly<Hash, SoraRuntimeReceiptV1>,
) -> BTreeMap<String, u32> {
    let consumed: BTreeSet<Hash> = receipts
        .iter()
        .filter_map(|(_receipt_id, receipt)| receipt.mailbox_message_id)
        .collect();
    let mut counts = BTreeMap::new();
    for (_, message) in messages.iter() {
        if consumed.contains(&message.message_id) {
            continue;
        }
        let entry = counts.entry(message.to_service.to_string()).or_insert(0u32);
        *entry = entry.saturating_add(1);
    }
    counts
}

fn collect_committed_service_state_entries(
    view: &StateView<'_>,
    service_name: &str,
) -> BTreeMap<(String, String), SoraServiceStateEntryV1> {
    view.world()
        .soracloud_service_state_entries()
        .iter()
        .filter(|((_service, _binding, _key), entry)| entry.service_name.as_ref() == service_name)
        .map(|((_service, binding, key), entry)| ((binding.clone(), key.clone()), entry.clone()))
        .collect()
}

fn deterministic_mailbox_failure_result(
    request: SoracloudOrderedMailboxExecutionRequest,
    outcome_label: &str,
    health_status: SoraServiceHealthStatusV1,
) -> SoracloudOrderedMailboxExecutionResult {
    deterministic_mailbox_failure_result_with_message(
        request,
        outcome_label,
        outcome_label.to_owned(),
        health_status,
    )
}

fn deterministic_mailbox_failure_result_with_message(
    request: SoracloudOrderedMailboxExecutionRequest,
    outcome_label: &str,
    detail: String,
    health_status: SoraServiceHealthStatusV1,
) -> SoracloudOrderedMailboxExecutionResult {
    let result_commitment = Hash::new(Encode::encode(&(
        "soracloud:runtime-failure:v1",
        request.mailbox_message.message_id,
        request.deployment.service_name.as_ref(),
        request.deployment.current_service_version.as_str(),
        request.mailbox_message.to_handler.as_ref(),
        request.execution_sequence,
        outcome_label,
        detail,
    )));
    let receipt_id = mailbox_receipt_id(
        request.mailbox_message.message_id,
        request.deployment.service_name.as_ref(),
        &request.deployment.current_service_version,
        request.execution_sequence,
        outcome_label,
    );
    SoracloudOrderedMailboxExecutionResult {
        state_mutations: Vec::new(),
        outbound_mailbox_messages: Vec::new(),
        response_bytes: Vec::new(),
        content_type: None,
        runtime_state: Some(updated_runtime_state_with_outbound_mailbox(
            request.runtime_state.clone(),
            &request,
            health_status,
            &[],
        )),
        runtime_receipt: SoraRuntimeReceiptV1 {
            schema_version: SORA_RUNTIME_RECEIPT_VERSION_V1,
            receipt_id,
            service_name: request.deployment.service_name,
            service_version: request.deployment.current_service_version,
            handler_name: request.mailbox_message.to_handler.clone(),
            handler_class: request
                .handler
                .as_ref()
                .map(|handler| handler.class)
                .unwrap_or(SoraServiceHandlerClassV1::Update),
            request_commitment: request.mailbox_message.payload_commitment,
            result_commitment,
            certified_by: SoraCertifiedResponsePolicyV1::None,
            emitted_sequence: request.execution_sequence,
            mailbox_message_id: Some(request.mailbox_message.message_id),
            journal_artifact_hash: None,
            checkpoint_artifact_hash: None,
            placement_id: None,
            selected_validator_account_id: None,
            selected_peer_id: None,
        },
    }
}

fn mailbox_receipt_id(
    message_id: Hash,
    service_name: &str,
    service_version: &str,
    execution_sequence: u64,
    outcome_label: &str,
) -> Hash {
    Hash::new(
        format!(
            "soracloud:runtime-receipt:{message_id}:{service_name}:{service_version}:{execution_sequence}:{outcome_label}"
        )
        .as_bytes(),
    )
}

fn synthetic_runtime_state(
    request: &SoracloudOrderedMailboxExecutionRequest,
    health_status: SoraServiceHealthStatusV1,
) -> iroha_data_model::soracloud::SoraServiceRuntimeStateV1 {
    iroha_data_model::soracloud::SoraServiceRuntimeStateV1 {
        schema_version: iroha_data_model::soracloud::SORA_SERVICE_RUNTIME_STATE_VERSION_V1,
        service_name: request.deployment.service_name.clone(),
        active_service_version: request.deployment.current_service_version.clone(),
        health_status,
        load_factor_bps: 0,
        materialized_bundle_hash: request.bundle.container.bundle_hash,
        rollout_handle: request
            .deployment
            .active_rollout
            .as_ref()
            .map(|rollout| rollout.rollout_handle.clone()),
        pending_mailbox_message_count: request.authoritative_pending_mailbox_messages,
        last_receipt_id: None,
    }
}

fn updated_runtime_state_with_outbound_mailbox(
    runtime_state: Option<iroha_data_model::soracloud::SoraServiceRuntimeStateV1>,
    request: &SoracloudOrderedMailboxExecutionRequest,
    health_status: SoraServiceHealthStatusV1,
    outbound_mailbox_messages: &[SoraServiceMailboxMessageV1],
) -> iroha_data_model::soracloud::SoraServiceRuntimeStateV1 {
    let mut runtime_state =
        runtime_state.unwrap_or_else(|| synthetic_runtime_state(request, health_status));
    let self_requeued = outbound_mailbox_messages
        .iter()
        .filter(|message| message.to_service == request.deployment.service_name)
        .count();
    runtime_state.health_status = health_status;
    runtime_state.pending_mailbox_message_count = request
        .authoritative_pending_mailbox_messages
        .saturating_sub(1)
        .saturating_add(u32::try_from(self_requeued).unwrap_or(u32::MAX));
    runtime_state
}

fn ensure_ivm_runtime(
    execution_plane: iroha_data_model::soracloud::SoraServiceExecutionPlaneV1,
    runtime: iroha_data_model::soracloud::SoraContainerRuntimeV1,
    service_name: &str,
    service_version: &str,
) -> Result<(), String> {
    if execution_plane
        != iroha_data_model::soracloud::SoraServiceExecutionPlaneV1::DeterministicService
    {
        return Err(format!(
            "service `{service_name}` revision `{service_version}` targets unsupported Soracloud execution plane `{:?}`; deterministic local reads and mailbox execution require `DeterministicService`",
            execution_plane
        ));
    }
    match runtime {
        iroha_data_model::soracloud::SoraContainerRuntimeV1::Ivm => Ok(()),
        other => Err(format!(
            "service `{service_name}` revision `{service_version}` targets unsupported Soracloud runtime `{:?}`; deterministic local reads and mailbox execution require `Ivm`",
            other
        )),
    }
}

fn authoritative_mailbox_result_commitment(
    request: &SoracloudOrderedMailboxExecutionRequest,
    state_mutations: &[iroha_core::soracloud_runtime::SoracloudDeterministicStateMutation],
    outbound_mailbox_messages: &[SoraServiceMailboxMessageV1],
    response_bytes: &[u8],
    content_type: Option<&str>,
    runtime_state: &SoraServiceRuntimeStateV1,
    journal_artifact_hash: Option<Hash>,
    checkpoint_artifact_hash: Option<Hash>,
) -> Hash {
    let mutation_fingerprints = state_mutations
        .iter()
        .map(|mutation| {
            (
                mutation.binding_name.as_str(),
                mutation.state_key.as_str(),
                mutation.operation,
                mutation.encryption,
                mutation.payload_bytes,
                mutation.payload_commitment,
            )
        })
        .collect::<Vec<_>>();
    let outbound_fingerprints = outbound_mailbox_messages
        .iter()
        .map(|message| {
            (
                message.message_id,
                message.from_service.as_ref(),
                message.from_handler.as_ref(),
                message.to_service.as_ref(),
                message.to_handler.as_ref(),
                message.payload_commitment,
                message.available_after_sequence,
                message.expires_at_sequence,
            )
        })
        .collect::<Vec<_>>();
    let response_fingerprint = (
        content_type,
        Hash::new(response_bytes),
        runtime_state.clone(),
        journal_artifact_hash,
        checkpoint_artifact_hash,
    );
    Hash::new(Encode::encode(&(
        "soracloud:runtime-result:v1",
        request.mailbox_message.message_id,
        request.deployment.service_name.as_ref(),
        request.deployment.current_service_version.as_str(),
        request.mailbox_message.to_handler.as_ref(),
        request.execution_sequence,
        mutation_fingerprints,
        outbound_fingerprints,
        response_fingerprint,
    )))
}

fn mailbox_payload_tlv_bytes(payload_bytes: &[u8]) -> Result<Vec<u8>, VMError> {
    if payload_bytes.is_empty() {
        return Ok(make_pointer_tlv(PointerType::Blob, &[]));
    }
    if ivm::pointer_abi::validate_tlv_bytes(payload_bytes).is_ok() {
        return Ok(payload_bytes.to_vec());
    }
    Ok(make_pointer_tlv(PointerType::Blob, payload_bytes))
}

fn make_pointer_tlv(pointer_type: PointerType, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(7 + payload.len() + Hash::LENGTH);
    out.extend_from_slice(&(pointer_type as u16).to_be_bytes());
    out.push(1);
    out.extend_from_slice(&(u32::try_from(payload.len()).unwrap_or(u32::MAX)).to_be_bytes());
    out.extend_from_slice(payload);
    out.extend_from_slice(Hash::new(payload).as_ref());
    out
}

fn vm_error_label(error: &VMError) -> &'static str {
    match error.as_unmetered() {
        VMError::OutOfGas => "out_of_gas",
        VMError::OutOfMemory => "out_of_memory",
        VMError::MemoryAccessViolation { .. } => "memory_access_violation",
        VMError::MisalignedAccess { .. } => "misaligned_access",
        VMError::MemoryOutOfBounds => "memory_out_of_bounds",
        VMError::UnalignedAccess => "unaligned_access",
        VMError::MemoryPermissionDenied => "memory_permission_denied",
        VMError::DecodeError => "decode_error",
        VMError::InvalidOpcode(_) => "invalid_opcode",
        VMError::UnknownSyscall(_) => "unknown_syscall",
        VMError::HostUnavailable => "host_unavailable",
        VMError::NotImplemented { .. } => "not_implemented",
        VMError::SyscallGasQuoteExceeded { .. } => "syscall_gas_quote_exceeded",
        VMError::SyscallMeteringModeMismatch { .. } => "syscall_metering_mode_mismatch",
        VMError::GasCostOverflow => "gas_cost_overflow",
        VMError::SyscallOutOfGas { .. } => "syscall_out_of_gas",
        VMError::NumericFault(_) => "numeric_fault",
        VMError::PointerAbiFault(_) => "pointer_abi_fault",
        VMError::AssertionFailed => "assertion_failed",
        VMError::ContractAbort { .. } => "contract_abort",
        VMError::ExceededMaxCycles => "exceeded_max_cycles",
        VMError::InvalidMetadata => "invalid_metadata",
        VMError::UnsupportedProgramVersion { .. } => "unsupported_program_version",
        VMError::UnsupportedProgramFeatureBits { .. } => "unsupported_program_feature_bits",
        VMError::UnsupportedProgramAbiVersion { .. } => "unsupported_program_abi_version",
        VMError::ProgramVectorLengthTooLarge { .. } => "program_vector_length_too_large",
        VMError::ArtifactAbiHashMismatch { .. } => "artifact_abi_hash_mismatch",
        VMError::GenericSyscallNotAllowed { .. } => "generic_syscall_not_allowed",
        VMError::InvalidVectorLength { .. } => "invalid_vector_length",
        VMError::MissingHalt => "missing_halt",
        VMError::VectorExtensionDisabled => "vector_disabled",
        VMError::ZkExtensionDisabled => "zk_disabled",
        VMError::NullifierAlreadyUsed => "nullifier_used",
        VMError::PermissionDenied => "permission_denied",
        VMError::PrivacyViolation => "privacy_violation",
        VMError::RegisterOutOfBounds => "register_out_of_bounds",
        VMError::HTMAbort => "htm_abort",
        VMError::NoritoInvalid => "norito_invalid",
        VMError::AbiTypeNotAllowed { .. } => "abi_type_not_allowed",
        VMError::HostOutputBudgetExceeded { .. } => "host_output_budget_exceeded",
        VMError::AmxBudgetExceeded { .. } => "amx_budget_exceeded",
        VMError::Metered { .. } => unreachable!("as_unmetered peels metered wrappers"),
    }
}

fn persist_staged_runtime_artifact(
    root: PathBuf,
    artifact: Option<&StagedRuntimeArtifact>,
) -> Result<Option<Hash>, SoracloudRuntimeExecutionError> {
    let Some(artifact) = artifact else {
        return Ok(None);
    };
    fs::create_dir_all(&root).map_err(|error| {
        SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Internal,
            format!(
                "create Soracloud runtime artifact root {}: {error}",
                root.display()
            ),
        )
    })?;
    let path = root.join(hash_cache_name(artifact.artifact_hash));
    fs::write(&path, &artifact.bytes).map_err(|error| {
        SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Internal,
            format!(
                "persist Soracloud runtime artifact `{}` at {}: {error}",
                artifact.artifact_path,
                path.display()
            ),
        )
    })?;
    Ok(Some(artifact.artifact_hash))
}

fn sanitized_relative_material_path(key: &str) -> Result<PathBuf, VMError> {
    if key.trim().is_empty() {
        return Err(VMError::PermissionDenied);
    }
    let mut path = PathBuf::new();
    for component in key.split('/') {
        if component.is_empty() || matches!(component, "." | "..") {
            return Err(VMError::PermissionDenied);
        }
        path.push(sanitize_path_component(component));
    }
    Ok(path)
}

fn url_host_port(url: &str) -> Option<(String, u16)> {
    let parsed = reqwest::Url::parse(url).ok()?;
    Some((
        parsed.host_str()?.to_owned(),
        parsed.port_or_known_default()?,
    ))
}

fn hash_cache_name(hash: Hash) -> String {
    sanitize_path_component(&hash.to_string())
}

fn normalize_provider_base_url(raw: &str) -> Option<reqwest::Url> {
    normalize_provider_origin_url(raw, false)
}

#[cfg(not(test))]
fn normalize_remote_provider_base_url(raw: &str) -> Option<reqwest::Url> {
    normalize_provider_base_url(raw)
}

#[cfg(test)]
fn normalize_remote_provider_base_url(raw: &str) -> Option<reqwest::Url> {
    normalize_provider_origin_url(raw, true)
}

fn normalize_provider_origin_url(
    raw: &str,
    allow_test_loopback_http: bool,
) -> Option<reqwest::Url> {
    if raw.is_empty()
        || raw.trim() != raw
        || raw.contains('*')
        || raw.contains('@')
        || raw.contains('\\')
        || raw.contains('%')
        || raw.chars().any(char::is_control)
    {
        return None;
    }
    let with_scheme = if raw.contains("://") {
        raw.to_owned()
    } else {
        format!("https://{raw}")
    };
    let url = reqwest::Url::parse(&with_scheme).ok()?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != "/"
        || url.port() == Some(0)
    {
        return None;
    }
    let authority_start = raw.find("://").map_or(0, |offset| offset + 3);
    if let Some(path_start) = raw[authority_start..].find('/') {
        let path_start = authority_start.checked_add(path_start)?;
        if &raw[path_start..] != "/" {
            return None;
        }
    }
    let host = url.host_str()?;
    if host.eq_ignore_ascii_case("localhost") || host.ends_with(".localhost") {
        return None;
    }
    let ip_literal = host.parse::<IpAddr>().ok();
    match url.scheme() {
        "https" => {
            if ip_literal.is_some_and(provider_ip_literal_is_disallowed) {
                return None;
            }
        }
        "http"
            if allow_test_loopback_http
                && ip_literal.is_some_and(|address| address.is_loopback()) => {}
        _ => return None,
    }
    Some(url)
}

fn provider_ip_literal_is_disallowed(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => {
            address.is_private()
                || address.is_loopback()
                || address.is_link_local()
                || address.is_multicast()
                || address.is_unspecified()
                || address.is_broadcast()
        }
        IpAddr::V6(address) => {
            address.is_loopback()
                || address.is_unspecified()
                || address.is_multicast()
                || address.is_unique_local()
                || address.is_unicast_link_local()
                || address
                    .to_ipv4()
                    .is_some_and(|mapped| provider_ip_literal_is_disallowed(IpAddr::V4(mapped)))
        }
    }
}

fn current_unix_time_secs() -> Option<u64> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|duration| duration.as_secs())
}

fn provider_advert_is_fresh(advert: &sorafs_manifest::ProviderAdvertV1, now: u64) -> bool {
    now < advert.expires_at
        && advert.validate_with_body(now).is_ok()
        && advert.verify_signature().is_ok()
}

fn normalize_hf_base_url(raw: &str) -> eyre::Result<reqwest::Url> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        eyre::bail!("empty Hugging Face base URL");
    }
    let with_scheme = if trimmed.contains("://") {
        trimmed.to_owned()
    } else {
        format!("https://{trimmed}")
    };
    let mut url = reqwest::Url::parse(&with_scheme).wrap_err("parse Hugging Face base URL")?;
    let normalized_path = match url.path().trim_end_matches('/') {
        "" => "/".to_owned(),
        path => path.to_owned(),
    };
    url.set_path(&normalized_path);
    Ok(url)
}

fn hf_model_info_url(
    api_base_url: &str,
    repo_id: &str,
    requested_revision: &str,
) -> eyre::Result<reqwest::Url> {
    let mut url = normalize_hf_base_url(api_base_url)?;
    {
        let mut segments = url
            .path_segments_mut()
            .map_err(|_| eyre::eyre!("Hugging Face API base URL cannot be a base"))?;
        for component in ["models"]
            .into_iter()
            .chain(repo_id.split('/'))
            .chain(["revision", requested_revision].into_iter())
        {
            segments.push(component);
        }
    }
    Ok(url)
}

fn hf_repo_file_url(
    hub_base_url: &str,
    repo_id: &str,
    requested_revision: &str,
    file_path: &str,
) -> eyre::Result<reqwest::Url> {
    let mut url = normalize_hf_base_url(hub_base_url)?;
    {
        let mut segments = url
            .path_segments_mut()
            .map_err(|_| eyre::eyre!("Hugging Face Hub base URL cannot be a base"))?;
        for component in repo_id
            .split('/')
            .chain(["resolve", requested_revision].into_iter())
            .chain(file_path.split('/'))
        {
            segments.push(component);
        }
    }
    Ok(url)
}

fn hf_inference_url(inference_base_url: &str, repo_id: &str) -> eyre::Result<reqwest::Url> {
    let mut url = normalize_hf_base_url(inference_base_url)?;
    {
        let mut segments = url
            .path_segments_mut()
            .map_err(|_| eyre::eyre!("HF inference base URL cannot be a base"))?;
        for component in repo_id.split('/') {
            segments.push(component);
        }
    }
    Ok(url)
}

fn hf_import_file_selected(path: &str, allowlist: &[String]) -> bool {
    let normalized_path = path.trim().to_ascii_lowercase();
    allowlist.iter().any(|pattern| {
        if let Some(suffix) = pattern.strip_prefix("*.") {
            normalized_path.ends_with(&format!(".{suffix}"))
        } else {
            normalized_path == *pattern
        }
    })
}

fn read_hf_import_manifest(
    state_dir: &Path,
    source_id: &str,
) -> io::Result<Option<HfLocalImportManifestV1>> {
    let path = hf_local_import_manifest_path(state_dir, source_id);
    read_json_optional(&path)
}

fn hf_local_source_root(state_dir: &Path, source_id: &str) -> PathBuf {
    state_dir
        .join("hf_sources")
        .join(sanitize_path_component(source_id))
}

fn hf_local_source_files_root(state_dir: &Path, source_id: &str) -> PathBuf {
    hf_local_source_root(state_dir, source_id).join("files")
}

fn hf_local_import_manifest_path(state_dir: &Path, source_id: &str) -> PathBuf {
    hf_local_source_root(state_dir, source_id).join("import_manifest.json")
}

fn hf_local_runner_script_path(state_dir: &Path) -> PathBuf {
    state_dir
        .join("hf_runtime")
        .join("soracloud_hf_local_runner.py")
}

fn hf_local_runner_stderr_log_path(state_dir: &Path, source_id: &str) -> PathBuf {
    state_dir
        .join("hf_runtime")
        .join("workers")
        .join(format!("{}.stderr.log", sanitize_path_component(source_id)))
}

fn ensure_hf_local_runner_script(state_dir: &Path) -> io::Result<PathBuf> {
    let path = hf_local_runner_script_path(state_dir);
    match fs::read_to_string(&path) {
        Ok(current) if current == HF_LOCAL_RUNNER_SCRIPT_V1 => Ok(path),
        Ok(_) | Err(_) => {
            write_bytes_atomic(&path, HF_LOCAL_RUNNER_SCRIPT_V1.as_bytes())?;
            Ok(path)
        }
    }
}

fn execute_hf_local_runner_request(
    hf_local_workers: &SharedHfLocalRunnerWorkers,
    cache_key: HfLocalRunnerWorkerCacheKey,
    timeout: Duration,
    request_payload: &[u8],
) -> Result<Vec<u8>, SoracloudRuntimeExecutionError> {
    for attempt in 0..2 {
        let worker = ensure_hf_local_runner_worker(hf_local_workers, &cache_key)?;
        let mut worker_guard = worker.lock();
        match worker_guard.request(timeout, request_payload) {
            Ok(output) => return Ok(output),
            Err(error) => {
                worker_guard.stop();
                drop(worker_guard);
                remove_hf_local_runner_worker_if_same(
                    hf_local_workers,
                    &cache_key.source_id,
                    &worker,
                );
                if attempt == 0 {
                    continue;
                }
                return Err(error);
            }
        }
    }
    unreachable!("resident HF local runner retries are bounded")
}

fn ensure_hf_local_runner_worker(
    hf_local_workers: &SharedHfLocalRunnerWorkers,
    cache_key: &HfLocalRunnerWorkerCacheKey,
) -> Result<Arc<Mutex<HfLocalRunnerWorker>>, SoracloudRuntimeExecutionError> {
    loop {
        let existing = {
            let workers = hf_local_workers.lock();
            workers.get(&cache_key.source_id).cloned()
        };
        if let Some(existing) = existing {
            let mut worker = existing.lock();
            let is_compatible = worker.cache_key == *cache_key;
            let is_running = worker.is_running()?;
            drop(worker);
            if is_compatible && is_running {
                return Ok(existing);
            }
            remove_hf_local_runner_worker_if_same(
                hf_local_workers,
                &cache_key.source_id,
                &existing,
            );
            let mut worker = existing.lock();
            worker.stop();
            drop(worker);
            continue;
        }

        let candidate = Arc::new(Mutex::new(HfLocalRunnerWorker::spawn(cache_key.clone())?));
        let mut workers = hf_local_workers.lock();
        match workers.entry(cache_key.source_id.clone()) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(Arc::clone(&candidate));
                return Ok(candidate);
            }
            std::collections::btree_map::Entry::Occupied(_) => {
                drop(workers);
                candidate.lock().stop();
            }
        }
    }
}

fn remove_hf_local_runner_worker_if_same(
    hf_local_workers: &SharedHfLocalRunnerWorkers,
    source_id: &str,
    worker: &Arc<Mutex<HfLocalRunnerWorker>>,
) {
    let mut workers = hf_local_workers.lock();
    let should_remove = workers
        .get(source_id)
        .is_some_and(|current| Arc::ptr_eq(current, worker));
    if should_remove {
        workers.remove(source_id);
    }
}

fn stderr_log_excerpt(path: &Path) -> String {
    let Ok(contents) = fs::read_to_string(path) else {
        return String::new();
    };
    let mut tail = contents
        .lines()
        .rev()
        .take(6)
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(ToOwned::to_owned)
        .collect::<Vec<_>>();
    if tail.is_empty() {
        return String::new();
    }
    tail.reverse();
    tail.join(" | ")
}

impl HfLocalRunnerWorker {
    fn spawn(
        cache_key: HfLocalRunnerWorkerCacheKey,
    ) -> Result<Self, SoracloudRuntimeExecutionError> {
        let program = cache_key.runner_program.trim();
        if program.is_empty() {
            return Err(SoracloudRuntimeExecutionError::new(
                SoracloudRuntimeExecutionErrorKind::Unavailable,
                "generated HF local execution requires a non-empty `soracloud_runtime.hf.local_runner_program`",
            ));
        }

        let state_dir = cache_key
            .runner_script_path
            .parent()
            .and_then(Path::parent)
            .ok_or_else(|| {
                SoracloudRuntimeExecutionError::new(
                    SoracloudRuntimeExecutionErrorKind::Internal,
                    format!(
                        "local HF runner script path `{}` must live under the runtime state directory",
                        cache_key.runner_script_path.display()
                    ),
                )
            })?;
        let stderr_log_path = hf_local_runner_stderr_log_path(state_dir, &cache_key.source_id);
        if let Some(parent) = stderr_log_path.parent() {
            fs::create_dir_all(parent).map_err(|error| {
                SoracloudRuntimeExecutionError::new(
                    SoracloudRuntimeExecutionErrorKind::Internal,
                    format!(
                        "create resident HF worker log directory `{}`: {error}",
                        parent.display()
                    ),
                )
            })?;
        }
        let stderr_log = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&stderr_log_path)
            .map_err(|error| {
                SoracloudRuntimeExecutionError::new(
                    SoracloudRuntimeExecutionErrorKind::Internal,
                    format!(
                        "open resident HF worker stderr log `{}`: {error}",
                        stderr_log_path.display()
                    ),
                )
            })?;

        let mut child = Command::new(program)
            .arg(&cache_key.runner_script_path)
            .arg("--server")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::from(stderr_log))
            .spawn()
            .map_err(|error| {
                SoracloudRuntimeExecutionError::new(
                    SoracloudRuntimeExecutionErrorKind::Unavailable,
                    format!(
                        "spawn resident HF local runner `{program}` for script {}: {error}",
                        cache_key.runner_script_path.display()
                    ),
                )
            })?;
        let stdin = child.stdin.take().ok_or_else(|| {
            SoracloudRuntimeExecutionError::new(
                SoracloudRuntimeExecutionErrorKind::Internal,
                "resident HF local runner stdin pipe is unavailable",
            )
        })?;
        let stdout = child.stdout.take().ok_or_else(|| {
            SoracloudRuntimeExecutionError::new(
                SoracloudRuntimeExecutionErrorKind::Internal,
                "resident HF local runner stdout pipe is unavailable",
            )
        })?;
        let (stdout_tx, stdout_rx) = mpsc::channel();
        let source_id = cache_key.source_id.clone();
        let stdout_reader = thread::Builder::new()
            .name(format!("hf-runner-{}", sanitize_path_component(&source_id)))
            .spawn(move || {
                use io::BufRead as _;

                let mut reader = io::BufReader::new(stdout);
                let mut line = String::new();
                loop {
                    line.clear();
                    match reader.read_line(&mut line) {
                        Ok(0) => break,
                        Ok(_) => {
                            let payload = line.trim_end_matches(['\r', '\n']).as_bytes().to_vec();
                            if stdout_tx.send(Ok(payload)).is_err() {
                                break;
                            }
                        }
                        Err(error) => {
                            let _ = stdout_tx.send(Err(error));
                            break;
                        }
                    }
                }
            })
            .map_err(|error| {
                SoracloudRuntimeExecutionError::new(
                    SoracloudRuntimeExecutionErrorKind::Internal,
                    format!(
                        "spawn resident HF local runner stdout reader for source `{}`: {error}",
                        cache_key.source_id
                    ),
                )
            })?;

        Ok(Self {
            cache_key,
            child,
            stdin,
            stdout_rx,
            stdout_reader: Some(stdout_reader),
            stderr_log_path,
        })
    }

    fn is_running(&mut self) -> Result<bool, SoracloudRuntimeExecutionError> {
        self.child
            .try_wait()
            .map(|status| status.is_none())
            .map_err(|error| {
                SoracloudRuntimeExecutionError::new(
                    SoracloudRuntimeExecutionErrorKind::Unavailable,
                    format!(
                        "poll resident HF local runner for source `{}`: {error}",
                        self.cache_key.source_id
                    ),
                )
            })
    }

    fn request(
        &mut self,
        timeout: Duration,
        request_payload: &[u8],
    ) -> Result<Vec<u8>, SoracloudRuntimeExecutionError> {
        if !self.is_running()? {
            let stderr = stderr_log_excerpt(&self.stderr_log_path);
            return Err(SoracloudRuntimeExecutionError::new(
                SoracloudRuntimeExecutionErrorKind::Unavailable,
                format!(
                    "resident HF local runner for source `{}` is no longer running{}",
                    self.cache_key.source_id,
                    if stderr.is_empty() {
                        String::new()
                    } else {
                        format!(": {stderr}")
                    }
                ),
            ));
        }

        {
            use io::Write as _;

            self.stdin.write_all(request_payload).map_err(|error| {
                SoracloudRuntimeExecutionError::new(
                    SoracloudRuntimeExecutionErrorKind::Unavailable,
                    format!(
                        "write resident HF local runner request for source `{}`: {error}",
                        self.cache_key.source_id
                    ),
                )
            })?;
            self.stdin.write_all(b"\n").map_err(|error| {
                SoracloudRuntimeExecutionError::new(
                    SoracloudRuntimeExecutionErrorKind::Unavailable,
                    format!(
                        "frame resident HF local runner request for source `{}`: {error}",
                        self.cache_key.source_id
                    ),
                )
            })?;
            self.stdin.flush().map_err(|error| {
                SoracloudRuntimeExecutionError::new(
                    SoracloudRuntimeExecutionErrorKind::Unavailable,
                    format!(
                        "flush resident HF local runner request for source `{}`: {error}",
                        self.cache_key.source_id
                    ),
                )
            })?;
        }

        match self.stdout_rx.recv_timeout(timeout) {
            Ok(Ok(payload)) => Ok(payload),
            Ok(Err(error)) => Err(SoracloudRuntimeExecutionError::new(
                SoracloudRuntimeExecutionErrorKind::Unavailable,
                format!(
                    "read resident HF local runner response for source `{}`: {error}",
                    self.cache_key.source_id
                ),
            )),
            Err(mpsc::RecvTimeoutError::Timeout) => Err(SoracloudRuntimeExecutionError::new(
                SoracloudRuntimeExecutionErrorKind::Unavailable,
                format!(
                    "resident HF local runner for source `{}` exceeded timeout of {} ms",
                    self.cache_key.source_id,
                    timeout.as_millis()
                ),
            )),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                let stderr = stderr_log_excerpt(&self.stderr_log_path);
                Err(SoracloudRuntimeExecutionError::new(
                    SoracloudRuntimeExecutionErrorKind::Unavailable,
                    format!(
                        "resident HF local runner for source `{}` exited before returning a response{}",
                        self.cache_key.source_id,
                        if stderr.is_empty() {
                            String::new()
                        } else {
                            format!(": {stderr}")
                        }
                    ),
                ))
            }
        }
    }

    fn stop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(stdout_reader) = self.stdout_reader.take() {
            let _ = stdout_reader.join();
        }
    }
}

impl Drop for HfLocalRunnerWorker {
    fn drop(&mut self) {
        self.stop();
    }
}

impl HostedHttpWorkerAttachment {
    fn cleanup(&mut self) {
        match self {
            Self::FirecrackerKvm(attachment) => attachment.cleanup(),
        }
    }

    fn accounted_egress_bytes(&self) -> io::Result<Option<u64>> {
        match self {
            Self::FirecrackerKvm(attachment) => attachment.accounted_egress_bytes().map(Some),
        }
    }
}

impl HostedHttpWorker {
    fn new(
        cache_key: HostedHttpWorkerCacheKey,
        child: std::process::Child,
        listen_base_url: String,
        egress_accounting_offset_bytes: u64,
        attachment: Option<HostedHttpWorkerAttachment>,
        stderr_log_path: PathBuf,
    ) -> Self {
        Self {
            cache_key,
            child,
            listen_base_url,
            egress_accounting_offset_bytes,
            attachment,
            stderr_log_path,
        }
    }

    fn pid(&self) -> Option<u32> {
        Some(self.child.id())
    }

    fn try_wait(&mut self) -> io::Result<Option<std::process::ExitStatus>> {
        self.child.try_wait()
    }

    fn accounted_egress_bytes(&self) -> Option<u64> {
        if self.cache_key.runtime != SoraContainerRuntimeV1::Inrou {
            return None;
        }
        self.attachment
            .as_ref()
            .and_then(|attachment| attachment.accounted_egress_bytes().ok().flatten())
            .map(|tx_bytes| self.egress_accounting_offset_bytes.saturating_add(tx_bytes))
    }

    fn stop(&mut self) {
        let _ = &self.stderr_log_path;
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(mut attachment) = self.attachment.take() {
            attachment.cleanup();
        }
    }
}

impl Drop for HostedHttpWorker {
    fn drop(&mut self) {
        self.stop();
    }
}

fn hosted_http_runtime_state_path(materialization_dir: &Path) -> PathBuf {
    materialization_dir.join(SORACLOUD_HOSTED_HTTP_RUNTIME_STATE_FILE_V1)
}

fn write_hosted_http_runtime_state(
    materialization_dir: &Path,
    service_name: &str,
    service_version: &str,
    process_generation: u64,
    health_status: SoraServiceHealthStatusV1,
    listen_base_url: Option<&str>,
    pid: Option<u32>,
    accounted_egress_bytes: u64,
    last_error: Option<String>,
    replicas: Vec<SoracloudHostedHttpReplicaRuntimeStateV1>,
) -> eyre::Result<()> {
    let runtime_state = SoracloudHostedHttpRuntimeStateV1 {
        schema_version: SORACLOUD_HOSTED_HTTP_RUNTIME_STATE_VERSION_V1,
        service_name: service_name.to_owned(),
        service_version: service_version.to_owned(),
        process_generation,
        health_status,
        listen_base_url: listen_base_url.map(ToOwned::to_owned),
        pid,
        accounted_egress_bytes,
        replicas,
        last_error,
        updated_at_ms: soracloud_runtime_observed_at_ms(),
    };
    write_hosted_http_runtime_state_document(materialization_dir, &runtime_state)
}

fn read_hosted_http_runtime_state(
    materialization_dir: &Path,
) -> io::Result<Option<SoracloudHostedHttpRuntimeStateV1>> {
    read_json_optional(&hosted_http_runtime_state_path(materialization_dir))
}

fn build_native_service_data_dir(state_dir: &Path, service_name: &str) -> PathBuf {
    state_dir
        .join("service_data")
        .join(sanitize_path_component(service_name))
}

fn write_hosted_http_runtime_state_document(
    materialization_dir: &Path,
    runtime_state: &SoracloudHostedHttpRuntimeStateV1,
) -> eyre::Result<()> {
    write_json_atomic(
        &hosted_http_runtime_state_path(materialization_dir),
        runtime_state,
    )
    .map_err(eyre::Report::from)
}

fn runtime_error_summary(error: &eyre::Report) -> String {
    const MAX_RUNTIME_ERROR_BYTES: usize = 4096;

    let mut parts = Vec::new();
    for cause in error.chain() {
        let text = cause.to_string();
        let text = text.trim();
        if text.is_empty() || parts.iter().any(|existing| existing == text) {
            continue;
        }
        parts.push(text.to_owned());
    }

    let mut summary = if parts.is_empty() {
        error.to_string()
    } else {
        parts.join(": ")
    };
    if summary.len() > MAX_RUNTIME_ERROR_BYTES {
        summary.truncate(MAX_RUNTIME_ERROR_BYTES);
        summary.push_str("...");
    }
    summary
}

fn persist_hosted_http_replica_runtime_state(
    materialization_dir: &Path,
    service_name: &str,
    service_version: &str,
    process_generation: u64,
    replica_slot: u16,
    health_status: SoraServiceHealthStatusV1,
    listen_base_url: Option<&str>,
    pid: Option<u32>,
    accounted_egress_bytes: u64,
    last_error: Option<String>,
) -> eyre::Result<SoracloudHostedHttpReplicaRuntimeStateV1> {
    let updated_at_ms = soracloud_runtime_observed_at_ms();
    let replica_runtime_state = SoracloudHostedHttpReplicaRuntimeStateV1 {
        replica_slot,
        health_status,
        listen_base_url: listen_base_url.map(ToOwned::to_owned),
        pid,
        last_error: last_error.clone(),
        updated_at_ms,
    };
    write_hosted_http_runtime_state_document(
        materialization_dir,
        &SoracloudHostedHttpRuntimeStateV1 {
            schema_version: SORACLOUD_HOSTED_HTTP_RUNTIME_STATE_VERSION_V1,
            service_name: service_name.to_owned(),
            service_version: service_version.to_owned(),
            process_generation,
            health_status,
            listen_base_url: listen_base_url.map(ToOwned::to_owned),
            pid,
            accounted_egress_bytes,
            replicas: vec![replica_runtime_state.clone()],
            last_error,
            updated_at_ms,
        },
    )?;
    Ok(replica_runtime_state)
}

fn aggregate_hosted_http_revision_health_status(
    replicas: &[SoracloudHostedHttpReplicaRuntimeStateV1],
) -> SoraServiceHealthStatusV1 {
    if replicas
        .iter()
        .any(|replica| replica.health_status == SoraServiceHealthStatusV1::Healthy)
    {
        return SoraServiceHealthStatusV1::Healthy;
    }
    if replicas
        .iter()
        .any(|replica| replica.health_status == SoraServiceHealthStatusV1::Hydrating)
    {
        return SoraServiceHealthStatusV1::Hydrating;
    }
    if replicas
        .iter()
        .any(|replica| replica.health_status == SoraServiceHealthStatusV1::Degraded)
    {
        return SoraServiceHealthStatusV1::Degraded;
    }
    replicas
        .first()
        .map_or(SoraServiceHealthStatusV1::Degraded, |replica| {
            replica.health_status
        })
}

fn aggregate_hosted_http_revision_listener(
    replicas: &[SoracloudHostedHttpReplicaRuntimeStateV1],
) -> Option<&str> {
    replicas
        .iter()
        .find(|replica| {
            replica.health_status == SoraServiceHealthStatusV1::Healthy
                && replica.listen_base_url.is_some()
        })
        .and_then(|replica| replica.listen_base_url.as_deref())
}

fn aggregate_hosted_http_revision_pid(
    replicas: &[SoracloudHostedHttpReplicaRuntimeStateV1],
) -> Option<u32> {
    replicas
        .iter()
        .find(|replica| {
            replica.health_status == SoraServiceHealthStatusV1::Healthy && replica.pid.is_some()
        })
        .and_then(|replica| replica.pid)
}

fn aggregate_hosted_http_revision_last_error(
    replicas: &[SoracloudHostedHttpReplicaRuntimeStateV1],
) -> Option<String> {
    replicas
        .iter()
        .find_map(|replica| replica.last_error.clone())
}

fn aggregate_hosted_http_revision_accounted_egress_bytes(
    revision_lease_accounting_offset_bytes: u64,
    replica_accounted_egress_bytes: &[u64],
) -> u64 {
    revision_lease_accounting_offset_bytes.saturating_add(
        replica_accounted_egress_bytes
            .iter()
            .map(|accounted| accounted.saturating_sub(revision_lease_accounting_offset_bytes))
            .sum::<u64>(),
    )
}

fn hosted_http_replica_slot_dir_name(replica_slot: u16) -> String {
    format!("replica-{replica_slot:04}")
}

fn hosted_http_replica_materialization_dir(service_dir: &Path, replica_slot: u16) -> PathBuf {
    service_dir
        .join("replicas")
        .join(hosted_http_replica_slot_dir_name(replica_slot))
}

fn build_hosted_http_local_replica_plans(
    service_dir: &Path,
    placements: &[SoraInrouReplicaPlacementV1],
    runtime_state: Option<&SoracloudHostedHttpRuntimeStateV1>,
    hydration_complete: bool,
    hosted_http_lease_active: bool,
) -> Vec<SoracloudRuntimeReplicaPlan> {
    if !hosted_http_lease_active || placements.is_empty() {
        return Vec::new();
    }

    let observed_replicas = runtime_state
        .map(|state| {
            state
                .replicas
                .iter()
                .cloned()
                .map(|replica| (replica.replica_slot, replica))
                .collect::<BTreeMap<_, _>>()
        })
        .unwrap_or_default();
    let default_health = if !hydration_complete {
        SoraServiceHealthStatusV1::Hydrating
    } else {
        SoraServiceHealthStatusV1::Degraded
    };

    placements
        .iter()
        .map(|placement| {
            let replica_slot = placement.replica_slot;
            let materialization_dir =
                hosted_http_replica_materialization_dir(service_dir, replica_slot);
            let observed = observed_replicas.get(&replica_slot);
            SoracloudRuntimeReplicaPlan {
                replica_slot,
                materialization_dir: materialization_dir.display().to_string(),
                health_status: observed.map_or(default_health, |replica| replica.health_status),
                listen_base_url: observed.and_then(|replica| replica.listen_base_url.clone()),
                pid: observed.and_then(|replica| replica.pid),
                last_error: observed.and_then(|replica| replica.last_error.clone()),
            }
        })
        .collect()
}

fn project_hosted_http_replica_plan(
    plan: &SoracloudRuntimeServicePlan,
    replica_slot: u16,
) -> SoracloudRuntimeServicePlan {
    let mut replica_plan = plan.clone();
    let replica_materialization_dir = hosted_http_replica_materialization_dir(
        &PathBuf::from(&plan.materialization_dir),
        replica_slot,
    );
    replica_plan.materialization_dir = replica_materialization_dir.display().to_string();
    replica_plan.local_replica_slots = vec![replica_slot];
    replica_plan.local_replicas = plan
        .local_replicas
        .iter()
        .find(|replica| replica.replica_slot == replica_slot)
        .cloned()
        .map(|replica| vec![replica])
        .unwrap_or_else(|| {
            vec![SoracloudRuntimeReplicaPlan {
                replica_slot,
                materialization_dir: replica_plan.materialization_dir.clone(),
                health_status: plan.health_status,
                listen_base_url: None,
                pid: None,
                last_error: None,
            }]
        });
    replica_plan.effective_env.insert(
        "SORACLOUD_REPLICA_SLOT".to_owned(),
        replica_slot.to_string(),
    );
    for volume in &mut replica_plan.lease_volumes {
        if volume.kind.is_per_replica() {
            volume.local_materialization_dir = hosted_http_per_replica_volume_materialization_dir(
                &PathBuf::from(&volume.local_materialization_dir),
                replica_slot,
            )
            .display()
            .to_string();
        }
    }
    replica_plan
}

fn hosted_http_per_replica_volume_materialization_dir(
    volume_dir: &Path,
    replica_slot: u16,
) -> PathBuf {
    let replica_dir_name = hosted_http_replica_slot_dir_name(replica_slot);
    match (volume_dir.parent(), volume_dir.file_name()) {
        (Some(parent), Some(volume_name)) => parent.join(replica_dir_name).join(volume_name),
        _ => volume_dir.join(replica_dir_name),
    }
}

fn build_hosted_http_service_volume_dir(
    state_dir: &Path,
    service_name: &str,
    service_version: &str,
    volume_kind: SoraLeaseVolumeKindV1,
    volume_name: &str,
) -> PathBuf {
    build_native_service_data_dir(state_dir, service_name)
        .join("revisions")
        .join(sanitize_path_component(service_version))
        .join("volumes")
        .join(if volume_kind.is_per_replica() {
            "per-replica"
        } else {
            "shared"
        })
        .join(sanitize_path_component(volume_name))
}

struct InrouSharedFilesystemMount {
    mount_path: String,
    kind: InrouSharedFilesystemMountKind,
}

enum InrouSharedFilesystemMountKind {
    #[allow(dead_code)]
    Nfs {
        guest_mount_source: String,
        mount_options: String,
    },
    BlockDevice {
        device_serial: String,
        filesystem_type: String,
        mount_options: String,
    },
}

#[allow(dead_code)]
struct InrouLeaseFsExport {
    mount_path: String,
    host_path: PathBuf,
}

struct PortableVmLeaseDisk {
    mount_path: String,
    image_path: PathBuf,
    image_format: &'static str,
    device_serial: String,
    filesystem_type: String,
    mount_options: String,
}

struct PortableVmNetworkPlan {
    netdev: String,
    listen_base_url: String,
    allowlist_hosts: Vec<(String, Ipv4Addr)>,
}

#[derive(Clone, Copy)]
struct PortableVmGuestMachineProfile {
    emulator_candidates: &'static [&'static str],
    machine_type: &'static str,
    serial_console: &'static str,
    root_label: &'static str,
    block_device: &'static str,
    net_device: &'static str,
}

#[derive(Clone, Copy)]
struct PortableVmBundleBinding {
    expected_hash: Hash,
    exact_bytes: u64,
    maximum_bytes: u64,
}

#[cfg(target_os = "linux")]
impl InrouTapNetworkAttachment {
    fn cleanup(&mut self) {
        let delete_link = ["link", "del", "dev", self.tap_name.as_str()];

        if let Some(exportfs_binary) = self.exportfs_binary.as_ref() {
            for export in self.installed_nfs_exports.iter().rev() {
                let export_spec = format!(
                    "{}:{}",
                    export.guest_client,
                    export.export_path_on_host.display()
                );
                let _ = Command::new(exportfs_binary)
                    .args(["-u", export_spec.as_str()])
                    .status();
            }
        }
        for args in self.installed_firewall_rules.iter().rev() {
            let delete_args = inrou_tap_delete_rule_args(args);
            let _ = Command::new(&self.iptables_binary)
                .args(&delete_args)
                .status();
        }
        let _ = Command::new(&self.ip_binary).args(delete_link).status();
    }

    fn accounted_egress_bytes(&self) -> io::Result<u64> {
        if !self.firewall_plan.installs_masquerade_rule() {
            return Ok(0);
        }
        let path = Path::new("/sys/class/net")
            .join(&self.tap_name)
            .join("statistics")
            .join("rx_bytes");
        let contents = fs::read_to_string(&path)?;
        contents.trim().parse::<u64>().map_err(|error| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("parse rx_bytes from {}: {error}", path.display()),
            )
        })
    }
}

#[cfg(not(target_os = "linux"))]
impl InrouTapNetworkAttachment {
    fn cleanup(&mut self) {}

    fn accounted_egress_bytes(&self) -> io::Result<u64> {
        Ok(0)
    }
}

#[allow(dead_code)]
fn resolve_inrou_mke2fs_executable() -> Option<PathBuf> {
    resolve_executable_candidates(&["mke2fs", "mkfs.ext4"]).or_else(|| {
        known_host_executable_paths("mkfs.ext4")
            .into_iter()
            .find(|candidate| candidate.is_file())
    })
}

fn resolve_inrou_qemu_img_executable() -> Option<PathBuf> {
    resolve_executable_candidates(&["qemu-img"])
}

#[cfg(target_os = "linux")]
fn resolve_inrou_rpc_nfsd_executable() -> Option<PathBuf> {
    resolve_executable_on_path("rpc.nfsd")
}

#[allow(dead_code)]
fn resolve_inrou_mount_executable() -> Option<PathBuf> {
    resolve_executable_on_path("mount")
}

#[allow(dead_code)]
fn resolve_inrou_chown_executable() -> Option<PathBuf> {
    resolve_executable_on_path("chown")
}

fn resolve_inrou_bundle_member_path(
    bundle_root: &Path,
    declared_path: &str,
) -> eyre::Result<PathBuf> {
    let relative_components = canonical_inrou_bundle_member_components(declared_path)?;
    let bundle_root = fs::canonicalize(bundle_root)
        .wrap_err_with(|| format!("canonicalize {}", bundle_root.display()))?;
    let candidate = relative_components
        .iter()
        .fold(bundle_root.clone(), |path, component| path.join(component));
    let canonical = fs::canonicalize(&candidate)
        .wrap_err_with(|| format!("canonicalize Inrou bundle member {}", candidate.display()))?;
    if !canonical.starts_with(&bundle_root) {
        eyre::bail!(
            "Inrou bundle member `{declared_path}` resolves outside {}",
            bundle_root.display()
        );
    }
    if !canonical.is_file() {
        eyre::bail!(
            "Inrou bundle member `{declared_path}` must resolve to a regular file under {}",
            bundle_root.display()
        );
    }
    Ok(canonical)
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn ensure_inrou_root_disk(
    base_rootfs_image_path: &Path,
    root_volume: &SoracloudRuntimeLeaseVolumePlan,
) -> eyre::Result<PathBuf> {
    let root_volume_dir = PathBuf::from(&root_volume.local_materialization_dir);
    fs::create_dir_all(&root_volume_dir)
        .wrap_err_with(|| format!("create {}", root_volume_dir.display()))?;
    let root_disk_path = root_volume_dir.join("rootfs.ext4");
    if root_disk_path.exists() {
        return Ok(root_disk_path);
    }

    let base_size = fs::metadata(base_rootfs_image_path)
        .wrap_err_with(|| format!("stat {}", base_rootfs_image_path.display()))?
        .len();
    if base_size > root_volume.max_total_bytes {
        eyre::bail!(
            "Inrou base rootfs {} exceeds root lease budget {} bytes for volume `{}`",
            base_rootfs_image_path.display(),
            root_volume.max_total_bytes,
            root_volume.volume_name
        );
    }
    fs::copy(base_rootfs_image_path, &root_disk_path).wrap_err_with(|| {
        format!(
            "copy immutable Inrou rootfs {} into {}",
            base_rootfs_image_path.display(),
            root_disk_path.display()
        )
    })?;
    Ok(root_disk_path)
}

fn ensure_inrou_portable_root_disk(
    qemu_img: &Path,
    base_rootfs_image_path: &Path,
    root_volume: &SoracloudRuntimeLeaseVolumePlan,
) -> eyre::Result<PathBuf> {
    let root_volume_dir = PathBuf::from(&root_volume.local_materialization_dir);
    fs::create_dir_all(&root_volume_dir)
        .wrap_err_with(|| format!("create {}", root_volume_dir.display()))?;
    let root_disk_path = root_volume_dir.join("rootfs.qcow2");
    if root_disk_path.exists() {
        return Ok(root_disk_path);
    }

    let base_size = fs::metadata(base_rootfs_image_path)
        .wrap_err_with(|| format!("stat {}", base_rootfs_image_path.display()))?
        .len();
    if base_size > root_volume.max_total_bytes {
        eyre::bail!(
            "Inrou base rootfs {} exceeds root lease budget {} bytes for volume `{}`",
            base_rootfs_image_path.display(),
            root_volume.max_total_bytes,
            root_volume.volume_name
        );
    }

    run_host_command(
        qemu_img,
        &[
            "create",
            "-q",
            "-f",
            "qcow2",
            "-F",
            "raw",
            "-b",
            base_rootfs_image_path
                .to_str()
                .ok_or_else(|| eyre::eyre!("non-utf8 path"))?,
            root_disk_path
                .to_str()
                .ok_or_else(|| eyre::eyre!("non-utf8 path"))?,
            &root_volume.max_total_bytes.to_string(),
        ],
    )
    .wrap_err_with(|| {
        format!(
            "create PortableVm root overlay {} with backing file {}",
            root_disk_path.display(),
            base_rootfs_image_path.display()
        )
    })?;
    Ok(root_disk_path)
}

#[cfg(target_os = "linux")]
fn ensure_inrou_nfs_server_running(
    mount_binary: &Path,
    rpc_nfsd_binary: &Path,
) -> eyre::Result<()> {
    let threads_path = Path::new("/proc/fs/nfsd/threads");
    if !threads_path.exists() {
        run_host_command(mount_binary, &["-t", "nfsd", "nfsd", "/proc/fs/nfsd"])
            .wrap_err("mount nfsd pseudo-filesystem for Inrou shared storage")?;
    }
    if !threads_path.exists() {
        eyre::bail!("/proc/fs/nfsd/threads is unavailable after mounting nfsd");
    }
    let current_threads = fs::read_to_string(threads_path)
        .ok()
        .and_then(|value| value.trim().parse::<u32>().ok())
        .unwrap_or(0);
    if current_threads > 0 {
        return Ok(());
    }
    run_host_command(rpc_nfsd_binary, &["8"]).wrap_err("start kernel nfsd threads for Inrou")?;
    let current_threads = fs::read_to_string(threads_path)
        .ok()
        .and_then(|value| value.trim().parse::<u32>().ok())
        .unwrap_or(0);
    if current_threads == 0 {
        eyre::bail!("rpc.nfsd did not report any running threads after startup");
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn ensure_inrou_shared_filesystem_mounts(
    leasefs_exports: &[InrouLeaseFsExport],
    network_attachment: &mut InrouTapNetworkAttachment,
) -> eyre::Result<Vec<InrouSharedFilesystemMount>> {
    if leasefs_exports.is_empty() {
        return Ok(Vec::new());
    }
    let Some(exportfs_binary) = network_attachment.exportfs_binary.clone() else {
        eyre::bail!("Inrou shared service volumes require `exportfs` on PATH");
    };
    let rpc_nfsd_binary = resolve_inrou_rpc_nfsd_executable()
        .ok_or_else(|| eyre::eyre!("Inrou shared service volumes require `rpc.nfsd` on PATH"))?;
    let mount_binary = resolve_inrou_mount_executable()
        .ok_or_else(|| eyre::eyre!("Inrou shared service volumes require `mount` on PATH"))?;
    let chown_binary = resolve_inrou_chown_executable()
        .ok_or_else(|| eyre::eyre!("Inrou shared service volumes require `chown` on PATH"))?;
    ensure_inrou_nfs_server_running(&mount_binary, &rpc_nfsd_binary)?;

    let mut mounts = Vec::new();
    for export in leasefs_exports {
        let volume_dir = &export.host_path;
        fs::set_permissions(volume_dir, fs::Permissions::from_mode(0o770))
            .wrap_err_with(|| format!("chmod {}", volume_dir.display()))?;
        run_host_command(
            &chown_binary,
            &[
                "1000:1000",
                volume_dir
                    .to_str()
                    .ok_or_else(|| eyre::eyre!("non-utf8 path"))?,
            ],
        )
        .wrap_err_with(|| format!("chown shared Inrou volume {}", volume_dir.display()))?;
        let export_options = "rw,sync,no_subtree_check,insecure";
        let export_spec = format!("{}:{}", network_attachment.guest_ip, volume_dir.display());
        run_host_command(
            &exportfs_binary,
            &["-i", "-o", export_options, export_spec.as_str()],
        )
        .wrap_err_with(|| format!("export shared Inrou volume {}", volume_dir.display()))?;
        network_attachment
            .installed_nfs_exports
            .push(InrouNfsExport {
                guest_client: network_attachment.guest_ip.clone(),
                export_path_on_host: volume_dir.clone(),
            });
        mounts.push(InrouSharedFilesystemMount {
            mount_path: export.mount_path.clone(),
            kind: InrouSharedFilesystemMountKind::Nfs {
                guest_mount_source: format!(
                    "{}:{}",
                    network_attachment.host_ip,
                    volume_dir.display()
                ),
                mount_options: "rw,hard,nofail,proto=tcp,port=2049,vers=4".to_owned(),
            },
        });
    }
    Ok(mounts)
}

#[allow(dead_code)]
fn ensure_inrou_leasefs_exports(
    plan: &SoracloudRuntimeServicePlan,
) -> eyre::Result<Vec<InrouLeaseFsExport>> {
    let mut exports = Vec::new();
    for volume in plan
        .lease_volumes
        .iter()
        .filter(|volume| volume.kind != SoraLeaseVolumeKindV1::PersistentRootLeaseVolume)
    {
        let volume_dir = PathBuf::from(&volume.local_materialization_dir);
        fs::create_dir_all(&volume_dir)
            .wrap_err_with(|| format!("create {}", volume_dir.display()))?;
        #[cfg(unix)]
        fs::set_permissions(&volume_dir, fs::Permissions::from_mode(0o777))
            .wrap_err_with(|| format!("chmod {}", volume_dir.display()))?;

        exports.push(InrouLeaseFsExport {
            mount_path: volume.mount_path.clone(),
            host_path: volume_dir,
        });
    }
    Ok(exports)
}

fn ensure_inrou_portable_lease_disks(
    qemu_img: &Path,
    plan: &SoracloudRuntimeServicePlan,
) -> eyre::Result<Vec<PortableVmLeaseDisk>> {
    let mut disks = Vec::new();
    for volume in plan
        .lease_volumes
        .iter()
        .filter(|volume| volume.kind != SoraLeaseVolumeKindV1::PersistentRootLeaseVolume)
    {
        let volume_dir = PathBuf::from(&volume.local_materialization_dir);
        fs::create_dir_all(&volume_dir)
            .wrap_err_with(|| format!("create {}", volume_dir.display()))?;
        let image_path = volume_dir.join("lease.raw");
        if !image_path.exists() {
            run_host_command(
                qemu_img,
                &[
                    "create",
                    "-q",
                    "-f",
                    "raw",
                    image_path
                        .to_str()
                        .ok_or_else(|| eyre::eyre!("non-utf8 path"))?,
                    &volume.max_total_bytes.to_string(),
                ],
            )
            .wrap_err_with(|| {
                format!(
                    "create PortableVm lease disk {} for volume `{}`",
                    image_path.display(),
                    volume.volume_name
                )
            })?;
        }

        disks.push(PortableVmLeaseDisk {
            mount_path: volume.mount_path.clone(),
            image_path,
            image_format: "raw",
            device_serial: portable_vm_block_device_serial(&volume.volume_name),
            filesystem_type: "ext4".to_owned(),
            mount_options: "rw,nofail".to_owned(),
        });
    }
    Ok(disks)
}

fn build_inrou_portable_shared_filesystem_mounts(
    lease_disks: &[PortableVmLeaseDisk],
) -> Vec<InrouSharedFilesystemMount> {
    lease_disks
        .iter()
        .map(|disk| InrouSharedFilesystemMount {
            mount_path: disk.mount_path.clone(),
            kind: InrouSharedFilesystemMountKind::BlockDevice {
                device_serial: disk.device_serial.clone(),
                filesystem_type: disk.filesystem_type.clone(),
                mount_options: disk.mount_options.clone(),
            },
        })
        .collect()
}

fn portable_vm_block_device_serial(volume_name: &str) -> String {
    let sanitized = sanitize_path_component(volume_name);
    format!("sora-{sanitized}").chars().take(20).collect()
}

fn build_portable_vm_network_plan(
    guest_port: u16,
    firewall_plan: &InrouTapFirewallPlan,
) -> eyre::Result<PortableVmNetworkPlan> {
    let host_port = reserve_loopback_tcp_port()?;
    let mut netdev_parts = vec![
        "user".to_owned(),
        "id=net0".to_owned(),
        "ipv6=off".to_owned(),
        format!("hostfwd=tcp:127.0.0.1:{host_port}-:{guest_port}"),
    ];
    let mut allowlist_hosts = Vec::new();
    match firewall_plan {
        InrouTapFirewallPlan::Open => {}
        InrouTapFirewallPlan::Isolated => {
            netdev_parts.push("restrict=on".to_owned());
        }
        InrouTapFirewallPlan::Allowlist(endpoints) => {
            netdev_parts.push("restrict=on".to_owned());
            for endpoint in endpoints {
                netdev_parts.push(format!(
                    "guestfwd=tcp:{}:{}-tcp:{}:{}",
                    endpoint.address, endpoint.port, endpoint.address, endpoint.port
                ));
                allowlist_hosts.push((endpoint.host.clone(), endpoint.address));
            }
            allowlist_hosts.sort();
            allowlist_hosts.dedup();
        }
    }

    Ok(PortableVmNetworkPlan {
        netdev: netdev_parts.join(","),
        listen_base_url: format!("http://127.0.0.1:{host_port}"),
        allowlist_hosts,
    })
}

fn reserve_loopback_tcp_port() -> eyre::Result<u16> {
    let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .wrap_err("bind loopback TCP port for PortableVm host forwarding")?;
    listener
        .local_addr()
        .map(|address| address.port())
        .wrap_err("query PortableVm loopback forwarding port")
}

fn write_inrou_cloud_init_documents(
    materialization_dir: &Path,
    cache_key: &HostedHttpWorkerCacheKey,
    network_config: &str,
    user_data: &str,
) -> eyre::Result<PathBuf> {
    let seed_root = materialization_dir.join("inrou_cloud_init");
    reset_directory(&seed_root).wrap_err_with(|| format!("reset {}", seed_root.display()))?;
    fs::create_dir_all(&seed_root).wrap_err_with(|| format!("create {}", seed_root.display()))?;

    let metadata = format!(
        "instance-id: {}\nlocal-hostname: {}\n",
        sanitize_path_component(&format!(
            "{}-{}-{}-{}",
            cache_key.service_name,
            cache_key.service_version,
            cache_key.process_generation,
            cache_key.replica_slot
        )),
        sanitize_path_component(&format!(
            "inrou-{}-{}",
            cache_key.service_name, cache_key.replica_slot
        ))
    );

    write_bytes_atomic(&seed_root.join("meta-data"), metadata.as_bytes())
        .wrap_err("write Inrou cloud-init meta-data")?;
    write_bytes_atomic(&seed_root.join("network-config"), network_config.as_bytes())
        .wrap_err("write Inrou cloud-init network-config")?;
    write_bytes_atomic(&seed_root.join("user-data"), user_data.as_bytes())
        .wrap_err("write Inrou cloud-init user-data")?;
    Ok(seed_root)
}

fn stage_portable_vm_bundle_block_device(
    materialization_dir: &Path,
    bundle_cache_path: &Path,
    expected_hash: Hash,
    maximum_bytes: u64,
) -> eyre::Result<(PathBuf, u64)> {
    let mut bundle_bytes =
        read_and_verify_cached_artifact(bundle_cache_path, expected_hash, maximum_bytes).map_err(
            |error| {
                eyre::eyre!(
                    "verify PortableVm block-device bundle {}: {}",
                    bundle_cache_path.display(),
                    error.message
                )
            },
        )?;
    if bundle_bytes.is_empty() {
        eyre::bail!("PortableVm bundle block device cannot be empty");
    }
    let exact_bytes = u64::try_from(bundle_bytes.len())
        .wrap_err("PortableVm bundle length does not fit into u64")?;
    let padded_bytes = bundle_bytes
        .len()
        .checked_add(INROU_PORTABLE_BLOCK_SECTOR_BYTES - 1)
        .ok_or_else(|| eyre::eyre!("PortableVm bundle block-device length overflow"))?
        / INROU_PORTABLE_BLOCK_SECTOR_BYTES
        * INROU_PORTABLE_BLOCK_SECTOR_BYTES;
    bundle_bytes.resize(padded_bytes, 0);

    let bundle_path = materialization_dir.join(INROU_PORTABLE_BUNDLE_BLOCK_MEMBER);
    write_bytes_atomic(&bundle_path, &bundle_bytes)
        .wrap_err_with(|| format!("stage verified bundle block {}", bundle_path.display()))?;
    Ok((bundle_path, exact_bytes))
}

fn build_portable_vm_allowlist_hosts_overlay(
    allowlist_hosts: &[(String, Ipv4Addr)],
) -> Option<String> {
    let lines = allowlist_hosts
        .iter()
        .filter(|(host, _address)| host.parse::<IpAddr>().is_err())
        .map(|(host, address)| format!("{address} {host}"))
        .collect::<Vec<_>>();
    (!lines.is_empty()).then(|| {
        let mut overlay = lines.join("\n");
        overlay.push('\n');
        overlay
    })
}

fn portable_vm_kernel_cmdline(profile: PortableVmGuestMachineProfile) -> String {
    format!(
        "console={} root=LABEL={} rw rootwait rootfstype=ext4 panic=1",
        profile.serial_console, profile.root_label
    )
}

fn portable_vm_vcpu_count(resources: &iroha_data_model::soracloud::SoraResourceLimitsV1) -> u32 {
    u32::from(resources.cpu_millis.get()).div_ceil(1_000).max(1)
}

fn portable_vm_memory_mib(resources: &iroha_data_model::soracloud::SoraResourceLimitsV1) -> u64 {
    resources.memory_bytes.get().div_ceil(1024 * 1024).max(128)
}

fn append_portable_vm_drive(
    command: &mut Command,
    profile: PortableVmGuestMachineProfile,
    drive_id: &str,
    file_path: &Path,
    format: &str,
    read_only: bool,
    discard_on_unmap: bool,
) -> eyre::Result<()> {
    append_portable_vm_drive_with_serial(
        command,
        profile,
        drive_id,
        file_path,
        format,
        read_only,
        discard_on_unmap,
        None,
    )
}

fn append_portable_vm_drive_with_serial(
    command: &mut Command,
    profile: PortableVmGuestMachineProfile,
    drive_id: &str,
    file_path: &Path,
    format: &str,
    read_only: bool,
    discard_on_unmap: bool,
    serial: Option<&str>,
) -> eyre::Result<()> {
    let file_path = qemu_option_path(file_path)?;
    let mut device = format!("{},drive={drive_id}", profile.block_device);
    if let Some(serial) = serial {
        device.push_str(",serial=");
        device.push_str(serial);
    }
    command
        .arg("-drive")
        .arg(format!(
            "if=none,id={drive_id},format={format},readonly={},discard={},file={}",
            if read_only { "on" } else { "off" },
            if discard_on_unmap { "unmap" } else { "ignore" },
            file_path,
        ))
        .arg("-device")
        .arg(device);
    Ok(())
}

fn append_portable_vm_vvfat_drive(
    command: &mut Command,
    profile: PortableVmGuestMachineProfile,
    seed_root: &Path,
) -> eyre::Result<()> {
    let seed_root = qemu_option_path(seed_root)?;
    command
        .arg("-blockdev")
        .arg(format!(
            "driver=vvfat,node-name=seed,dir={seed_root},label=cidata,read-only=on"
        ))
        .arg("-device")
        .arg(format!("{},drive=seed", profile.block_device));
    Ok(())
}

fn qemu_option_path(path: &Path) -> eyre::Result<String> {
    let path = path
        .to_str()
        .ok_or_else(|| eyre::eyre!("QEMU option path is not valid UTF-8: {}", path.display()))?;
    Ok(path.replace(',', ",,"))
}

#[cfg(target_os = "linux")]
fn build_inrou_bootstrap_seed(
    mke2fs: &Path,
    materialization_dir: &Path,
    plan: &SoracloudRuntimeServicePlan,
    cache_key: &HostedHttpWorkerCacheKey,
    guest_port: u16,
    network_attachment: &InrouTapNetworkAttachment,
    shared_filesystem_mounts: &[InrouSharedFilesystemMount],
    bootstrap_user_data_overlay: Option<&str>,
) -> eyre::Result<PathBuf> {
    let network_config = build_inrou_network_config(network_attachment);
    let user_data = build_inrou_user_data(
        plan,
        cache_key,
        guest_port,
        shared_filesystem_mounts,
        bootstrap_user_data_overlay,
        None,
        None,
    )?;
    build_inrou_bootstrap_seed_from_documents(
        mke2fs,
        materialization_dir,
        cache_key,
        &network_config,
        &user_data,
    )
}

#[allow(dead_code)]
fn build_inrou_bootstrap_seed_from_documents(
    mke2fs: &Path,
    materialization_dir: &Path,
    cache_key: &HostedHttpWorkerCacheKey,
    network_config: &str,
    user_data: &str,
) -> eyre::Result<PathBuf> {
    let seed_root = write_inrou_cloud_init_documents(
        materialization_dir,
        cache_key,
        network_config,
        user_data,
    )?;

    let seed_image_path = materialization_dir.join("inrou_cloud_init.ext4");
    create_populated_ext4_image(
        mke2fs,
        &seed_image_path,
        &seed_root,
        16 * 1024 * 1024,
        "cidata",
    )
    .wrap_err("build Inrou cloud-init ext4 image")?;
    Ok(seed_image_path)
}

#[cfg(target_os = "linux")]
fn json_string_literal(value: &str) -> String {
    norito::json::to_string(&norito::json!(value)).expect("valid json string")
}

#[cfg(target_os = "linux")]
fn write_inrou_firecracker_config(
    materialization_dir: &Path,
    kernel_image_path: &Path,
    initrd_image_path: Option<&Path>,
    root_disk_path: &Path,
    seed_image_path: &Path,
    network_attachment: &InrouTapNetworkAttachment,
    resources: iroha_data_model::soracloud::SoraResourceLimitsV1,
) -> eyre::Result<PathBuf> {
    let vcpu_count = u32::from(resources.cpu_millis.get()).div_ceil(1_000).max(1);
    let mem_size_mib = resources.memory_bytes.get().div_ceil(1024 * 1024).max(128);
    let mut drives = Vec::new();
    drives.push(format!(
        "{{\"drive_id\":\"rootfs\",\"path_on_host\":{},\"is_root_device\":true,\"is_read_only\":false}}",
        json_string_literal(&root_disk_path.display().to_string()),
    ));
    drives.push(format!(
        "{{\"drive_id\":\"seed\",\"path_on_host\":{},\"is_root_device\":false,\"is_read_only\":true}}",
        json_string_literal(&seed_image_path.display().to_string()),
    ));
    let initrd_fragment = initrd_image_path.map_or_else(String::new, |initrd| {
        format!(
            ",\"initrd_path\":{}",
            json_string_literal(&initrd.display().to_string())
        )
    });
    let config = format!(
        concat!(
            "{{",
            "\"boot-source\":{{\"kernel_image_path\":{},\"boot_args\":\"console=ttyS0 reboot=k panic=1 pci=off\"{}}},",
            "\"drives\":[{}],",
            "\"machine-config\":{{\"vcpu_count\":{},\"mem_size_mib\":{},\"smt\":false}},",
            "\"network-interfaces\":[{{\"iface_id\":\"eth0\",\"host_dev_name\":{},\"guest_mac\":{}}}]",
            "}}"
        ),
        json_string_literal(&kernel_image_path.display().to_string()),
        initrd_fragment,
        drives.join(","),
        vcpu_count,
        mem_size_mib,
        json_string_literal(&network_attachment.tap_name),
        json_string_literal(&network_attachment.guest_mac),
    );
    let config_path = materialization_dir.join("firecracker-config.json");
    write_bytes_atomic(&config_path, config.as_bytes())
        .wrap_err_with(|| format!("write {}", config_path.display()))?;
    Ok(config_path)
}

#[cfg(target_os = "linux")]
fn setup_inrou_tap_network(
    cache_key: &HostedHttpWorkerCacheKey,
    _materialization_dir: &Path,
    firewall_plan: InrouTapFirewallPlan,
) -> eyre::Result<InrouTapNetworkAttachment> {
    if !inrou_ip_forward_enabled()? {
        eyre::bail!(
            "Inrou microVM networking requires host IPv4 forwarding to be enabled (`/proc/sys/net/ipv4/ip_forward = 1`)"
        );
    }
    let ip_binary = resolve_executable_on_path("ip")
        .ok_or_else(|| eyre::eyre!("Inrou runtime requires `ip` on PATH"))?;
    let iptables_binary = resolve_executable_on_path("iptables")
        .ok_or_else(|| eyre::eyre!("Inrou runtime requires `iptables` on PATH"))?;
    let exportfs_binary = resolve_executable_on_path("exportfs");
    let mut attachment = derive_inrou_tap_network_attachment(
        cache_key,
        ip_binary,
        iptables_binary,
        exportfs_binary,
        firewall_plan,
    );
    let host_cidr = format!("{}/30", attachment.host_ip);
    let guest_cidr = format!("{}/32", attachment.guest_ip);

    let link_path = Path::new("/sys/class/net").join(&attachment.tap_name);
    if link_path.exists() {
        let _ = Command::new(&attachment.ip_binary)
            .args(["link", "del", "dev", attachment.tap_name.as_str()])
            .status();
    }

    run_host_command(
        &attachment.ip_binary,
        &[
            "tuntap",
            "add",
            "dev",
            attachment.tap_name.as_str(),
            "mode",
            "tap",
        ],
    )
    .wrap_err("create Inrou tap device")?;
    run_host_command(
        &attachment.ip_binary,
        &[
            "addr",
            "add",
            host_cidr.as_str(),
            "dev",
            attachment.tap_name.as_str(),
        ],
    )
    .wrap_err("assign Inrou tap host address")?;
    run_host_command(
        &attachment.ip_binary,
        &["link", "set", "dev", attachment.tap_name.as_str(), "up"],
    )
    .wrap_err("bring Inrou tap device up")?;
    if let Err(error) = install_inrou_tap_firewall_rules(&mut attachment, guest_cidr.as_str()) {
        attachment.cleanup();
        return Err(error);
    }

    Ok(attachment)
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn inrou_tap_firewall_plan(
    network_policy: &SoraNetworkPolicyV1,
) -> eyre::Result<InrouTapFirewallPlan> {
    match network_policy {
        SoraNetworkPolicyV1::Open => Ok(InrouTapFirewallPlan::Open),
        SoraNetworkPolicyV1::Isolated => Ok(InrouTapFirewallPlan::Isolated),
        SoraNetworkPolicyV1::Allowlist(allowed_hosts) => Ok(InrouTapFirewallPlan::Allowlist(
            resolve_inrou_allowlist_endpoints(allowed_hosts)?,
        )),
    }
}

#[cfg(target_os = "linux")]
fn install_inrou_tap_firewall_rules(
    attachment: &mut InrouTapNetworkAttachment,
    guest_cidr: &str,
) -> eyre::Result<()> {
    for rule in planned_inrou_tap_firewall_rules(
        attachment.tap_name.as_str(),
        guest_cidr,
        &attachment.firewall_plan,
    ) {
        install_inrou_iptables_rule(attachment, rule.args, rule.context)?;
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn install_inrou_iptables_rule(
    attachment: &mut InrouTapNetworkAttachment,
    args: Vec<String>,
    context: &'static str,
) -> eyre::Result<()> {
    run_host_command_strings(&attachment.iptables_binary, &args).wrap_err(context)?;
    attachment.installed_firewall_rules.push(args);
    Ok(())
}

#[allow(dead_code)]
fn run_host_command_strings(program: &Path, args: &[String]) -> eyre::Result<()> {
    let borrowed: Vec<&str> = args.iter().map(String::as_str).collect();
    run_host_command(program, &borrowed)
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn inrou_tap_delete_rule_args(args: &[String]) -> Vec<String> {
    let mut delete_args = args.to_vec();
    if let Some(index) = delete_args
        .iter()
        .position(|arg| arg == "-A" || arg == "-I")
    {
        delete_args[index] = "-D".to_owned();
        if delete_args
            .get(index + 2)
            .is_some_and(|value| value.chars().all(|ch| ch.is_ascii_digit()))
        {
            delete_args.remove(index + 2);
        }
    }
    delete_args
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn planned_inrou_tap_firewall_rules(
    tap_name: &str,
    guest_cidr: &str,
    firewall_plan: &InrouTapFirewallPlan,
) -> Vec<InrouTapFirewallRuleSpec> {
    let mut rules = Vec::new();
    rules.push(InrouTapFirewallRuleSpec {
        args: vec![
            "-I".to_owned(),
            "INPUT".to_owned(),
            "1".to_owned(),
            "-i".to_owned(),
            tap_name.to_owned(),
            "-p".to_owned(),
            "tcp".to_owned(),
            "--dport".to_owned(),
            "2049".to_owned(),
            "-j".to_owned(),
            "ACCEPT".to_owned(),
        ],
        context: "install Inrou shared-storage ingress rule",
    });
    if firewall_plan.installs_masquerade_rule() {
        rules.push(InrouTapFirewallRuleSpec {
            args: vec![
                "-t".to_owned(),
                "nat".to_owned(),
                "-I".to_owned(),
                "POSTROUTING".to_owned(),
                "1".to_owned(),
                "-s".to_owned(),
                guest_cidr.to_owned(),
                "!".to_owned(),
                "-o".to_owned(),
                tap_name.to_owned(),
                "-j".to_owned(),
                "MASQUERADE".to_owned(),
            ],
            context: "install Inrou egress masquerade rule",
        });
    }
    rules.push(InrouTapFirewallRuleSpec {
        args: vec![
            "-I".to_owned(),
            "INPUT".to_owned(),
            "1".to_owned(),
            "-i".to_owned(),
            tap_name.to_owned(),
            "-m".to_owned(),
            "conntrack".to_owned(),
            "--ctstate".to_owned(),
            "RELATED,ESTABLISHED".to_owned(),
            "-j".to_owned(),
            "ACCEPT".to_owned(),
        ],
        context: "install Inrou established host-input rule",
    });
    rules.push(InrouTapFirewallRuleSpec {
        args: vec![
            "-I".to_owned(),
            "INPUT".to_owned(),
            "3".to_owned(),
            "-i".to_owned(),
            tap_name.to_owned(),
            "-j".to_owned(),
            "DROP".to_owned(),
        ],
        context: "install Inrou host-input default-drop rule",
    });
    if firewall_plan.installs_return_rule() {
        rules.push(InrouTapFirewallRuleSpec {
            args: vec![
                "-I".to_owned(),
                "FORWARD".to_owned(),
                "1".to_owned(),
                "-o".to_owned(),
                tap_name.to_owned(),
                "-m".to_owned(),
                "conntrack".to_owned(),
                "--ctstate".to_owned(),
                "RELATED,ESTABLISHED".to_owned(),
                "-j".to_owned(),
                "ACCEPT".to_owned(),
            ],
            context: "install Inrou return-traffic rule",
        });
    }
    match firewall_plan {
        InrouTapFirewallPlan::Open => rules.push(InrouTapFirewallRuleSpec {
            args: vec![
                "-I".to_owned(),
                "FORWARD".to_owned(),
                "1".to_owned(),
                "-i".to_owned(),
                tap_name.to_owned(),
                "-j".to_owned(),
                "ACCEPT".to_owned(),
            ],
            context: "install Inrou forward-out rule",
        }),
        InrouTapFirewallPlan::Isolated => rules.push(InrouTapFirewallRuleSpec {
            args: vec![
                "-I".to_owned(),
                "FORWARD".to_owned(),
                "1".to_owned(),
                "-i".to_owned(),
                tap_name.to_owned(),
                "-j".to_owned(),
                "DROP".to_owned(),
            ],
            context: "install Inrou isolated forward-drop rule",
        }),
        InrouTapFirewallPlan::Allowlist(endpoints) => {
            rules.push(InrouTapFirewallRuleSpec {
                args: vec![
                    "-I".to_owned(),
                    "FORWARD".to_owned(),
                    "1".to_owned(),
                    "-i".to_owned(),
                    tap_name.to_owned(),
                    "-j".to_owned(),
                    "DROP".to_owned(),
                ],
                context: "install Inrou allowlist default-drop rule",
            });
            for endpoint in endpoints {
                rules.push(InrouTapFirewallRuleSpec {
                    args: vec![
                        "-I".to_owned(),
                        "FORWARD".to_owned(),
                        "1".to_owned(),
                        "-i".to_owned(),
                        tap_name.to_owned(),
                        "-p".to_owned(),
                        "tcp".to_owned(),
                        "-d".to_owned(),
                        endpoint.address.to_string(),
                        "--dport".to_owned(),
                        endpoint.port.to_string(),
                        "-j".to_owned(),
                        "ACCEPT".to_owned(),
                    ],
                    context: "install Inrou allowlist forward rule",
                });
            }
        }
    }
    rules
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn resolve_inrou_allowlist_endpoints(
    entries: &[iroha_data_model::soracloud::SoraNetworkAllowlistEntryV1],
) -> eyre::Result<Vec<InrouTapResolvedAllowlistEndpoint>> {
    let mut resolved = BTreeSet::new();
    for entry in entries {
        let host = entry.host.trim();
        let mut host_endpoints = BTreeSet::new();
        if let Ok(address) = host.parse::<IpAddr>() {
            if let IpAddr::V4(address) = address {
                for port in &entry.ports {
                    host_endpoints.insert(InrouTapResolvedAllowlistEndpoint {
                        host: host.to_owned(),
                        address,
                        port: *port,
                    });
                }
            }
        } else {
            for port in &entry.ports {
                let addresses = (host, *port).to_socket_addrs().wrap_err_with(|| {
                    format!("resolve allowlist host `{host}` on port `{port}`")
                })?;
                for address in addresses {
                    if let SocketAddr::V4(address) = address {
                        host_endpoints.insert(InrouTapResolvedAllowlistEndpoint {
                            host: host.to_owned(),
                            address: *address.ip(),
                            port: address.port(),
                        });
                    }
                }
            }
        }
        if host_endpoints.is_empty() {
            eyre::bail!(
                "Inrou hosted HTTP allowlist host `{host}` resolved to no IPv4 endpoints for declared ports {:?}",
                entry.ports
            );
        }
        resolved.extend(host_endpoints);
    }
    Ok(resolved.into_iter().collect())
}

#[cfg(target_os = "linux")]
fn derive_inrou_tap_network_attachment(
    cache_key: &HostedHttpWorkerCacheKey,
    ip_binary: PathBuf,
    iptables_binary: PathBuf,
    exportfs_binary: Option<PathBuf>,
    firewall_plan: InrouTapFirewallPlan,
) -> InrouTapNetworkAttachment {
    let fingerprint = Hash::new(
        format!(
            "{}:{}:{}:{}:{}",
            cache_key.service_name,
            cache_key.service_version,
            cache_key.process_generation,
            cache_key.replica_slot,
            cache_key.bundle_hash
        )
        .as_bytes(),
    );
    let bytes = fingerprint.as_ref();
    let tap_name = format!("ir{}", hex::encode(&bytes[..6]));
    let third_octet = bytes[6].max(1);
    let network_base = (bytes[7] & 0b1111_1100).clamp(4, 248);
    let host_ip = format!("172.31.{third_octet}.{}", network_base + 1);
    let guest_ip = format!("172.31.{third_octet}.{}", network_base + 2);
    let guest_mac = format!(
        "06:fc:{:02x}:{:02x}:{:02x}:{:02x}",
        bytes[8], bytes[9], bytes[10], bytes[11]
    );

    InrouTapNetworkAttachment {
        ip_binary,
        iptables_binary,
        exportfs_binary,
        tap_name: tap_name.chars().take(15).collect(),
        host_ip,
        guest_ip,
        guest_mac,
        firewall_plan,
        installed_firewall_rules: Vec::new(),
        installed_nfs_exports: Vec::new(),
    }
}

#[cfg(target_os = "linux")]
fn inrou_ip_forward_enabled() -> io::Result<bool> {
    Ok(fs::read_to_string("/proc/sys/net/ipv4/ip_forward")?.trim() == "1")
}

fn run_host_command(program: &Path, args: &[&str]) -> eyre::Result<()> {
    let output = Command::new(program)
        .args(args)
        .output()
        .wrap_err_with(|| format!("spawn {} {}", program.display(), args.join(" ")))?;
    if output.status.success() {
        return Ok(());
    }
    eyre::bail!(
        "{} {} failed with status {}{}{}",
        program.display(),
        args.join(" "),
        output.status,
        if output.stdout.is_empty() {
            String::new()
        } else {
            format!(" stdout={}", String::from_utf8_lossy(&output.stdout).trim())
        },
        if output.stderr.is_empty() {
            String::new()
        } else {
            format!(" stderr={}", String::from_utf8_lossy(&output.stderr).trim())
        }
    );
}

#[allow(dead_code)]
fn create_populated_ext4_image(
    mke2fs: &Path,
    image_path: &Path,
    source_dir: &Path,
    size_bytes: u64,
    label: &str,
) -> eyre::Result<()> {
    fs::create_dir_all(
        image_path
            .parent()
            .ok_or_else(|| eyre::eyre!("path must have parent: {}", image_path.display()))?,
    )?;
    let file = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(image_path)
        .wrap_err_with(|| format!("create {}", image_path.display()))?;
    file.set_len(size_bytes)
        .wrap_err_with(|| format!("resize {}", image_path.display()))?;
    run_host_command(
        mke2fs,
        &[
            "-q",
            "-t",
            "ext4",
            "-F",
            "-L",
            label,
            "-d",
            source_dir
                .to_str()
                .ok_or_else(|| eyre::eyre!("non-utf8 path"))?,
            image_path
                .to_str()
                .ok_or_else(|| eyre::eyre!("non-utf8 path"))?,
        ],
    )
}

#[cfg(target_os = "linux")]
fn build_inrou_network_config(network_attachment: &InrouTapNetworkAttachment) -> String {
    let nameservers = collect_host_nameservers();
    let nameserver_yaml = nameservers
        .iter()
        .map(|value| yaml_single_quote(value))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        concat!(
            "version: 2\n",
            "ethernets:\n",
            "  eth0:\n",
            "    dhcp4: false\n",
            "    addresses:\n",
            "      - {}/30\n",
            "    routes:\n",
            "      - to: 0.0.0.0/0\n",
            "        via: {}\n",
            "    nameservers:\n",
            "      addresses: [{}]\n"
        ),
        network_attachment.guest_ip, network_attachment.host_ip, nameserver_yaml
    )
}

fn build_inrou_portable_network_config() -> String {
    String::from(concat!(
        "version: 2\n",
        "ethernets:\n",
        "  inrou0:\n",
        "    match:\n",
        "      name: \"e*\"\n",
        "    dhcp4: true\n",
        "    dhcp6: false\n"
    ))
}

fn build_inrou_user_data(
    plan: &SoracloudRuntimeServicePlan,
    cache_key: &HostedHttpWorkerCacheKey,
    guest_port: u16,
    shared_filesystem_mounts: &[InrouSharedFilesystemMount],
    bootstrap_user_data_overlay: Option<&str>,
    allowlist_hosts_overlay: Option<&str>,
    portable_bundle: Option<PortableVmBundleBinding>,
) -> eyre::Result<String> {
    if let Some(bundle) = portable_bundle {
        if bundle.exact_bytes == 0 {
            eyre::bail!("PortableVm bundle exact byte length must be positive");
        }
        if bundle.exact_bytes > bundle.maximum_bytes {
            eyre::bail!(
                "PortableVm bundle exact byte length {} exceeds its {}-byte bound",
                bundle.exact_bytes,
                bundle.maximum_bytes
            );
        }
    }
    let mut prepare_script = String::from("#!/bin/sh\nset -eu\n");
    prepare_script.push_str(
        "if [ -w /dev/console ]; then exec >>/dev/console 2>&1; fi\n\
         echo 'Inrou prepare: starting'\n",
    );
    prepare_script
        .push_str("mkdir -p /var/lib/soracloud/service /var/lib/soracloud/materialization\n");
    prepare_script.push_str(
        "chown -R inrou:inrou /var/lib/soracloud/service /var/lib/soracloud/materialization 2>/dev/null || true\n",
    );
    if let Some(bundle) = portable_bundle {
        let relative_entrypoint =
            canonical_inrou_bundle_member_components(&cache_key.entrypoint)?.join("/");
        let guest_entrypoint = format!(
            "{}/{}",
            INROU_PORTABLE_BUNDLE_GUEST_ROOT, relative_entrypoint
        );
        append_shell_assignment(
            &mut prepare_script,
            "bundle_root",
            INROU_PORTABLE_BUNDLE_GUEST_ROOT,
        );
        append_shell_assignment(&mut prepare_script, "bundle_entrypoint", &guest_entrypoint);
        append_shell_assignment(
            &mut prepare_script,
            "bundle_entrypoint_relative",
            &relative_entrypoint,
        );
        append_shell_assignment(
            &mut prepare_script,
            "bundle_expected_hash",
            &bundle.expected_hash.to_string(),
        );
        append_shell_assignment(
            &mut prepare_script,
            "bundle_exact_bytes",
            &bundle.exact_bytes.to_string(),
        );
        append_shell_assignment(
            &mut prepare_script,
            "bundle_max_bytes",
            &bundle.maximum_bytes.to_string(),
        );
        let bundle_device = shell_single_quote(&format!(
            "/dev/disk/by-id/virtio-{INROU_PORTABLE_BUNDLE_DEVICE_SERIAL}"
        ));
        prepare_script.push_str(
            &include_str!("../resources/soracloud_inrou_portable_bundle_prepare.sh")
                .replace("@@BUNDLE_DEVICE@@", &bundle_device),
        );
    }
    if allowlist_hosts_overlay.is_some() {
        prepare_script.push_str(include_str!(
            "../resources/soracloud_inrou_allowlist_hosts.sh"
        ));
    }
    if !shared_filesystem_mounts.is_empty() {
        for mount in shared_filesystem_mounts {
            let mount_path = shell_single_quote(&mount.mount_path);
            prepare_script.push_str(
                &include_str!("../resources/soracloud_inrou_mount_prepare.sh")
                    .replace("@@MOUNT_PATH@@", &mount_path),
            );
            match &mount.kind {
                InrouSharedFilesystemMountKind::Nfs {
                    guest_mount_source,
                    mount_options,
                } => {
                    let nfs_mount = include_str!("../resources/soracloud_inrou_nfs_mount.sh")
                        .replace("@@MOUNT_OPTIONS@@", &shell_single_quote(mount_options))
                        .replace("@@MOUNT_SOURCE@@", &shell_single_quote(guest_mount_source))
                        .replace("@@MOUNT_PATH@@", &shell_single_quote(&mount.mount_path));
                    prepare_script.push_str(&nfs_mount);
                }
                InrouSharedFilesystemMountKind::BlockDevice {
                    device_serial,
                    filesystem_type,
                    mount_options,
                } => {
                    let block_mount =
                        include_str!("../resources/soracloud_inrou_portable_block_mount.sh")
                            .replace("@@MOUNT_PATH@@", &shell_single_quote(&mount.mount_path))
                            .replace(
                                "@@DEVICE_PATH@@",
                                &shell_single_quote(&format!(
                                    "/dev/disk/by-id/virtio-{device_serial}"
                                )),
                            )
                            .replace("@@FILESYSTEM_TYPE@@", &shell_single_quote(filesystem_type))
                            .replace("@@MOUNT_OPTIONS@@", &shell_single_quote(mount_options));
                    prepare_script.push_str(&block_mount);
                }
            }
            prepare_script.push_str(
                &include_str!("../resources/soracloud_inrou_mount_finish.sh")
                    .replace("@@MOUNT_PATH@@", &mount_path),
            );
        }
    }
    prepare_script.push_str("if command -v python3 >/dev/null 2>&1; then\n");
    prepare_script.push_str("  python3 - ");
    prepare_script.push_str(&shell_single_quote(&guest_port.to_string()));
    prepare_script.push_str(" <<'PY' || true\n");
    prepare_script.push_str(include_str!("../resources/soracloud_inrou_port_cleanup.py"));
    prepare_script.push_str("PY\n");
    prepare_script.push_str("fi\n");
    prepare_script.push_str("echo 'Inrou prepare: completed'\n");

    let mut launcher_script = String::from("#!/bin/sh\nset -eu\n");
    launcher_script.push_str(
        "if [ -w /dev/console ]; then exec >>/dev/console 2>&1; fi\n\
         echo 'Inrou launcher: starting'\n",
    );
    launcher_script
        .push_str("mkdir -p /var/lib/soracloud/service /var/lib/soracloud/materialization\n");
    for (key, value) in &cache_key.effective_env {
        launcher_script.push_str("export ");
        append_shell_assignment(&mut launcher_script, key, value);
    }
    append_shell_assignment(&mut launcher_script, "export PORT", &guest_port.to_string());
    let launcher_entrypoint = match portable_bundle {
        Some(_) => format!(
            "{}/{}",
            INROU_PORTABLE_BUNDLE_GUEST_ROOT,
            canonical_inrou_bundle_member_components(&cache_key.entrypoint)?.join("/")
        ),
        None => cache_key.entrypoint.clone(),
    };
    launcher_script.push_str("exec ");
    launcher_script.push_str(&shell_single_quote(&launcher_entrypoint));
    for arg in &cache_key.args {
        launcher_script.push(' ');
        launcher_script.push_str(&shell_single_quote(arg));
    }
    launcher_script.push('\n');

    let service_unit = include_str!("../resources/soracloud_inrou_app.service");

    let mut user_data = String::from(include_str!(
        "../resources/soracloud_inrou_cloud_config_header.yaml"
    ));
    for key in plan
        .inrou
        .as_ref()
        .map(|inrou| inrou.ssh_authorized_keys.as_slice())
        .unwrap_or(&[])
    {
        user_data.push_str("      - ");
        user_data.push_str(&yaml_single_quote(key));
        user_data.push('\n');
    }
    user_data.push_str("write_files:\n");
    user_data.push_str("  - path: /usr/local/bin/inrou-prepare.sh\n");
    user_data.push_str("    owner: root:root\n");
    user_data.push_str("    permissions: '0755'\n");
    user_data.push_str("    content: |\n");
    user_data.push_str(&yaml_block_literal(&prepare_script, 6));
    user_data.push_str("  - path: /usr/local/bin/inrou-launch.sh\n");
    user_data.push_str("    owner: root:root\n");
    user_data.push_str("    permissions: '0755'\n");
    user_data.push_str("    content: |\n");
    user_data.push_str(&yaml_block_literal(&launcher_script, 6));
    user_data.push_str("  - path: /etc/systemd/system/inrou-app.service\n");
    user_data.push_str("    owner: root:root\n");
    user_data.push_str("    permissions: '0644'\n");
    user_data.push_str("    content: |\n");
    user_data.push_str(&yaml_block_literal(service_unit, 6));
    if let Some(hosts_overlay) = allowlist_hosts_overlay {
        user_data.push_str("  - path: /etc/soracloud/allowlist-hosts\n");
        user_data.push_str("    owner: root:root\n");
        user_data.push_str("    permissions: '0644'\n");
        user_data.push_str("    content: |\n");
        user_data.push_str(&yaml_block_literal(hosts_overlay, 6));
    }
    user_data.push_str(include_str!(
        "../resources/soracloud_inrou_cloud_config_footer.yaml"
    ));
    if let Some(overlay) = bootstrap_user_data_overlay {
        user_data.push('\n');
        user_data.push_str(overlay);
        if !overlay.ends_with('\n') {
            user_data.push('\n');
        }
    }
    Ok(user_data)
}

fn yaml_block_literal(contents: &str, indent: usize) -> String {
    let padding = " ".repeat(indent);
    let mut output = String::new();
    for line in contents.lines() {
        output.push_str(&padding);
        output.push_str(line);
        output.push('\n');
    }
    output
}

fn yaml_single_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

fn shell_single_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\"'\"'"))
}

fn append_shell_assignment(output: &mut String, name: &str, value: &str) {
    output.push_str(name);
    output.push('=');
    output.push_str(&shell_single_quote(value));
    output.push('\n');
}

#[cfg(target_os = "linux")]
fn collect_host_nameservers() -> Vec<String> {
    let mut nameservers = fs::read_to_string("/etc/resolv.conf")
        .ok()
        .map(|contents| {
            contents
                .lines()
                .filter_map(|line| {
                    let line = line.trim();
                    if let Some(value) = line.strip_prefix("nameserver ") {
                        let value = value.trim();
                        if value.is_empty() {
                            None
                        } else {
                            Some(value.to_owned())
                        }
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    if nameservers.is_empty() {
        nameservers.push("1.1.1.1".to_owned());
        nameservers.push("8.8.8.8".to_owned());
    }
    nameservers.truncate(3);
    nameservers
}

fn sanitize_env_var_component(value: &str) -> String {
    let mut sanitized = String::with_capacity(value.len());
    for ch in value.chars() {
        if ch.is_ascii_alphanumeric() {
            sanitized.push(ch.to_ascii_uppercase());
        } else {
            sanitized.push('_');
        }
    }
    if sanitized.is_empty() {
        "VOLUME".to_owned()
    } else {
        sanitized
    }
}

fn ensure_native_bundle_extracted(
    bundle_cache_path: &Path,
    bundle_hash: Hash,
    bundle_root: &Path,
    entrypoint: &str,
    limits: BundleArchiveLimits,
) -> eyre::Result<()> {
    let parent = bundle_root
        .parent()
        .ok_or_else(|| eyre::eyre!("Inrou bundle root must have a parent"))?;
    let root_name = bundle_root
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| eyre::eyre!("Inrou bundle root must use valid UTF-8"))?;
    ensure_existing_directory_is_not_symlink(parent, "Inrou bundle materialization parent")?;
    recover_interrupted_inrou_bundle_swap(parent, root_name, bundle_root)?;

    let (mut archive, archive_fingerprint) = open_verified_cached_soracloud_artifact(
        bundle_cache_path,
        bundle_hash,
        limits.max_compressed_bytes,
    )
    .map_err(|error| {
        eyre::eyre!(
            "verify native Inrou bundle {}: {}",
            bundle_cache_path.display(),
            error.message
        )
    })?;
    let (staging_root, staging_identity) =
        create_unique_inrou_materialization_directory(parent, root_name, "stage")
            .wrap_err("create private Inrou bundle staging root")?;

    let transaction_result = (|| -> eyre::Result<()> {
        let summary = visit_gzip_ustar(&mut archive, limits, |entry, payload| {
            materialize_inrou_bundle_entry(&staging_root, entry, payload)
        })
        .map_err(|error| {
            eyre::eyre!(
                "validate native Inrou bundle archive {}: {error}",
                bundle_cache_path.display()
            )
        })?;
        if summary.file_count() == 0 {
            eyre::bail!("native Inrou bundle archive must contain at least one regular file");
        }
        validate_opened_soracloud_artifact_after_read(
            &archive,
            bundle_cache_path,
            &archive_fingerprint,
            summary.compressed_bytes(),
        )
        .map_err(|error| {
            eyre::eyre!(
                "revalidate native Inrou bundle {} after archive decode: {}",
                bundle_cache_path.display(),
                error.message
            )
        })?;
        ensure_inrou_entrypoint_present(&staging_root, entrypoint)
            .wrap_err("validate staged native Inrou entrypoint")?;
        sync_directory_if_supported(&staging_root)?;
        install_staged_inrou_bundle(
            &staging_root,
            staging_identity,
            bundle_root,
            parent,
            root_name,
        )
    })();

    if transaction_result.is_err() {
        match fs::symlink_metadata(&staging_root) {
            Ok(_) => remove_owned_inrou_materialization_directory(&staging_root, staging_identity)
                .wrap_err("clean failed Inrou bundle staging root")?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(error).wrap_err_with(|| format!("inspect {}", staging_root.display()));
            }
        }
    }
    transaction_result
}

fn inrou_bundle_archive_limits(
    config: &iroha_config::parameters::actual::SoracloudRuntimeInrou,
    bundle_cache_max_bytes: u64,
) -> BundleArchiveLimits {
    BundleArchiveLimits {
        max_compressed_bytes: config
            .bundle_archive_max_compressed_bytes
            .get()
            .min(bundle_cache_max_bytes),
        max_decoded_bytes: config.bundle_archive_max_decoded_bytes.get(),
        max_entries: config.bundle_archive_max_entries.get(),
        max_file_bytes: config.bundle_archive_max_file_bytes.get(),
        max_total_file_bytes: config.bundle_archive_max_total_file_bytes.get(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct InrouMaterializationDirectoryIdentity {
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
}

impl InrouMaterializationDirectoryIdentity {
    fn inspect(path: &Path) -> io::Result<Self> {
        let metadata = fs::symlink_metadata(path)?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "Inrou materialization transaction path {} is not a real directory",
                    path.display()
                ),
            ));
        }
        Ok(Self {
            #[cfg(unix)]
            device: metadata.dev(),
            #[cfg(unix)]
            inode: metadata.ino(),
        })
    }
}

fn random_inrou_materialization_path(
    parent: &Path,
    root_name: &str,
    role: &str,
) -> io::Result<PathBuf> {
    for _ in 0..128 {
        let mut suffix = [0_u8; 16];
        OsRng.try_fill_bytes(&mut suffix).map_err(|error| {
            io::Error::other(format!(
                "Inrou materialization transaction OS RNG failed: {error}"
            ))
        })?;
        let candidate = parent.join(format!(".{root_name}.inrou-{role}-{}", hex::encode(suffix)));
        match fs::symlink_metadata(&candidate) {
            Ok(_) => continue,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(candidate),
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "failed to allocate a unique Inrou materialization transaction path",
    ))
}

fn create_unique_inrou_materialization_directory(
    parent: &Path,
    root_name: &str,
    role: &str,
) -> io::Result<(PathBuf, InrouMaterializationDirectoryIdentity)> {
    for _ in 0..128 {
        let candidate = random_inrou_materialization_path(parent, root_name, role)?;
        match fs::create_dir(&candidate) {
            Ok(()) => {
                let setup_result = (|| -> io::Result<InrouMaterializationDirectoryIdentity> {
                    #[cfg(unix)]
                    fs::set_permissions(&candidate, fs::Permissions::from_mode(0o700))?;
                    let identity = InrouMaterializationDirectoryIdentity::inspect(&candidate)?;
                    sync_directory_if_supported(parent)
                        .map_err(|error| io::Error::other(error.to_string()))?;
                    Ok(identity)
                })();
                match setup_result {
                    Ok(identity) => return Ok((candidate, identity)),
                    Err(error) => {
                        if InrouMaterializationDirectoryIdentity::inspect(&candidate).is_ok() {
                            let _ = fs::remove_dir_all(&candidate);
                            let _ = sync_directory_if_supported(parent);
                        }
                        return Err(error);
                    }
                }
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "failed to create a unique Inrou materialization transaction directory",
    ))
}

fn recover_interrupted_inrou_bundle_swap(
    parent: &Path,
    root_name: &str,
    bundle_root: &Path,
) -> eyre::Result<()> {
    let backup_prefix = format!(".{root_name}.inrou-backup-");
    let mut backup = None;
    for entry in
        fs::read_dir(parent).wrap_err_with(|| format!("read directory {}", parent.display()))?
    {
        let entry = entry.wrap_err_with(|| format!("read entry under {}", parent.display()))?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !name.starts_with(&backup_prefix) {
            continue;
        }
        if backup.is_some() {
            eyre::bail!(
                "multiple interrupted Inrou bundle recovery backups exist under {}; operator recovery is required",
                parent.display()
            );
        }
        let path = entry.path();
        let identity = InrouMaterializationDirectoryIdentity::inspect(&path)
            .wrap_err("inspect interrupted Inrou bundle recovery backup")?;
        backup = Some((path, identity));
    }
    let Some((backup_path, backup_identity)) = backup else {
        return Ok(());
    };
    match fs::symlink_metadata(bundle_root) {
        Ok(_) => {
            InrouMaterializationDirectoryIdentity::inspect(bundle_root)
                .wrap_err("inspect live Inrou bundle beside interrupted recovery backup")?;
            eyre::bail!(
                "Inrou bundle has both a live root and an interrupted recovery backup {}; operator recovery is required",
                backup_path.display()
            );
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(error).wrap_err_with(|| format!("inspect {}", bundle_root.display()));
        }
    }
    fs::rename(&backup_path, bundle_root).wrap_err_with(|| {
        format!(
            "restore interrupted Inrou bundle recovery backup {}",
            backup_path.display()
        )
    })?;
    if InrouMaterializationDirectoryIdentity::inspect(bundle_root)? != backup_identity {
        eyre::bail!("restored interrupted Inrou bundle changed identity during rename");
    }
    sync_directory_if_supported(parent)
}

fn materialize_inrou_bundle_entry(
    staging_root: &Path,
    entry: &BundleArchiveEntry,
    payload: &mut dyn io::Read,
) -> io::Result<()> {
    let (leaf, parents) = entry
        .path_components()
        .split_last()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "empty archive path"))?;
    let mut parent = staging_root.to_path_buf();
    for component in parents {
        parent.push(component);
        create_or_validate_inrou_staging_directory(&parent)?;
    }
    let target = parent.join(leaf);

    match entry.kind() {
        BundleArchiveEntryKind::Directory => {
            create_or_validate_inrou_staging_directory(&target)?;
            #[cfg(unix)]
            fs::set_permissions(&target, fs::Permissions::from_mode(entry.mode()))?;
            sync_directory_if_supported(&target)
                .map_err(|error| io::Error::other(error.to_string()))?;
        }
        BundleArchiveEntryKind::File => {
            let mut options = fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt as _;

                options.mode(entry.mode());
            }
            let mut file = options.open(&target)?;
            let observed = io::copy(payload, &mut file)?;
            if observed != entry.size() {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    format!(
                        "archive file {} declared {} bytes but yielded {observed}",
                        entry.path(),
                        entry.size()
                    ),
                ));
            }
            file.flush()?;
            #[cfg(unix)]
            file.set_permissions(fs::Permissions::from_mode(entry.mode()))?;
            file.sync_all()?;
        }
    }
    sync_directory_if_supported(&parent).map_err(|error| io::Error::other(error.to_string()))
}

fn create_or_validate_inrou_staging_directory(path: &Path) -> io::Result<()> {
    match fs::create_dir(path) {
        Ok(()) => {
            #[cfg(unix)]
            fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
            let parent = path.parent().ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Inrou staging directory must have a parent",
                )
            })?;
            sync_directory_if_supported(parent)
                .map_err(|error| io::Error::other(error.to_string()))?;
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            InrouMaterializationDirectoryIdentity::inspect(path)?;
        }
        Err(error) => return Err(error),
    }
    Ok(())
}

fn install_staged_inrou_bundle(
    staging_root: &Path,
    staging_identity: InrouMaterializationDirectoryIdentity,
    bundle_root: &Path,
    parent: &Path,
    root_name: &str,
) -> eyre::Result<()> {
    let existing_identity = match fs::symlink_metadata(bundle_root) {
        Ok(_) => Some(
            InrouMaterializationDirectoryIdentity::inspect(bundle_root)
                .wrap_err("inspect existing Inrou bundle root")?,
        ),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => {
            return Err(error).wrap_err_with(|| format!("inspect {}", bundle_root.display()));
        }
    };

    let mut backup = None;
    if let Some(existing_identity) = existing_identity {
        let backup_path = random_inrou_materialization_path(parent, root_name, "backup")
            .wrap_err("allocate Inrou bundle recovery backup path")?;
        fs::rename(bundle_root, &backup_path).wrap_err_with(|| {
            format!(
                "move existing Inrou bundle {} to recovery backup {}",
                bundle_root.display(),
                backup_path.display()
            )
        })?;
        if InrouMaterializationDirectoryIdentity::inspect(&backup_path)? != existing_identity {
            eyre::bail!("Inrou bundle recovery backup changed identity during rename");
        }
        sync_directory_if_supported(parent)?;
        backup = Some((backup_path, existing_identity));
    }

    if let Err(install_error) = fs::rename(staging_root, bundle_root) {
        if let Some((backup_path, backup_identity)) = backup.as_ref() {
            let restored = fs::rename(backup_path, bundle_root);
            return match restored {
                Ok(()) => {
                    if InrouMaterializationDirectoryIdentity::inspect(bundle_root)?
                        != *backup_identity
                    {
                        eyre::bail!(
                            "restored Inrou bundle root changed identity after installation failure"
                        );
                    }
                    sync_directory_if_supported(parent)?;
                    Err(install_error).wrap_err("install staged Inrou bundle")
                }
                Err(restore_error) => Err(eyre::eyre!(
                    "failed to install staged Inrou bundle ({install_error}) and failed to restore its recovery backup ({restore_error})"
                )),
            };
        }
        return Err(install_error).wrap_err("install staged Inrou bundle");
    }
    if InrouMaterializationDirectoryIdentity::inspect(bundle_root)? != staging_identity {
        eyre::bail!("installed Inrou bundle root changed identity during rename");
    }
    sync_directory_if_supported(parent)?;

    if let Some((backup_path, backup_identity)) = backup {
        remove_owned_inrou_materialization_directory(&backup_path, backup_identity)
            .wrap_err("remove committed Inrou bundle recovery backup")?;
        sync_directory_if_supported(parent)?;
    }
    Ok(())
}

fn remove_owned_inrou_materialization_directory(
    path: &Path,
    expected_identity: InrouMaterializationDirectoryIdentity,
) -> eyre::Result<()> {
    let actual_identity = InrouMaterializationDirectoryIdentity::inspect(path)
        .wrap_err_with(|| format!("inspect owned Inrou transaction path {}", path.display()))?;
    if actual_identity != expected_identity {
        eyre::bail!(
            "owned Inrou transaction path {} changed identity before cleanup",
            path.display()
        );
    }
    fs::remove_dir_all(path)
        .wrap_err_with(|| format!("remove owned Inrou transaction path {}", path.display()))
}

fn ensure_inrou_entrypoint_present(bundle_root: &Path, entrypoint: &str) -> eyre::Result<()> {
    let entrypoint_path = resolve_inrou_bundle_member_path(bundle_root, entrypoint)?;
    #[cfg(unix)]
    {
        let metadata = fs::symlink_metadata(&entrypoint_path)
            .wrap_err_with(|| format!("stat {}", entrypoint_path.display()))?;
        if !metadata.is_file() {
            eyre::bail!(
                "Inrou entrypoint `{}` must resolve to a regular file under {}",
                entrypoint,
                bundle_root.display(),
            );
        }
        if metadata.permissions().mode() & 0o111 == 0 {
            eyre::bail!(
                "Inrou entrypoint `{}` is not executable inside {}",
                entrypoint,
                bundle_root.display(),
            );
        }
    }
    Ok(())
}

fn resolve_executable_on_path(program: &str) -> Option<PathBuf> {
    if program.contains(std::path::MAIN_SEPARATOR) {
        let candidate = PathBuf::from(program);
        return candidate.exists().then_some(candidate);
    }
    let mut search_roots = std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
        .unwrap_or_default();
    search_roots.extend(known_host_executable_directories());
    search_roots.sort();
    search_roots.dedup();

    for directory in search_roots {
        for candidate_name in executable_candidate_names(program) {
            let candidate = directory.join(candidate_name);
            if is_resolved_executable(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

fn resolve_executable_candidates(programs: &[&str]) -> Option<PathBuf> {
    programs
        .iter()
        .find_map(|program| resolve_executable_on_path(program))
}

fn executable_candidate_names(program: &str) -> Vec<String> {
    #[cfg(windows)]
    {
        let path = Path::new(program);
        let has_extension = path.extension().is_some();
        let mut names = vec![program.to_owned()];
        if !has_extension {
            let pathext =
                std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_owned());
            for extension in pathext.split(';').filter(|value| !value.is_empty()) {
                names.push(format!("{program}{extension}"));
            }
        }
        names
    }
    #[cfg(not(windows))]
    {
        vec![program.to_owned()]
    }
}

fn known_host_executable_directories() -> Vec<PathBuf> {
    let mut directories = Vec::new();

    #[cfg(not(windows))]
    {
        directories.push(PathBuf::from("/opt/homebrew/bin"));
        directories.push(PathBuf::from("/usr/local/bin"));
    }

    #[cfg(windows)]
    {
        for env_var in ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(root) = std::env::var_os(env_var) {
                directories.push(PathBuf::from(root).join("qemu"));
                directories.push(PathBuf::from(root).join("QEMU"));
            }
        }
        directories.push(PathBuf::from(r"C:\Program Files\qemu"));
        directories.push(PathBuf::from(r"C:\Program Files\QEMU"));
        directories.push(PathBuf::from(r"C:\Program Files (x86)\qemu"));
        directories.push(PathBuf::from(r"C:\Program Files (x86)\QEMU"));
        directories.push(PathBuf::from(r"C:\msys64\ucrt64\bin"));
        directories.push(PathBuf::from(r"C:\msys64\mingw64\bin"));
    }

    if let Some(android_sdk_root) = std::env::var_os("ANDROID_SDK_ROOT") {
        directories.push(PathBuf::from(android_sdk_root.clone()).join("emulator/bin64"));
        directories.push(PathBuf::from(android_sdk_root).join("emulator"));
    }
    if let Some(home) = std::env::var_os("HOME") {
        let home = PathBuf::from(home);
        directories.push(home.join("Library/Android/sdk/emulator"));
        directories.push(home.join("Library/Android/sdk/emulator/bin64"));
    }
    directories
}

#[allow(dead_code)]
fn known_host_executable_paths(program: &str) -> Vec<PathBuf> {
    known_host_executable_directories()
        .into_iter()
        .flat_map(|directory| {
            executable_candidate_names(program)
                .into_iter()
                .map(move |candidate| directory.join(candidate))
        })
        .collect()
}

fn is_resolved_executable(candidate: &Path) -> bool {
    if !candidate.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        return fs::metadata(candidate)
            .ok()
            .is_some_and(|metadata| metadata.permissions().mode() & 0o111 != 0);
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn probe_hosted_http_health(
    listen_base_url: &str,
    healthcheck_path: Option<&str>,
) -> eyre::Result<()> {
    let Some(path) = healthcheck_path else {
        return Ok(());
    };
    let request_path = if path.starts_with('/') {
        path.to_owned()
    } else {
        format!("/{path}")
    };
    let url = format!("{listen_base_url}{request_path}");
    let response = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .wrap_err("build hosted-HTTP healthcheck client")?
        .get(&url)
        .send()
        .wrap_err_with(|| format!("probe hosted-HTTP healthcheck {url}"))?;
    if !response.status().is_success() {
        eyre::bail!(
            "hosted-HTTP healthcheck {url} returned {}",
            response.status()
        );
    }
    Ok(())
}

#[cfg(test)]
fn fetch_hosted_http_text(listen_base_url: &str, path: &str) -> eyre::Result<String> {
    let request_path = if path.starts_with('/') {
        path.to_owned()
    } else {
        format!("/{path}")
    };
    let url = format!("{listen_base_url}{request_path}");
    let response = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .wrap_err("build hosted-HTTP client")?
        .get(&url)
        .send()
        .wrap_err_with(|| format!("fetch hosted-HTTP response {url}"))?;
    if !response.status().is_success() {
        eyre::bail!("hosted-HTTP request {url} returned {}", response.status());
    }
    response
        .text()
        .wrap_err_with(|| format!("read hosted-HTTP response body {url}"))
}

fn remote_hydration_nonce(
    manifest_cid_hex: &str,
    provider_id: &[u8; 32],
    expected_hash: Hash,
) -> String {
    let manifest_prefix = manifest_cid_hex
        .chars()
        .take(16)
        .collect::<String>()
        .to_ascii_lowercase();
    let provider_prefix = hex::encode(provider_id).chars().take(8).collect::<String>();
    let hash_prefix = expected_hash
        .to_string()
        .chars()
        .take(8)
        .collect::<String>()
        .to_ascii_lowercase();
    format!("sc-{manifest_prefix}-{provider_prefix}-{hash_prefix}")
}

fn parse_canonical_remote_hex_32(raw: &str, label: &str) -> eyre::Result<[u8; 32]> {
    let bytes = hex::decode(raw).wrap_err_with(|| format!("decode {label}"))?;
    let digest = <[u8; 32]>::try_from(bytes.as_slice())
        .map_err(|_| eyre::eyre!("{label} must decode to exactly 32 bytes"))?;
    if hex::encode(digest) != raw {
        eyre::bail!("{label} must use exact canonical lowercase hexadecimal");
    }
    Ok(digest)
}

fn validate_remote_manifest_response(
    source: &RemoteHydrationSource,
    response: StorageManifestResponseDto,
    maximum_payload_bytes: u64,
) -> eyre::Result<VerifiedRemoteManifest> {
    if maximum_payload_bytes == 0 {
        eyre::bail!("remote Soracloud hydration payload limit must be positive");
    }
    if response.manifest_id_hex != source.manifest_cid_hex {
        eyre::bail!(
            "remote manifest identifier does not match the committed replication-order CID"
        );
    }
    let requested_cid = hex::decode(&source.manifest_cid_hex)
        .wrap_err("decode committed replication-order manifest CID")?;
    if hex::encode(&requested_cid) != source.manifest_cid_hex {
        eyre::bail!("committed replication-order manifest CID is not canonical lowercase hex");
    }
    let expected_manifest_digest =
        parse_canonical_remote_hex_32(&source.manifest_digest_hex, "committed manifest digest")?;
    let response_manifest_digest =
        parse_canonical_remote_hex_32(&response.manifest_digest_hex, "remote manifest digest")?;
    if response_manifest_digest != expected_manifest_digest {
        eyre::bail!("remote manifest digest does not match committed ledger state");
    }
    let payload_digest =
        parse_canonical_remote_hex_32(&response.payload_digest_hex, "remote payload digest")?;
    let manifest = sorafs_manifest::decode_manifest_v1_base64_canonical(&response.manifest_b64)
        .wrap_err("decode exact canonical remote manifest payload")?;
    sorafs_manifest::validate_manifest(
        &manifest,
        &sorafs_manifest::PinPolicyConstraints::default(),
    )
    .wrap_err("validate remote manifest")?;
    if manifest.root_cid != requested_cid {
        eyre::bail!("decoded remote manifest root CID does not match committed ledger state");
    }
    let decoded_manifest_digest = manifest
        .digest()
        .wrap_err("digest decoded canonical remote manifest")?;
    if decoded_manifest_digest.as_bytes() != &expected_manifest_digest {
        eyre::bail!("decoded remote manifest digest does not match committed ledger state");
    }
    if manifest.content_length == 0
        || manifest.content_length != response.content_length
        || manifest.content_length > maximum_payload_bytes
    {
        eyre::bail!(
            "remote manifest content length is zero, inconsistent, or exceeds the configured hydration limit"
        );
    }
    let chunk_count = usize::try_from(response.chunk_count)
        .wrap_err("convert remote manifest chunk count to usize")?;
    if chunk_count == 0 || chunk_count > sorafs_car::CAR_PLAN_MAX_CHUNKS {
        eyre::bail!("remote manifest chunk count is outside the supported range");
    }
    let chunker_handle = format!(
        "{}.{}@{}",
        manifest.chunking.namespace, manifest.chunking.name, manifest.chunking.semver
    );
    if response.chunk_profile_handle != chunker_handle
        || source.chunker_handle.as_deref() != Some(chunker_handle.as_str())
    {
        eyre::bail!(
            "remote manifest chunk profile does not match the canonical manifest and replication order"
        );
    }
    Ok(VerifiedRemoteManifest {
        manifest,
        manifest_id_hex: response.manifest_id_hex,
        manifest_digest: expected_manifest_digest,
        payload_digest,
        chunk_count,
        chunker_handle,
    })
}

fn required_plan_usize(plan: &norito::json::native::Map, field: &str) -> eyre::Result<usize> {
    let value = plan
        .get(field)
        .and_then(norito::json::Value::as_u64)
        .ok_or_else(|| eyre::eyre!("remote plan response missing `{field}`"))?;
    usize::try_from(value).wrap_err_with(|| format!("convert remote plan `{field}` to usize"))
}

fn required_plan_bool(plan: &norito::json::native::Map, field: &str) -> eyre::Result<bool> {
    plan.get(field)
        .and_then(norito::json::Value::as_bool)
        .ok_or_else(|| eyre::eyre!("remote plan response missing `{field}`"))
}

fn parse_remote_hydration_file(
    value: &norito::json::Value,
    index: usize,
) -> eyre::Result<RemoteHydrationFile> {
    let file = value
        .as_object()
        .ok_or_else(|| eyre::eyre!("remote plan file {index} is not an object"))?;
    let path_values = file
        .get("path")
        .and_then(norito::json::Value::as_array)
        .ok_or_else(|| eyre::eyre!("remote plan file {index} missing `path`"))?;
    let mut path = Vec::new();
    path.try_reserve_exact(path_values.len())
        .wrap_err_with(|| format!("reserve remote plan file {index} path"))?;
    for (component_index, component) in path_values.iter().enumerate() {
        let component = component.as_str().ok_or_else(|| {
            eyre::eyre!("remote plan file {index} path component {component_index} is not a string")
        })?;
        path.push(component.to_owned());
    }
    let offset = file
        .get("offset")
        .and_then(norito::json::Value::as_u64)
        .ok_or_else(|| eyre::eyre!("remote plan file {index} missing `offset`"))?;
    let size = file
        .get("size")
        .and_then(norito::json::Value::as_u64)
        .ok_or_else(|| eyre::eyre!("remote plan file {index} missing `size`"))?;
    let first_chunk = file
        .get("first_chunk")
        .and_then(norito::json::Value::as_u64)
        .ok_or_else(|| eyre::eyre!("remote plan file {index} missing `first_chunk`"))?;
    let chunk_count = file
        .get("chunk_count")
        .and_then(norito::json::Value::as_u64)
        .ok_or_else(|| eyre::eyre!("remote plan file {index} missing `chunk_count`"))?;
    Ok(RemoteHydrationFile {
        path,
        offset,
        size,
        first_chunk: usize::try_from(first_chunk)
            .wrap_err_with(|| format!("convert remote plan file {index} first chunk"))?,
        chunk_count: usize::try_from(chunk_count)
            .wrap_err_with(|| format!("convert remote plan file {index} chunk count"))?,
    })
}

fn parse_remote_hydration_plan_page(
    expected_manifest_id_hex: &str,
    body: &[u8],
    maximum_files: usize,
) -> eyre::Result<RemoteHydrationPlanPage> {
    let value: norito::json::Value =
        norito::json::from_slice(body).wrap_err("decode remote plan response as JSON")?;
    let manifest_id_hex = value
        .get("manifest_id_hex")
        .and_then(norito::json::Value::as_str)
        .ok_or_else(|| eyre::eyre!("remote plan response missing `manifest_id_hex`"))?
        .to_owned();
    if manifest_id_hex != expected_manifest_id_hex {
        eyre::bail!("remote plan manifest identifier does not match the requested manifest");
    }
    let plan = value
        .get("plan")
        .and_then(norito::json::Value::as_object)
        .ok_or_else(|| eyre::eyre!("remote plan response missing `plan` object"))?;
    let chunker_handle = plan
        .get("chunk_profile_handle")
        .and_then(norito::json::Value::as_str)
        .ok_or_else(|| eyre::eyre!("remote plan response missing `chunk_profile_handle`"))?
        .to_owned();
    let content_length = plan
        .get("content_length")
        .and_then(norito::json::Value::as_u64)
        .ok_or_else(|| eyre::eyre!("remote plan response missing `content_length`"))?;
    let payload_digest = parse_canonical_remote_hex_32(
        plan.get("payload_digest_blake3")
            .and_then(norito::json::Value::as_str)
            .ok_or_else(|| eyre::eyre!("remote plan response missing `payload_digest_blake3`"))?,
        "remote plan payload digest",
    )?;
    let chunk_count = required_plan_usize(plan, "chunk_count")?;
    let returned_chunk_count = required_plan_usize(plan, "returned_chunk_count")?;
    let chunk_digest_count = required_plan_usize(plan, "chunk_digest_count")?;
    let returned_chunk_digest_count = required_plan_usize(plan, "returned_chunk_digest_count")?;
    let file_count = required_plan_usize(plan, "file_count")?;
    let returned_file_count = required_plan_usize(plan, "returned_file_count")?;
    let offset = required_plan_usize(plan, "offset")?;
    let limit = required_plan_usize(plan, "limit")?;
    let truncated_chunks = required_plan_bool(plan, "truncated_chunks")?;
    let truncated_chunk_digests = required_plan_bool(plan, "truncated_chunk_digests")?;
    let truncated_files = required_plan_bool(plan, "truncated_files")?;
    if limit == 0
        || limit > SORACLOUD_REMOTE_HYDRATION_PAGE_LIMIT
        || chunk_count == 0
        || chunk_count > sorafs_car::CAR_PLAN_MAX_CHUNKS
        || chunk_digest_count != chunk_count
        || file_count == 0
        || file_count > maximum_files
        || offset > chunk_count.max(file_count)
    {
        eyre::bail!("remote plan page geometry is outside the supported range");
    }
    let chunks_value = plan
        .get("chunks")
        .and_then(norito::json::Value::as_array)
        .ok_or_else(|| eyre::eyre!("remote plan response missing `chunks` array"))?;
    let chunk_digests = plan
        .get("chunk_digests_blake3")
        .and_then(norito::json::Value::as_array)
        .ok_or_else(|| eyre::eyre!("remote plan response missing `chunk_digests_blake3` array"))?;
    let files_value = plan
        .get("files")
        .and_then(norito::json::Value::as_array)
        .ok_or_else(|| eyre::eyre!("remote plan response missing `files` array"))?;
    if chunks_value.len() != returned_chunk_count
        || chunk_digests.len() != returned_chunk_digest_count
        || chunk_digests.len() != chunks_value.len()
        || files_value.len() != returned_file_count
        || chunks_value.len() > limit
        || files_value.len() > limit
    {
        eyre::bail!("remote plan returned counts do not match page arrays");
    }

    let expected_returned_chunks = chunk_count
        .saturating_sub(offset.min(chunk_count))
        .min(limit);
    let expected_returned_files = file_count.saturating_sub(offset.min(file_count)).min(limit);
    let expected_truncated_chunks =
        offset.min(chunk_count).saturating_add(returned_chunk_count) < chunk_count;
    let expected_truncated_files =
        offset.min(file_count).saturating_add(returned_file_count) < file_count;
    if returned_chunk_count != expected_returned_chunks
        || returned_chunk_digest_count != expected_returned_chunks
        || returned_file_count != expected_returned_files
        || truncated_chunks != expected_truncated_chunks
        || truncated_chunk_digests != truncated_chunks
        || truncated_files != expected_truncated_files
    {
        eyre::bail!("remote plan pagination flags or counts are inconsistent");
    }

    let mut chunks = Vec::new();
    chunks
        .try_reserve_exact(chunks_value.len())
        .wrap_err("reserve remote plan chunk page")?;
    for (index, chunk) in chunks_value.iter().enumerate() {
        let chunk = chunk
            .as_object()
            .ok_or_else(|| eyre::eyre!("remote plan chunk {index} is not an object"))?;
        let chunk_index = chunk
            .get("chunk_index")
            .and_then(norito::json::Value::as_u64)
            .ok_or_else(|| eyre::eyre!("remote plan chunk {index} missing `chunk_index`"))?;
        let chunk_index = usize::try_from(chunk_index)
            .wrap_err_with(|| format!("convert remote plan chunk {index} index"))?;
        let expected_index = offset
            .checked_add(index)
            .ok_or_else(|| eyre::eyre!("remote plan chunk index overflow"))?;
        if chunk_index != expected_index {
            eyre::bail!("remote plan chunk page is not contiguous at index {expected_index}");
        }
        let offset = chunk
            .get("offset")
            .and_then(norito::json::Value::as_u64)
            .ok_or_else(|| eyre::eyre!("remote plan chunk {index} missing `offset`"))?;
        let length = chunk
            .get("length")
            .and_then(norito::json::Value::as_u64)
            .ok_or_else(|| eyre::eyre!("remote plan chunk {index} missing `length`"))?;
        let digest_hex = chunk
            .get("digest_blake3")
            .and_then(norito::json::Value::as_str)
            .ok_or_else(|| eyre::eyre!("remote plan chunk {index} missing `digest_blake3`"))?;
        let digest = parse_canonical_remote_hex_32(
            digest_hex,
            &format!("remote plan chunk {index} digest"),
        )?;
        let listed_digest = chunk_digests[index]
            .as_str()
            .ok_or_else(|| eyre::eyre!("remote plan chunk digest {index} is not a string"))?;
        if parse_canonical_remote_hex_32(
            listed_digest,
            &format!("remote plan listed chunk {index} digest"),
        )? != digest
        {
            eyre::bail!("remote plan chunk digest arrays disagree at index {chunk_index}");
        }
        let length = u32::try_from(length)
            .wrap_err_with(|| format!("convert remote plan chunk {index} length to u32"))?;
        if length == 0 || u64::from(length) > SORACLOUD_REMOTE_CHUNK_MAX_RESPONSE_BYTES {
            eyre::bail!("remote plan chunk {chunk_index} length is outside the supported range");
        }
        chunks.push(RemoteHydrationChunk {
            index: chunk_index,
            offset,
            length,
            digest,
        });
    }

    let mut files = Vec::new();
    files
        .try_reserve_exact(files_value.len())
        .wrap_err("reserve remote plan file page")?;
    for (index, file) in files_value.iter().enumerate() {
        files.push(parse_remote_hydration_file(
            file,
            offset
                .checked_add(index)
                .ok_or_else(|| eyre::eyre!("remote plan file index overflow"))?,
        )?);
    }

    Ok(RemoteHydrationPlanPage {
        chunker_handle,
        content_length,
        payload_digest,
        chunk_count,
        file_count,
        offset,
        limit,
        truncated_chunks,
        truncated_files,
        chunks,
        files,
    })
}

fn fetch_remote_hydration_plan_pages(
    client: &reqwest::blocking::Client,
    base_url: &reqwest::Url,
    manifest: &VerifiedRemoteManifest,
    maximum_files: u32,
) -> eyre::Result<RemoteHydrationPlan> {
    let maximum_files =
        usize::try_from(maximum_files).wrap_err("convert Soracloud remote file limit")?;
    let descriptor =
        sorafs_manifest::chunker_registry::lookup(manifest.manifest.chunking.profile_id)
            .ok_or_else(|| eyre::eyre!("remote manifest names an unregistered chunk profile"))?;
    let minimum_chunk_bytes = u64::try_from(descriptor.profile.min_size)
        .wrap_err("convert registered minimum chunk size")?;
    let maximum_chunks_for_payload = manifest
        .manifest
        .content_length
        .div_ceil(minimum_chunk_bytes.max(1));
    if u64::try_from(manifest.chunk_count).unwrap_or(u64::MAX) > maximum_chunks_for_payload {
        eyre::bail!("remote manifest chunk count exceeds registered chunk-profile geometry");
    }

    let mut offset = 0_usize;
    let mut chunks = Vec::new();
    let mut files = Vec::new();
    let mut expected_counts: Option<(usize, usize)> = None;
    loop {
        let mut url = base_url
            .join(&format!(
                "v1/sorafs/storage/plan/{}",
                manifest.manifest_id_hex
            ))
            .wrap_err("build remote Soracloud hydration plan URL")?;
        url.query_pairs_mut()
            .append_pair("limit", &SORACLOUD_REMOTE_HYDRATION_PAGE_LIMIT.to_string())
            .append_pair("offset", &offset.to_string());
        let response = client
            .get(url.clone())
            .send()
            .wrap_err_with(|| format!("fetch remote Soracloud hydration plan page {offset}"))?;
        if !response.status().is_success() {
            eyre::bail!(
                "remote Soracloud hydration plan page {offset} returned {}",
                response.status()
            );
        }
        let body = read_soracloud_http_response_bounded(
            response,
            SORACLOUD_REMOTE_HYDRATION_PLAN_MAX_RESPONSE_BYTES,
            "remote Soracloud hydration plan",
        )
        .wrap_err_with(|| format!("read remote Soracloud hydration plan page {offset}"))?;
        let page =
            parse_remote_hydration_plan_page(&manifest.manifest_id_hex, &body, maximum_files)?;
        if page.offset != offset
            || page.limit != SORACLOUD_REMOTE_HYDRATION_PAGE_LIMIT
            || page.chunker_handle != manifest.chunker_handle
            || page.content_length != manifest.manifest.content_length
            || page.payload_digest != manifest.payload_digest
            || page.chunk_count != manifest.chunk_count
        {
            eyre::bail!("remote Soracloud hydration plan page does not match its manifest");
        }
        match expected_counts {
            Some(counts) if counts != (page.chunk_count, page.file_count) => {
                eyre::bail!("remote Soracloud hydration plan counts changed between pages");
            }
            None => {
                expected_counts = Some((page.chunk_count, page.file_count));
                chunks
                    .try_reserve_exact(page.chunk_count)
                    .wrap_err("reserve complete remote Soracloud chunk plan")?;
                files
                    .try_reserve_exact(page.file_count)
                    .wrap_err("reserve complete remote Soracloud file plan")?;
            }
            Some(_) => {}
        }
        chunks.extend(page.chunks);
        files.extend(page.files);
        if !page.truncated_chunks && !page.truncated_files {
            break;
        }
        offset = offset
            .checked_add(SORACLOUD_REMOTE_HYDRATION_PAGE_LIMIT)
            .ok_or_else(|| eyre::eyre!("remote Soracloud hydration page offset overflow"))?;
        let Some((chunk_count, file_count)) = expected_counts else {
            eyre::bail!("remote Soracloud hydration plan did not establish counts");
        };
        if offset >= chunk_count.max(file_count) && (page.truncated_chunks || page.truncated_files)
        {
            eyre::bail!("remote Soracloud hydration plan pagination made no progress");
        }
    }

    let Some((chunk_count, file_count)) = expected_counts else {
        eyre::bail!("remote Soracloud hydration plan returned no pages");
    };
    if chunks.len() != chunk_count || files.len() != file_count {
        eyre::bail!("remote Soracloud hydration plan was incomplete");
    }
    let plan = RemoteHydrationPlan {
        manifest_id_hex: manifest.manifest_id_hex.clone(),
        chunker_handle: manifest.chunker_handle.clone(),
        content_length: manifest.manifest.content_length,
        payload_digest: manifest.payload_digest,
        chunks,
        files,
    };
    let car_plan = remote_hydration_car_plan(&plan, manifest)?;
    if compute_chunk_plan_digest_sha3(&car_plan.chunks) != manifest.manifest.chunk_digest_sha3_256 {
        eyre::bail!("remote Soracloud chunk plan does not match the canonical manifest");
    }
    Ok(plan)
}

fn remote_hydration_car_plan(
    plan: &RemoteHydrationPlan,
    manifest: &VerifiedRemoteManifest,
) -> eyre::Result<CarBuildPlan> {
    let descriptor =
        sorafs_manifest::chunker_registry::lookup(manifest.manifest.chunking.profile_id)
            .ok_or_else(|| eyre::eyre!("remote manifest names an unregistered chunk profile"))?;
    for (expected_index, chunk) in plan.chunks.iter().enumerate() {
        if chunk.index != expected_index {
            eyre::bail!(
                "complete remote Soracloud chunk plan is not contiguous at index {expected_index}"
            );
        }
    }
    let chunks = plan
        .chunks
        .iter()
        .map(|chunk| CarChunk {
            offset: chunk.offset,
            length: chunk.length,
            digest: chunk.digest,
            taikai_segment_hint: None,
        })
        .collect();
    let files = plan
        .files
        .iter()
        .map(|file| FilePlan {
            path: file.path.clone(),
            first_chunk: file.first_chunk,
            chunk_count: file.chunk_count,
            size: file.size,
        })
        .collect();
    let car_plan = CarBuildPlan {
        chunk_profile: descriptor.profile,
        payload_digest: blake3::Hash::from(plan.payload_digest),
        content_length: plan.content_length,
        chunks,
        files,
    };
    car_plan
        .validate()
        .wrap_err("validate complete remote Soracloud CAR plan")?;
    validate_remote_hydration_file_plan(plan, &car_plan)?;
    Ok(car_plan)
}

fn verify_remote_hydration_payload(
    payload: &[u8],
    plan: &RemoteHydrationPlan,
    manifest: &VerifiedRemoteManifest,
) -> eyre::Result<()> {
    if u64::try_from(payload.len()).ok() != Some(plan.content_length)
        || blake3::hash(payload).as_bytes() != &plan.payload_digest
    {
        eyre::bail!("remote Soracloud payload does not match the authenticated plan");
    }
    let car_plan = remote_hydration_car_plan(plan, manifest)?;
    let writer = CarWriter::with_expected_roots(
        &car_plan,
        payload,
        vec![manifest.manifest.root_cid.clone()],
    )
    .wrap_err("bind remote Soracloud payload to its canonical CAR plan")?;
    let stats = writer
        .write_to(io::sink())
        .wrap_err("verify remote Soracloud payload CAR commitments")?;
    if stats.dag_codec != manifest.manifest.dag_codec.0
        || stats.car_archive_digest.as_bytes() != &manifest.manifest.car_digest
        || stats.car_size != manifest.manifest.car_size
        || compute_por_root(payload, &car_plan)
            .wrap_err("derive remote Soracloud payload PoR root")?
            != manifest.manifest.por_root
    {
        eyre::bail!("remote Soracloud payload does not match canonical CAR manifest fields");
    }
    Ok(())
}

fn parse_sorafs_manifest_digest_hex(raw: &str) -> eyre::Result<[u8; 32]> {
    let bytes = hex::decode(raw).wrap_err("decode SoraFS manifest digest hex")?;
    let digest = <[u8; 32]>::try_from(bytes.as_slice()).map_err(|_| {
        eyre::eyre!(
            "SoraFS manifest digest hex must decode to 32 bytes, got {}",
            bytes.len()
        )
    })?;
    if hex::encode(digest) != raw {
        eyre::bail!("SoraFS manifest digest must use exact canonical lowercase hexadecimal");
    }
    Ok(digest)
}

fn parse_canonical_sorafs_content_cid(raw: &str) -> eyre::Result<Vec<u8>> {
    const MAX_CONTENT_CID_TEXT_BYTES: usize = 512;

    if raw.is_empty() || raw.len() > MAX_CONTENT_CID_TEXT_BYTES {
        eyre::bail!(
            "SoraFS content CID must contain between 1 and {MAX_CONTENT_CID_TEXT_BYTES} bytes"
        );
    }
    let cid = decode_content_cid(raw)
        .ok_or_else(|| eyre::eyre!("decode published Inrou guest-image SoraFS content CID"))?;
    if encode_content_cid(&cid) != raw {
        eyre::bail!("SoraFS content CID must use exact canonical lowercase multibase base32");
    }
    Ok(cid)
}

fn canonical_inrou_bundle_member_components(declared_path: &str) -> eyre::Result<Vec<String>> {
    const MAX_COMPONENTS: usize = 64;
    const MAX_PATH_BYTES: usize = 256;

    if declared_path.len() > MAX_PATH_BYTES {
        eyre::bail!(
            "Inrou bundle member `{declared_path}` exceeds the {MAX_PATH_BYTES}-byte portable path bound"
        );
    }
    let relative = declared_path
        .strip_prefix('/')
        .filter(|relative| !relative.is_empty())
        .ok_or_else(|| {
            eyre::eyre!(
                "Inrou bundle member `{declared_path}` must be a nonempty canonical absolute path"
            )
        })?;
    let components = relative
        .split('/')
        .map(ToOwned::to_owned)
        .collect::<Vec<_>>();
    if components.is_empty() || components.len() > MAX_COMPONENTS {
        eyre::bail!("Inrou bundle member `{declared_path}` exceeds the portable component bound");
    }
    if components
        .iter()
        .any(|component| !is_portable_inrou_member_component(component) || component.len() > 255)
    {
        eyre::bail!("Inrou bundle member `{declared_path}` contains a nonportable path component");
    }
    if format!("/{}", components.join("/")) != declared_path {
        eyre::bail!("Inrou bundle member `{declared_path}` is not in canonical path form");
    }
    Ok(components)
}

fn canonical_published_inrou_member_components(declared_path: &str) -> eyre::Result<Vec<String>> {
    const MAX_COMPONENTS: usize = 64;
    const MAX_COMPONENT_BYTES: usize = 255;
    const MAX_RELATIVE_PATH_BYTES: usize = 4 * 1024;

    let relative = declared_path
        .strip_prefix("/inrou/")
        .filter(|relative| !relative.is_empty())
        .ok_or_else(|| {
            eyre::eyre!(
                "published Inrou guest-image member `{declared_path}` must live under `/inrou/`"
            )
        })?;
    if relative.len() > MAX_RELATIVE_PATH_BYTES {
        eyre::bail!(
            "published Inrou guest-image member `{declared_path}` exceeds the portable path bound"
        );
    }
    let components = relative
        .split('/')
        .map(ToOwned::to_owned)
        .collect::<Vec<_>>();
    if components.is_empty() || components.len() > MAX_COMPONENTS {
        eyre::bail!(
            "published Inrou guest-image member `{declared_path}` exceeds the portable component bound"
        );
    }
    for component in &components {
        if !is_portable_inrou_member_component(component) || component.len() > MAX_COMPONENT_BYTES {
            eyre::bail!(
                "published Inrou guest-image member `{declared_path}` contains a nonportable path component"
            );
        }
    }
    if format!("/inrou/{}", components.join("/")) != declared_path {
        eyre::bail!(
            "published Inrou guest-image member `{declared_path}` is not in canonical path form"
        );
    }
    Ok(components)
}

fn is_portable_inrou_member_component(component: &str) -> bool {
    if !component.is_ascii()
        || component.is_empty()
        || component == "."
        || component == ".."
        || component
            .bytes()
            .any(|byte| !byte.is_ascii_alphanumeric() && !matches!(byte, b'.' | b'_' | b'-'))
        || component.ends_with('.')
    {
        return false;
    }
    let Some(basename) = component.split('.').next() else {
        return false;
    };
    if ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$", "CLOCK$"]
        .iter()
        .any(|reserved| basename.eq_ignore_ascii_case(reserved))
    {
        return false;
    }
    if let (Some(prefix), Some(suffix)) = (basename.get(..3), basename.get(3..)) {
        let reserved_prefix =
            prefix.eq_ignore_ascii_case("COM") || prefix.eq_ignore_ascii_case("LPT");
        if reserved_prefix && suffix.len() == 1 && matches!(suffix.as_bytes()[0], b'1'..=b'9') {
            return false;
        }
    }
    true
}

fn validate_published_inrou_guest_image_files(
    plan: &SoracloudRuntimeInrouPlan,
    files: &[SorafsHydratedFileLayout],
) -> eyre::Result<()> {
    let mut expected = BTreeSet::new();
    let mut portable_collision_keys = BTreeSet::new();
    for declared_path in [
        Some(plan.kernel_image_path.as_str()),
        Some(plan.rootfs_image_path.as_str()),
        plan.initrd_image_path.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        let components = canonical_published_inrou_member_components(declared_path)?;
        if !portable_collision_keys.insert(
            components
                .iter()
                .map(|component| component.to_ascii_lowercase())
                .collect::<Vec<_>>(),
        ) {
            eyre::bail!(
                "published Inrou guest-image manifest contains path members that collide on portable filesystems"
            );
        }
        if !expected.insert(components) {
            eyre::bail!(
                "published Inrou guest-image manifest repeats required member `{declared_path}`"
            );
        }
    }

    let actual = files
        .iter()
        .map(|file| file.path.clone())
        .collect::<BTreeSet<_>>();
    if actual.len() != files.len() || actual != expected {
        eyre::bail!(
            "published Inrou guest-image artifact must contain exactly the selected image kernel, rootfs, and optional initrd members"
        );
    }
    Ok(())
}

fn validate_remote_hydration_file_plan(
    plan: &RemoteHydrationPlan,
    car_plan: &CarBuildPlan,
) -> eyre::Result<()> {
    if plan.files.len() != car_plan.files.len() {
        eyre::bail!("remote Soracloud file plan length does not match canonical CAR layout");
    }
    let mut expected_offset = 0_u64;
    for (index, (remote, canonical)) in plan.files.iter().zip(&car_plan.files).enumerate() {
        if remote.path != canonical.path
            || remote.size != canonical.size
            || remote.first_chunk != canonical.first_chunk
            || remote.chunk_count != canonical.chunk_count
        {
            eyre::bail!(
                "remote Soracloud file {index} does not match the reconstructed canonical CAR plan"
            );
        }
        if remote.offset != expected_offset {
            eyre::bail!(
                "remote Soracloud file {index} offset {} does not match canonical CAR layout offset {expected_offset}",
                remote.offset
            );
        }
        expected_offset = expected_offset
            .checked_add(canonical.size)
            .ok_or_else(|| eyre::eyre!("remote Soracloud canonical file offset overflow"))?;
    }
    if expected_offset != car_plan.content_length {
        eyre::bail!(
            "remote Soracloud file plan length does not cover the canonical CAR payload exactly"
        );
    }
    Ok(())
}

fn canonical_remote_hydration_file_layouts(
    plan: &RemoteHydrationPlan,
    car_plan: &CarBuildPlan,
) -> eyre::Result<Vec<SorafsHydratedFileLayout>> {
    validate_remote_hydration_file_plan(plan, car_plan)?;
    let mut offset = 0_u64;
    car_plan
        .files
        .iter()
        .map(|file| {
            let layout = SorafsHydratedFileLayout {
                path: file.path.clone(),
                offset,
                size: file.size,
            };
            offset = offset
                .checked_add(file.size)
                .ok_or_else(|| eyre::eyre!("remote Soracloud canonical file offset overflow"))?;
            Ok(layout)
        })
        .collect()
}

fn materialize_sorafs_payload_files(
    payload: &[u8],
    files: &[SorafsHydratedFileLayout],
    target_root: &Path,
    maximum_files: u32,
    maximum_file_bytes: u64,
    maximum_total_bytes: u64,
) -> eyre::Result<()> {
    if files.is_empty() {
        eyre::bail!("published SoraFS directory artifact did not declare any files");
    }
    let maximum_files =
        usize::try_from(maximum_files).wrap_err("convert SoraFS materialization file limit")?;
    if files.len() > maximum_files {
        eyre::bail!(
            "published SoraFS directory artifact declares {} files, above the configured limit of {maximum_files}",
            files.len()
        );
    }
    if u64::try_from(payload.len()).unwrap_or(u64::MAX) > maximum_total_bytes {
        eyre::bail!(
            "published SoraFS directory artifact exceeds the configured materialization byte limit"
        );
    }

    let mut planned = Vec::new();
    planned
        .try_reserve_exact(files.len())
        .wrap_err("reserve SoraFS materialization plan")?;
    let mut targets = BTreeSet::new();
    for file in files {
        if file.size > maximum_file_bytes {
            eyre::bail!(
                "published SoraFS file `{}` exceeds the configured per-file byte limit",
                file.path.join("/")
            );
        }
        let start = usize::try_from(file.offset).wrap_err_with(|| {
            format!(
                "convert published SoraFS file `{}` offset to usize",
                file.path.join("/")
            )
        })?;
        let size = usize::try_from(file.size).wrap_err_with(|| {
            format!(
                "convert published SoraFS file `{}` size to usize",
                file.path.join("/")
            )
        })?;
        let end = start.checked_add(size).ok_or_else(|| {
            eyre::eyre!(
                "published SoraFS file `{}` range overflows host usize",
                file.path.join("/")
            )
        })?;
        if end > payload.len() {
            eyre::bail!(
                "published SoraFS file `{}` range {}..{} exceeds payload length {}",
                file.path.join("/"),
                start,
                end,
                payload.len()
            );
        }
        let target = sorafs_hydrated_file_target(target_root, &file.path)?;
        if !targets.insert(target.clone()) {
            eyre::bail!(
                "published SoraFS directory artifact repeats file path `{}`",
                file.path.join("/")
            );
        }
        planned.push(SorafsMaterializationFile { target, start, end });
    }
    planned.sort_by(|left, right| {
        left.start
            .cmp(&right.start)
            .then_with(|| left.end.cmp(&right.end))
            .then_with(|| left.target.cmp(&right.target))
    });
    let mut payload_cursor = 0_usize;
    for file in &planned {
        if file.start != payload_cursor {
            eyre::bail!(
                "published SoraFS directory artifact file ranges are not an exact contiguous payload partition"
            );
        }
        payload_cursor = file.end;
    }
    if payload_cursor != payload.len() {
        eyre::bail!(
            "published SoraFS directory artifact file ranges do not cover the complete payload"
        );
    }
    for target in &targets {
        let mut parent = target.parent();
        while let Some(candidate) = parent {
            if candidate == target_root {
                break;
            }
            if targets.contains(candidate) {
                eyre::bail!(
                    "published SoraFS directory artifact uses a file as another file's parent"
                );
            }
            parent = candidate.parent();
        }
    }

    materialize_sorafs_directory_transaction(payload, &planned, target_root, maximum_total_bytes)
}

#[derive(Debug)]
struct SorafsMaterializationFile {
    target: PathBuf,
    start: usize,
    end: usize,
}

fn materialize_sorafs_directory_transaction(
    payload: &[u8],
    planned: &[SorafsMaterializationFile],
    target_root: &Path,
    maximum_existing_bytes: u64,
) -> eyre::Result<()> {
    let parent = target_root
        .parent()
        .ok_or_else(|| eyre::eyre!("SoraFS materialization root must have a parent"))?;
    let root_name = target_root
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| eyre::eyre!("SoraFS materialization root must use valid UTF-8"))?;
    ensure_existing_directory_is_not_symlink(parent, "SoraFS materialization parent")?;

    let payload_digest_hex = hex::encode(blake3::hash(payload).as_bytes());
    let transaction_suffix = &payload_digest_hex[..16];
    let staging_root = parent.join(format!(".{root_name}.sorafs-stage-{transaction_suffix}"));
    let backup_root = parent.join(format!(".{root_name}.sorafs-backup-{transaction_suffix}"));

    recover_sorafs_materialization_swap(
        payload,
        planned,
        target_root,
        &staging_root,
        &backup_root,
        parent,
    )?;

    fs::create_dir(&staging_root)
        .wrap_err_with(|| format!("create SoraFS staging root {}", staging_root.display()))?;
    let transaction_result = (|| -> eyre::Result<()> {
        if target_root.exists() {
            ensure_existing_directory_is_not_symlink(
                target_root,
                "existing SoraFS materialization root",
            )?;
            let maximum_entries = planned.len().saturating_mul(8).max(1_024);
            let mut copied_entries = 0_usize;
            let mut copied_bytes = 0_u64;
            copy_sorafs_materialization_tree(
                target_root,
                &staging_root,
                maximum_entries,
                maximum_existing_bytes,
                &mut copied_entries,
                &mut copied_bytes,
            )?;
        }

        for file in planned {
            let relative = file.target.strip_prefix(target_root).map_err(|_| {
                eyre::eyre!("SoraFS materialization target escaped its declared root")
            })?;
            let staged_target = staging_root.join(relative);
            if let Some(parent) = staged_target.parent() {
                fs::create_dir_all(parent)
                    .wrap_err_with(|| format!("create {}", parent.display()))?;
            }
            write_bytes_atomic(&staged_target, &payload[file.start..file.end])
                .wrap_err_with(|| format!("stage {}", staged_target.display()))?;
            fs::File::open(&staged_target)
                .and_then(|file| file.sync_all())
                .wrap_err_with(|| format!("sync {}", staged_target.display()))?;
        }
        sync_directory_if_supported(&staging_root)?;

        if target_root.exists() {
            fs::rename(target_root, &backup_root).wrap_err_with(|| {
                format!(
                    "move existing SoraFS materialization {} to recovery backup {}",
                    target_root.display(),
                    backup_root.display()
                )
            })?;
            sync_directory_if_supported(parent)?;
            if let Err(error) = fs::rename(&staging_root, target_root) {
                let restore_result = fs::rename(&backup_root, target_root);
                return match restore_result {
                    Ok(()) => Err(error).wrap_err_with(|| {
                        format!(
                            "install staged SoraFS materialization {}",
                            target_root.display()
                        )
                    }),
                    Err(restore_error) => Err(eyre::eyre!(
                        "failed to install staged SoraFS materialization ({error}) and failed to restore its backup ({restore_error})"
                    )),
                };
            }
            sync_directory_if_supported(parent)?;
            fs::remove_dir_all(&backup_root).wrap_err_with(|| {
                format!(
                    "remove committed SoraFS materialization backup {}",
                    backup_root.display()
                )
            })?;
        } else {
            fs::rename(&staging_root, target_root).wrap_err_with(|| {
                format!(
                    "install staged SoraFS materialization {}",
                    target_root.display()
                )
            })?;
        }
        sync_directory_if_supported(parent)?;
        Ok(())
    })();

    if transaction_result.is_err() && staging_root.exists() {
        remove_owned_materialization_directory(&staging_root)?;
    }
    transaction_result
}

fn recover_sorafs_materialization_swap(
    payload: &[u8],
    planned: &[SorafsMaterializationFile],
    target_root: &Path,
    staging_root: &Path,
    backup_root: &Path,
    parent: &Path,
) -> eyre::Result<()> {
    if backup_root.exists() {
        ensure_existing_directory_is_not_symlink(
            backup_root,
            "SoraFS materialization recovery backup",
        )?;
        if target_root.exists() {
            ensure_existing_directory_is_not_symlink(
                target_root,
                "recovered SoraFS materialization root",
            )?;
            if !sorafs_materialization_matches(payload, planned, target_root)? {
                eyre::bail!(
                    "SoraFS materialization has both a recovery backup and an unverified live root"
                );
            }
            remove_owned_materialization_directory(backup_root)?;
        } else {
            fs::rename(backup_root, target_root).wrap_err_with(|| {
                format!(
                    "restore interrupted SoraFS materialization backup {}",
                    backup_root.display()
                )
            })?;
        }
        sync_directory_if_supported(parent)?;
    }
    if staging_root.exists() {
        remove_owned_materialization_directory(staging_root)?;
        sync_directory_if_supported(parent)?;
    }
    Ok(())
}

fn sorafs_materialization_matches(
    payload: &[u8],
    planned: &[SorafsMaterializationFile],
    target_root: &Path,
) -> eyre::Result<bool> {
    for file in planned {
        let relative = file
            .target
            .strip_prefix(target_root)
            .map_err(|_| eyre::eyre!("SoraFS recovery target escaped its declared root"))?;
        let target = target_root.join(relative);
        let metadata = match fs::symlink_metadata(&target) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => {
                return Err(error).wrap_err_with(|| format!("inspect {}", target.display()));
            }
        };
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Ok(false);
        }
        let bytes = fs::read(&target).wrap_err_with(|| format!("read {}", target.display()))?;
        if bytes.as_slice() != &payload[file.start..file.end] {
            return Ok(false);
        }
    }
    Ok(true)
}

fn copy_sorafs_materialization_tree(
    source: &Path,
    destination: &Path,
    maximum_entries: usize,
    maximum_bytes: u64,
    copied_entries: &mut usize,
    copied_bytes: &mut u64,
) -> eyre::Result<()> {
    for entry in
        fs::read_dir(source).wrap_err_with(|| format!("read directory {}", source.display()))?
    {
        let entry = entry.wrap_err_with(|| format!("read entry under {}", source.display()))?;
        *copied_entries = copied_entries
            .checked_add(1)
            .ok_or_else(|| eyre::eyre!("existing SoraFS materialization entry count overflow"))?;
        if *copied_entries > maximum_entries {
            eyre::bail!(
                "existing SoraFS materialization exceeds the bounded entry count of {maximum_entries}"
            );
        }
        let source_path = entry.path();
        let destination_path = destination.join(entry.file_name());
        let metadata = fs::symlink_metadata(&source_path)
            .wrap_err_with(|| format!("inspect {}", source_path.display()))?;
        if metadata.file_type().is_symlink() {
            eyre::bail!(
                "existing SoraFS materialization contains forbidden symlink {}",
                source_path.display()
            );
        }
        if metadata.is_dir() {
            fs::create_dir(&destination_path)
                .wrap_err_with(|| format!("create {}", destination_path.display()))?;
            copy_sorafs_materialization_tree(
                &source_path,
                &destination_path,
                maximum_entries,
                maximum_bytes,
                copied_entries,
                copied_bytes,
            )?;
        } else if metadata.is_file() {
            *copied_bytes = copied_bytes.checked_add(metadata.len()).ok_or_else(|| {
                eyre::eyre!("existing SoraFS materialization byte count overflow")
            })?;
            if *copied_bytes > maximum_bytes {
                eyre::bail!(
                    "existing SoraFS materialization exceeds the bounded byte count of {maximum_bytes}"
                );
            }
            fs::copy(&source_path, &destination_path).wrap_err_with(|| {
                format!(
                    "copy existing SoraFS materialization {} to {}",
                    source_path.display(),
                    destination_path.display()
                )
            })?;
            fs::File::open(&destination_path)
                .and_then(|file| file.sync_all())
                .wrap_err_with(|| format!("sync {}", destination_path.display()))?;
        } else {
            eyre::bail!(
                "existing SoraFS materialization contains unsupported filesystem entry {}",
                source_path.display()
            );
        }
    }
    sync_directory_if_supported(destination)?;
    Ok(())
}

fn ensure_existing_directory_is_not_symlink(path: &Path, label: &str) -> eyre::Result<()> {
    let metadata = fs::symlink_metadata(path).wrap_err_with(|| format!("inspect {label}"))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        eyre::bail!("{label} must be an existing directory and must not be a symlink");
    }
    Ok(())
}

fn remove_owned_materialization_directory(path: &Path) -> eyre::Result<()> {
    let metadata = fs::symlink_metadata(path)
        .wrap_err_with(|| format!("inspect owned SoraFS transaction path {}", path.display()))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        eyre::bail!(
            "owned SoraFS transaction path {} is not a real directory",
            path.display()
        );
    }
    fs::remove_dir_all(path)
        .wrap_err_with(|| format!("remove owned SoraFS transaction path {}", path.display()))
}

#[cfg(unix)]
fn sync_directory_if_supported(path: &Path) -> eyre::Result<()> {
    fs::File::open(path)
        .and_then(|directory| directory.sync_all())
        .wrap_err_with(|| format!("sync directory {}", path.display()))
}

#[cfg(not(unix))]
fn sync_directory_if_supported(_path: &Path) -> eyre::Result<()> {
    Ok(())
}

fn sorafs_hydrated_file_target(root: &Path, components: &[String]) -> eyre::Result<PathBuf> {
    if components.is_empty() {
        eyre::bail!("published SoraFS directory artifact file path must not be empty");
    }
    let mut path = root.to_path_buf();
    for component in components {
        if component.is_empty()
            || component == "."
            || component == ".."
            || component.contains('/')
            || component.contains('\\')
            || component.contains('\0')
            || component.chars().any(char::is_control)
            || component.len() > 255
        {
            eyre::bail!(
                "published SoraFS directory artifact contains unsafe path component `{component}`"
            );
        }
        path.push(component);
    }
    Ok(path)
}

fn collect_remote_hydration_sources(
    view: &StateView<'_>,
    state: &State,
) -> Vec<RemoteHydrationSource> {
    let mut sources =
        BTreeMap::<(Reverse<u64>, Reverse<u64>, String, String), RemoteHydrationSource>::new();
    for (_order_id, record) in view.world().replication_orders().iter() {
        let iroha_data_model::sorafs::pin_registry::ReplicationOrderStatus::Completed(
            completed_epoch,
        ) = record.status
        else {
            continue;
        };
        if !manifest_is_committed(view, state, record.manifest_digest.as_bytes()) {
            continue;
        }
        if record.canonical_order.is_empty()
            || record.canonical_order.len() > SORAFS_REPLICATION_ORDER_MAX_CANONICAL_BYTES_V1
        {
            iroha_logger::warn!(
                manifest_digest = %hex::encode(record.manifest_digest.as_bytes()),
                canonical_bytes = record.canonical_order.len(),
                "rejected oversized canonical SoraFS replication order during Soracloud hydration"
            );
            continue;
        }
        let order = match norito::decode_from_bytes_with_limits::<ReplicationOrderV1>(
            &record.canonical_order,
            SORAFS_REPLICATION_ORDER_DECODE_LIMITS_V1,
        ) {
            Ok(order) => order,
            Err(error) => {
                iroha_logger::warn!(
                    ?error,
                    manifest_digest = %hex::encode(record.manifest_digest.as_bytes()),
                    "failed to decode canonical SoraFS replication order during Soracloud hydration"
                );
                continue;
            }
        };
        if let Err(error) = order.validate() {
            iroha_logger::warn!(
                ?error,
                manifest_digest = %hex::encode(record.manifest_digest.as_bytes()),
                "rejected invalid canonical SoraFS replication order during Soracloud hydration"
            );
            continue;
        }
        let Ok(canonical_order) = norito::to_bytes(&order) else {
            continue;
        };
        if canonical_order != record.canonical_order
            || order.order_id != *record.order_id.as_bytes()
            || order.manifest_digest != *record.manifest_digest.as_bytes()
            || order.manifest_cid.as_slice() != record.manifest_root_cid.as_bytes()
        {
            iroha_logger::warn!(
                manifest_digest = %hex::encode(record.manifest_digest.as_bytes()),
                "rejected substituted canonical SoraFS replication order during Soracloud hydration"
            );
            continue;
        }
        let mut provider_ids = record
            .provider_completions
            .iter()
            .filter(|completion| {
                completion.assignment_revision == record.assignment_revision
                    && completion.completion_epoch >= record.issued_epoch
                    && completion.completion_epoch <= completed_epoch
                    && completion.completion_authority.is_valid()
                    && completion.finalized_anchor.is_valid()
                    && order.assignments.iter().any(|assignment| {
                        assignment.provider_id == *completion.provider_id.as_bytes()
                    })
            })
            .map(|completion| *completion.provider_id.as_bytes())
            .collect::<Vec<_>>();
        provider_ids.sort();
        provider_ids.dedup();
        if provider_ids.is_empty() {
            continue;
        }

        let manifest_digest_hex = hex::encode(record.manifest_digest.as_bytes());
        let manifest_cid_hex = hex::encode(&order.manifest_cid);
        let chunker_handle = Some(order.chunking_profile.clone());
        let key = (
            Reverse(completed_epoch),
            Reverse(record.issued_epoch),
            manifest_digest_hex.clone(),
            manifest_cid_hex.clone(),
        );
        let entry = sources.entry(key).or_insert_with(|| RemoteHydrationSource {
            manifest_digest_hex,
            manifest_cid_hex,
            chunker_handle,
            provider_ids: Vec::new(),
        });
        for provider_id in provider_ids {
            if !entry.provider_ids.contains(&provider_id) {
                entry.provider_ids.push(provider_id);
            }
        }
        entry.provider_ids.sort();
    }

    sources.into_values().collect()
}

fn manifest_is_committed(view: &StateView<'_>, state: &State, manifest_digest: &[u8; 32]) -> bool {
    let digest = ManifestDigest::new(*manifest_digest);
    let has_active_pin = view
        .world()
        .pin_manifests()
        .get(&digest)
        .is_some_and(|record| record.status.is_active());
    has_active_pin || state.find_da_commitment_by_manifest(&digest).is_some()
}

fn sanitize_path_component(raw: &str) -> String {
    raw.chars()
        .map(|ch| match ch {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '-' | '_' | '.' => ch,
            _ => '_',
        })
        .collect()
}

fn build_effective_service_environment(
    bundle: &SoraDeploymentBundleV1,
    deployment: &SoraServiceDeploymentStateV1,
) -> eyre::Result<BTreeMap<String, String>> {
    let mut effective_env = bundle.container.env.clone();
    for export in &bundle.container.config_exports {
        let entry = deployment
            .service_configs
            .get(export.config_name())
            .ok_or_else(|| {
                eyre::eyre!(
                    "service `{}` revision `{}` config export references missing authoritative config `{}`",
                    bundle.service.service_name,
                    bundle.service.service_version,
                    export.config_name()
                )
            })?;
        if let SoraConfigExportTargetV1::Env(var_name) = &export.target {
            effective_env.insert(var_name.clone(), entry.value_json.get().clone());
        }
    }
    Ok(effective_env)
}

fn sanitized_relative_export_path(relative_path: &str) -> Result<PathBuf, ()> {
    if relative_path.is_empty()
        || relative_path.starts_with('/')
        || relative_path.ends_with('/')
        || relative_path.contains('\\')
    {
        return Err(());
    }
    let mut path = PathBuf::new();
    for component in relative_path.split('/') {
        if component.is_empty() || component == "." || component == ".." {
            return Err(());
        }
        path.push(sanitize_path_component(component));
    }
    Ok(path)
}

fn prune_nested_directory_tree(
    root: &Path,
    desired: &BTreeMap<String, BTreeSet<String>>,
) -> eyre::Result<()> {
    if !root.exists() {
        return Ok(());
    }
    for service_entry in fs::read_dir(root).wrap_err_with(|| format!("read {}", root.display()))? {
        let service_entry = service_entry?;
        if !service_entry.file_type()?.is_dir() {
            continue;
        }
        let service_name = service_entry.file_name().to_string_lossy().into_owned();
        let service_path = service_entry.path();
        let Some(desired_versions) = desired.get(&service_name) else {
            fs::remove_dir_all(&service_path)
                .wrap_err_with(|| format!("remove stale {}", service_path.display()))?;
            continue;
        };
        for version_entry in fs::read_dir(&service_path)
            .wrap_err_with(|| format!("read {}", service_path.display()))?
        {
            let version_entry = version_entry?;
            if !version_entry.file_type()?.is_dir() {
                continue;
            }
            let version_name = version_entry.file_name().to_string_lossy().into_owned();
            if !desired_versions.contains(&version_name) {
                let version_path = version_entry.path();
                fs::remove_dir_all(&version_path)
                    .wrap_err_with(|| format!("remove stale {}", version_path.display()))?;
            }
        }
        let mut remaining = fs::read_dir(&service_path)?;
        if remaining.next().is_none() {
            fs::remove_dir_all(&service_path)
                .wrap_err_with(|| format!("remove empty {}", service_path.display()))?;
        }
    }
    Ok(())
}

fn prune_flat_directory_tree(root: &Path, desired: &BTreeSet<String>) -> eyre::Result<()> {
    if !root.exists() {
        return Ok(());
    }
    for entry in fs::read_dir(root).wrap_err_with(|| format!("read {}", root.display()))? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if !desired.contains(&name) {
            let path = entry.path();
            fs::remove_dir_all(&path)
                .wrap_err_with(|| format!("remove stale {}", path.display()))?;
        }
    }
    Ok(())
}

static SORACLOUD_ATOMIC_WRITE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, PartialEq, Eq)]
struct SoracloudAtomicFileIdentity {
    bytes: u64,
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
    #[cfg(not(unix))]
    modified_nanoseconds: Option<u128>,
}

impl SoracloudAtomicFileIdentity {
    fn from_metadata(metadata: &fs::Metadata, path: &Path) -> io::Result<Self> {
        if !metadata.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("atomic Soracloud file {} is not regular", path.display()),
            ));
        }
        #[cfg(unix)]
        if metadata.nlink() != 1 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "atomic Soracloud file {} must have one hard link, found {}",
                    path.display(),
                    metadata.nlink()
                ),
            ));
        }
        Ok(Self {
            bytes: metadata.len(),
            #[cfg(unix)]
            device: metadata.dev(),
            #[cfg(unix)]
            inode: metadata.ino(),
            #[cfg(not(unix))]
            modified_nanoseconds: metadata
                .modified()
                .ok()
                .and_then(|modified| modified.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|duration| duration.as_nanos()),
        })
    }

    fn same_file_as(&self, other: &Self) -> bool {
        #[cfg(unix)]
        {
            self.device == other.device && self.inode == other.inode
        }
        #[cfg(not(unix))]
        {
            let _ = other;
            true
        }
    }
}

fn write_json_atomic<T>(path: &Path, value: &T) -> io::Result<()>
where
    T: norito::json::JsonSerialize + ?Sized,
{
    let payload = norito::json::to_json(value)
        .map_err(|error| io::Error::other(format!("serialize json: {error}")))?;
    write_bytes_atomic(path, payload.as_bytes())
}

fn write_bytes_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path must have a parent"))?;
    fs::create_dir_all(parent)?;
    let parent_before = fs::symlink_metadata(parent)?;
    if !parent_before.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "atomic Soracloud write parent {} is not a directory",
                parent.display()
            ),
        ));
    }
    let file_name = path.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "atomic Soracloud write path must have a file name",
        )
    })?;
    let file_name = file_name.to_string_lossy();
    let mut created = None;
    for _ in 0..128 {
        let sequence = SORACLOUD_ATOMIC_WRITE_SEQUENCE.fetch_add(1, AtomicOrdering::Relaxed);
        let tmp_path = parent.join(format!(
            ".{file_name}.{}.{}.tmp",
            std::process::id(),
            sequence
        ));
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;

            options.mode(0o600);
        }
        match options.open(&tmp_path) {
            Ok(file) => {
                created = Some((file, tmp_path));
                break;
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    let Some((mut file, tmp_path)) = created else {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!(
                "exhausted exclusive temporary names for atomic Soracloud destination {}",
                path.display()
            ),
        ));
    };
    let created_identity =
        SoracloudAtomicFileIdentity::from_metadata(&file.metadata()?, &tmp_path)?;
    let result = (|| {
        file.write_all(bytes)?;
        file.sync_all()?;
        let written_identity =
            SoracloudAtomicFileIdentity::from_metadata(&file.metadata()?, &tmp_path)?;
        if written_identity.bytes != u64::try_from(bytes.len()).unwrap_or(u64::MAX)
            || !written_identity.same_file_as(&created_identity)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "atomic Soracloud temporary file {} changed identity while being written",
                    tmp_path.display()
                ),
            ));
        }
        drop(file);
        fs::rename(&tmp_path, path)?;
        let installed =
            SoracloudAtomicFileIdentity::from_metadata(&fs::symlink_metadata(path)?, path)?;
        if installed != written_identity {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "atomic Soracloud destination {} changed identity during installation",
                    path.display()
                ),
            ));
        }
        #[cfg(unix)]
        {
            let parent_after = fs::symlink_metadata(parent)?;
            if parent_before.dev() != parent_after.dev()
                || parent_before.ino() != parent_after.ino()
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "atomic Soracloud write parent {} changed identity",
                        parent.display()
                    ),
                ));
            }
            fs::File::open(parent)?.sync_all()?;
        }
        Ok(())
    })();
    if result.is_err()
        && let Ok(metadata) = fs::symlink_metadata(&tmp_path)
        && SoracloudAtomicFileIdentity::from_metadata(&metadata, &tmp_path)
            .is_ok_and(|identity| identity.same_file_as(&created_identity))
    {
        let _ = fs::remove_file(&tmp_path);
    }
    result
}

fn reset_directory(root: &Path) -> io::Result<()> {
    match fs::remove_dir_all(root) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    fs::create_dir_all(root)?;
    Ok(())
}

fn write_service_config_materializations(
    version_dir: &Path,
    config_root: &Path,
    config_exports_root: &Path,
    effective_env_path: &Path,
    plan: &SoracloudRuntimeServicePlan,
    deployment: &SoraServiceDeploymentStateV1,
) -> eyre::Result<()> {
    reset_directory(config_root).wrap_err_with(|| format!("reset {}", config_root.display()))?;
    reset_directory(config_exports_root)
        .wrap_err_with(|| format!("reset {}", config_exports_root.display()))?;
    write_json_atomic(
        &version_dir.join("service_configs.json"),
        &deployment.service_configs,
    )
    .wrap_err_with(|| {
        format!(
            "write {}",
            version_dir.join("service_configs.json").display()
        )
    })?;
    write_json_atomic(effective_env_path, &plan.effective_env)
        .wrap_err_with(|| format!("write {}", effective_env_path.display()))?;

    for (config_name, entry) in &deployment.service_configs {
        let relative_path = sanitized_relative_material_path(config_name).map_err(|_| {
            eyre::eyre!("invalid authoritative service config name `{config_name}`")
        })?;
        write_bytes_atomic(
            &config_root.join(relative_path),
            entry.value_json.get().as_bytes(),
        )
        .wrap_err_with(|| {
            format!(
                "write materialized config `{config_name}` under {}",
                config_root.display()
            )
        })?;
    }
    for export in &plan.config_exports {
        let SoraConfigExportTargetV1::File(relative_path) = &export.target else {
            continue;
        };
        let entry = deployment
            .service_configs
            .get(export.config_name())
            .ok_or_else(|| {
                eyre::eyre!(
                    "service config export `{}` references missing authoritative config `{}`",
                    export.target_identifier(),
                    export.config_name()
                )
            })?;
        let relative_path = sanitized_relative_export_path(relative_path).map_err(|_| {
            eyre::eyre!(
                "invalid service config export file path `{relative_path}` for config `{}`",
                export.config_name()
            )
        })?;
        write_bytes_atomic(
            &config_exports_root.join(relative_path),
            entry.value_json.get().as_bytes(),
        )
        .wrap_err_with(|| {
            format!(
                "write exported config `{}` under {}",
                export.config_name(),
                config_exports_root.display()
            )
        })?;
    }
    Ok(())
}

fn write_service_secret_materializations(
    version_dir: &Path,
    secret_envelopes_root: &Path,
    secret_payload_root: &Path,
    deployment: &SoraServiceDeploymentStateV1,
) -> eyre::Result<()> {
    reset_directory(secret_envelopes_root)
        .wrap_err_with(|| format!("reset {}", secret_envelopes_root.display()))?;
    reset_directory(secret_payload_root)
        .wrap_err_with(|| format!("reset {}", secret_payload_root.display()))?;
    write_json_atomic(
        &version_dir.join("service_secret_envelopes.json"),
        &deployment.service_secrets,
    )
    .wrap_err_with(|| {
        format!(
            "write {}",
            version_dir.join("service_secret_envelopes.json").display()
        )
    })?;

    for (secret_name, entry) in &deployment.service_secrets {
        let relative_path = sanitized_relative_material_path(secret_name).map_err(|_| {
            eyre::eyre!("invalid authoritative service secret name `{secret_name}`")
        })?;
        write_json_atomic(&secret_envelopes_root.join(&relative_path), entry).wrap_err_with(
            || {
                format!(
                    "write materialized secret envelope `{secret_name}` under {}",
                    secret_envelopes_root.display()
                )
            },
        )?;
        write_bytes_atomic(
            &secret_payload_root.join(relative_path),
            &entry.envelope.ciphertext,
        )
        .wrap_err_with(|| {
            format!(
                "write materialized secret payload `{secret_name}` under {}",
                secret_payload_root.display()
            )
        })?;
    }
    Ok(())
}

fn read_json_optional<T>(path: &Path) -> io::Result<Option<T>>
where
    T: norito::json::JsonDeserialize,
{
    let payload = match fs::read(path) {
        Ok(payload) => payload,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if payload.is_empty() {
        return Ok(None);
    }
    norito::json::from_slice(&payload)
        .map(Some)
        .map_err(|error| io::Error::other(format!("deserialize json: {error}")))
}

#[cfg(test)]
mod tests;
