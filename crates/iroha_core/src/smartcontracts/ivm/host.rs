//! Core IVM host adapter.
//!
//! This host is responsible for handling IVM `SCALL`s. It MUST NOT mutate the
//! world state directly. Instead, it translates stateful calls into built‑in
//! ISIs and queues them so that the caller can execute them via the standard
//! executor. This ensures permissions, invariants, and events are enforced
//! uniformly and prevents direct world state mutations from the VM.
//!
//! Helper syscalls that do not touch WSV are forwarded to the IVM default host.

use std::{
    any::Any,
    borrow::Cow,
    collections::{BTreeMap, BTreeSet, VecDeque},
    mem,
    num::{NonZeroU16, NonZeroU64, NonZeroUsize},
    ops::Bound,
    str::FromStr,
    sync::Arc,
};

#[cfg(feature = "telemetry")]
use crate::telemetry::StateTelemetry;
use crate::{
    executor::{ContractEntrypointAuthorizationSnapshot, ContractRuntimeExecutionContext},
    smartcontracts::isi::{
        query::{
            IvmQueryValidator, QueryCountMode, QueryExecutionBudget, QueryExecutionStats,
            QueryLimits, ValidQueryRequest,
        },
        triggers::{TRIGGER_ENABLED_METADATA_KEY, set::SetReadOnly},
    },
    state::{
        StateBlock, StateQueryView, StateReadOnly, StateTransaction, StateView, WorldReadOnly,
        current_axt_slot_from_block,
    },
};
use iroha_crypto::{Hash, HashOf, streaming::TransportCapabilityResolutionSnapshot};
#[cfg(not(feature = "fast_dsl"))]
use iroha_data_model::query::{
    account::prelude::FindAccounts,
    asset::prelude::{FindAssets, FindAssetsDefinitions},
    domain::prelude::FindDomains,
    nft::prelude::FindNfts,
};
#[cfg(test)]
use iroha_data_model::soracloud::{
    SORACLOUD_HOST_REQUEST_VERSION_V1, SoracloudEgressFetchRequestV1,
};
use iroha_data_model::{
    DataSpaceId, ValidationFail,
    account::rekey::AccountAlias,
    asset::{AssetBalancePolicy, AssetBalanceScope},
    errors::{AmxStage, AmxTimeout, CanonicalErrorKind},
    escrow::EscrowId,
    events::time::Schedule,
    isi::{
        AddSignatory, Burn, BurnBox, InstructionBox, Mint, MintBox, Register, RegisterBox,
        RemoveSignatory, SetAccountQuorum, SetKeyValue, SetKeyValueBox, SetParameter, Transfer,
        TransferAssetBatch, TransferAssetBatchEntry, TransferBox, Unregister, UnregisterBox,
        escrow::{
            AcceptAnonymousAssetEscrow, AcceptAssetEscrow, CancelAnonymousAssetEscrow,
            CancelAssetEscrow, MarkAnonymousEscrowPaymentSent, MarkEscrowPaymentSent,
            OpenAnonymousAssetEscrow, OpenAnonymousEscrowDispute, OpenAssetEscrow,
            OpenEscrowDispute, ReleaseAnonymousAssetEscrow, ReleaseAssetEscrow,
            ResolveAnonymousEscrowDispute, ResolveEscrowDispute,
        },
        register::RegisterPeerWithPop,
        smart_contract_code as scode, zk as DMZk,
    },
    nexus::{
        AxtBinding, AxtDescriptor as ModelAxtDescriptor, AxtEnvelopeRecord, AxtHandleFragment,
        AxtHandleReplayKey, AxtPolicyBinding, AxtPolicyEntry, AxtPolicySnapshot,
        AxtPolicySnapshotValidationError, AxtProofEnvelope as ModelAxtProofEnvelope,
        AxtProofFragment, AxtRejectContext, AxtRejectReason, AxtReplayRecord, AxtTouchFragment,
        AxtTouchSpec as ModelAxtTouchSpec, ProofBlob as ModelProofBlob,
        TouchManifest as ModelTouchManifest,
        VERIFIED_FEE_SPONSOR_VAULT_ALLOCATION_SETTLED_USAGE_STATE_KEY_PREFIX,
        VERIFIED_FEE_SPONSOR_VAULT_ALLOCATION_STATE_KEY_PREFIX,
        VERIFIED_FEE_SPONSOR_VAULT_ALLOCATION_USAGE_STATE_KEY_PREFIX,
    },
    parameter::{Parameters, SmartContractParameters, system::ivm_metadata},
    permission::Permissions,
    prelude::{AccountId, *},
    proof::{ProofBox, VerifyingKeyId, VerifyingKeyRecord},
    query::{
        QueryBox, QueryOutputBatchBox, QueryRequest, QueryResponse, QueryWithFilter,
        QueryWithParams, SingularQueryBox, SingularQueryOutputBox,
        account::prelude::FindAccountById,
        asset::prelude::{FindAssetById, FindAssetDefinitionById},
        domain::prelude::FindDomainById,
        dsl::{CompoundPredicate, SelectorTuple},
        error::QueryExecutionFail,
        nft::prelude::FindNftById,
        parameters::{FetchSize, Pagination, QueryParams, Sorting},
    },
    smart_contract::{
        ContractAddress, ContractAlias, ContractInstance,
        entrypoint::{
            EntrypointArgumentFieldV1, EntrypointArgumentRecordV1, EntrypointArgumentSchemaV1,
            EntrypointValueAtomV1, EntrypointValueKindV1, EntrypointValueTypeNodeV1,
            EntrypointValueTypeV1, entrypoint_argument_schema_hash_v1,
        },
    },
    soracloud::{
        SoracloudHostOperationV1, SoracloudHostRequestEnvelopeV1, SoracloudHostRequestPayloadV1,
    },
    state_path::StatePath,
    subscription::{
        SUBSCRIPTION_INVOICE_METADATA_KEY, SUBSCRIPTION_METADATA_KEY,
        SUBSCRIPTION_PLAN_METADATA_KEY, SUBSCRIPTION_TRIGGER_REF_METADATA_KEY,
    },
    zk::{BackendTag, OpenVerifyEnvelopeBounds, OpenVerifyEnvelopeValidationError},
};
use iroha_executor_data_model::permission::smart_contract::CanInvokeContractEntrypoint;
use iroha_primitives::{
    bigint::BigInt,
    calendar,
    numeric::Quantity,
    numeric_abi::{IntValueV1, QuantityValueV1},
};
#[cfg(test)]
use ivm::VMError;
use ivm::codec::{decode_canonical_norito, encode_canonical_norito};
use ivm::{
    self, CoreHost as IvmCodecHost, IVM, PointerType,
    analysis::{self, AmxLimits, ProgramAnalysis},
    axt::{self, AssetHandle, ProofBlob, RemoteSpendIntent, TouchManifest},
    core_query::{
        AccountView, AssetDefinitionView, AssetView, CoreQueryEntityTagV1, DomainView, NftView,
        QUERY_PAGE_CAPACITY_V1, QuantityV1, QueryPageV1,
    },
    host::{IVMHost, quote_tlv_payload_len_at},
    is_type_allowed_for_policy, pointer_abi,
};
use mv::storage::StorageReadOnly;
use norito::{
    NoritoDeserialize,
    core::{DecodeFromSlice, Header, NoritoSerialize},
    json,
    streaming::CapabilityFlags,
};

use super::cache::PreparedContractCache;

const AXT_PROOF_CACHE_HIT: &str = "hit";
const AXT_PROOF_CACHE_MISS: &str = "miss";
const AXT_PROOF_CACHE_EXPIRED: &str = "expired";
const AXT_PROOF_CACHE_CLEARED: &str = "cleared";
const AXT_PROOF_CACHE_REJECT: &str = "reject";

// `World::smart_contract_state` also carries native consensus records.  They must
// never be reachable through the generic contract state syscalls: a forged or
// deleted merge marker can make globally applied execution appear absent, fee
// markers are replay protection, and sealed-transaction records participate in
// admission ordering.  `sc/` is owned by this host for per-contract isolation;
// contracts address the unscoped suffix and must not address another contract's
// physical namespace directly.
//
// Keep these lists in sync with the native key constructors in `state.rs` and
// `tx.rs`. Entries either include their delimiter or name a canonical root;
// matching reserves only the exact root and `_`/`/` descendants so similarly
// named user keys remain available.
const OPAQUE_SYSTEM_CONTRACT_STATE_PREFIXES: &[&str] = &[
    "sc/",
    "merge_execution_batch_applied_",
    "merge_execution_lane_applied_",
    "merge_lane_frontier_v1_",
    "queue_plan_admission_v2_",
    "nexus_fee_receipt_settled_",
    "nexus_fee_settlement_settled_",
    "sealed_tx_commitment_",
];

// These records are native-authored consensus inputs, but their canonical keys
// and encodings are an intentional public contract surface.  Generic state
// reads/enumeration remain supported; mutation must go through the validating
// native instructions that own the records.
const READ_ONLY_SYSTEM_CONTRACT_STATE_PREFIXES: &[&str] = &[
    "offline_device_attestation_policy/",
    "kagemusha_online_registration_v1_",
    "kagemusha_online_registration_v2_",
    "pkdeploy_verified_lane_relay_",
    "pkdeploy_verified_nexus_fee_budget_",
    VERIFIED_FEE_SPONSOR_VAULT_ALLOCATION_STATE_KEY_PREFIX,
    VERIFIED_FEE_SPONSOR_VAULT_ALLOCATION_USAGE_STATE_KEY_PREFIX,
    VERIFIED_FEE_SPONSOR_VAULT_ALLOCATION_SETTLED_USAGE_STATE_KEY_PREFIX,
    "VerifiedLaneRelays/",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ContractStateNamespaceAccess {
    User,
    ReadOnlySystem,
    OpaqueSystem,
}

/// Origin of an AXT policy snapshot when hydrating the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AxtPolicyCacheEvent {
    /// Snapshot sourced from the cached WSV map.
    CacheHit,
    /// Snapshot derived from the Space Directory (cache cold).
    CacheMiss,
}

impl AxtPolicyCacheEvent {
    /// Human-readable tag for telemetry/metrics.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::CacheHit => "cache_hit",
            Self::CacheMiss => "cache_miss",
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
struct CachedProofEntry {
    digest: [u8; 32],
    /// Expiry slot after applying the configured clock-skew allowance.
    expiry_slot: Option<u64>,
    verified_slot: u64,
    manifest_root: Option<[u8; 32]>,
    valid: bool,
    status: &'static str,
}

const PUBLIC_INPUT_GAS_BASE_DEFAULT: u64 = ivm::gas::HOST_BYTE_GAS_BASE;
const PUBLIC_INPUT_GAS_PER_BYTE_DEFAULT: u64 = ivm::gas::SYSCALL_GAS_PER_BYTE;
const CREATE_NFTS_ALL_GAS: u64 = ivm::gas::HOST_BYTE_GAS_BASE;
const SMARTCONTRACT_DEPTH_GAS: u64 = ivm::gas::HOST_BYTE_GAS_BASE;
const AXT_GAS_BASE: u64 = ivm::gas::HOST_BYTE_GAS_BASE;
const AXT_GAS_PER_BYTE: u64 = ivm::gas::SYSCALL_GAS_PER_BYTE;
const AXT_VERIFY_GAS_BASE: u64 = ivm::gas::HOST_VERIFY_GAS_BASE;
const AXT_VERIFY_GAS_PER_BYTE: u64 = ivm::gas::SYSCALL_GAS_PER_BYTE;
const TRIGGER_EVENT_PUBLIC_INPUT_KEY: &str = "trigger_event_json";

#[derive(Debug, Clone, crate::json_macros::JsonDeserialize)]
struct PublicInputDescriptor {
    name: Name,
    type_id: u16,
    tlv_hex: String,
    #[norito(default)]
    gas_base: Option<u64>,
    #[norito(default)]
    gas_per_byte: Option<u64>,
}

#[derive(Debug, Clone)]
struct PublicInputRecord {
    type_id: PointerType,
    tlv: Vec<u8>,
    gas_base: u64,
    gas_per_byte: u64,
}

impl PublicInputRecord {
    fn from_tlv_bytes(bytes: Vec<u8>) -> Result<Self, ivm::VMError> {
        let tlv = pointer_abi::validate_tlv_bytes(&bytes)?;
        Ok(Self {
            type_id: tlv.type_id,
            tlv: bytes,
            gas_base: PUBLIC_INPUT_GAS_BASE_DEFAULT,
            gas_per_byte: PUBLIC_INPUT_GAS_PER_BYTE_DEFAULT,
        })
    }

    fn from_descriptor(desc: PublicInputDescriptor) -> Result<(Name, Self), ivm::VMError> {
        let expected_type =
            PointerType::from_u16(desc.type_id).ok_or(ivm::VMError::NoritoInvalid)?;
        let hex_str = desc
            .tlv_hex
            .trim_start_matches("0x")
            .trim_start_matches("0X");
        let bytes = hex::decode(hex_str).map_err(|_| ivm::VMError::NoritoInvalid)?;
        let tlv = pointer_abi::validate_tlv_bytes(&bytes)?;
        if tlv.type_id != expected_type {
            return Err(ivm::VMError::NoritoInvalid);
        }
        let gas_base = desc.gas_base.unwrap_or(PUBLIC_INPUT_GAS_BASE_DEFAULT);
        let gas_per_byte = desc
            .gas_per_byte
            .unwrap_or(PUBLIC_INPUT_GAS_PER_BYTE_DEFAULT);
        Ok((
            desc.name,
            Self {
                type_id: expected_type,
                tlv: bytes,
                gas_base,
                gas_per_byte,
            },
        ))
    }

    fn gas_cost(&self) -> u64 {
        let len = u64::try_from(self.tlv.len()).unwrap_or(u64::MAX);
        self.gas_base
            .saturating_add(self.gas_per_byte.saturating_mul(len))
    }
}

/// Lightweight view of a cached AXT proof entry for diagnostics/tests.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct AxtProofCacheSnapshot {
    /// Dataspace identifier associated with the cached proof.
    pub dsid: DataSpaceId,
    /// Hash of the proof payload.
    pub digest: [u8; 32],
    /// Expiry slot (after applying configured skew).
    pub expiry_slot: Option<u64>,
    /// Slot at which the proof was verified.
    pub verified_slot: u64,
    /// Manifest root bound to the proof, if provided.
    pub manifest_root: Option<[u8; 32]>,
    /// Whether the proof was accepted.
    pub valid: bool,
    /// Cache status label for telemetry.
    pub status: &'static str,
}

impl CachedProofEntry {
    fn is_applicable_for_slot(
        &self,
        slot: Option<u64>,
        manifest_root: Option<[u8; 32]>,
        ttl_slots: NonZeroU64,
    ) -> bool {
        if manifest_root.is_some() && manifest_root != self.manifest_root {
            return false;
        }
        let slot = slot.unwrap_or(0);
        if let Some(expiry) = self.expiry_slot {
            if slot > 0 && slot > expiry {
                return false;
            }
        }
        if slot == 0 || self.verified_slot == 0 {
            return true;
        }
        let ttl = ttl_slots.get().saturating_sub(1);
        let max_slot = self.verified_slot.saturating_add(ttl);
        slot >= self.verified_slot && slot <= max_slot
    }
}

fn current_axt_slot_for_state(state: &(impl StateReadOnly + ?Sized)) -> u64 {
    let slot_length = state.nexus().axt.slot_length_ms;
    if let Some(latest_block) = state.latest_block() {
        return current_axt_slot_from_block(&latest_block.header(), slot_length);
    }
    if state.height() > 0 {
        return state.height() as u64;
    }
    0
}

fn dataspace_id_for_alias_segment(
    catalog: &iroha_data_model::nexus::DataSpaceCatalog,
    dataspace_alias: &str,
) -> Option<DataSpaceId> {
    if dataspace_alias.eq_ignore_ascii_case("universal") {
        return Some(DataSpaceId::UNIVERSAL);
    }
    catalog.by_alias(dataspace_alias).map(|entry| entry.id)
}

fn legacy_transfer_v1_source_scope_for_world<W: WorldReadOnly>(
    world: &W,
    dataspace_catalog: &iroha_data_model::nexus::DataSpaceCatalog,
    definition_id: &AssetDefinitionId,
) -> Result<AssetBalanceScope, ivm::VMError> {
    let definition = world
        .asset_definition(definition_id)
        .map_err(|_| ivm::VMError::DecodeError)?;
    if definition.balance_scope_policy() == AssetBalancePolicy::Global {
        return Ok(AssetBalanceScope::Global);
    }

    let dataspace_alias = world
        .asset_definition_alias_bindings()
        .get(definition.id())
        .map(|binding| binding.alias.dataspace_segment().to_owned())
        .or_else(|| {
            definition
                .alias()
                .as_ref()
                .map(|alias| alias.dataspace_segment().to_owned())
        })
        .or_else(|| {
            definition
                .id()
                .try_domain()
                .map(|domain| domain.dataspace().as_ref().to_owned())
        });

    let Some(dataspace_alias) = dataspace_alias else {
        return Err(ivm::VMError::PermissionDenied);
    };
    let Some(dataspace) = dataspace_id_for_alias_segment(dataspace_catalog, &dataspace_alias)
    else {
        return Err(ivm::VMError::PermissionDenied);
    };
    Ok(AssetBalanceScope::Dataspace(dataspace))
}

#[cfg(feature = "sm-ffi-openssl")]
fn apply_sm_openssl_preview(enabled: bool) {
    let previous = iroha_crypto::sm::OpenSslProvider::is_enabled();
    if previous != enabled {
        tracing::info!(
            target = "iroha::crypto",
            preview_enabled = enabled,
            "OpenSSL SM preview {}",
            if enabled { "enabled" } else { "disabled" }
        );
    }
    iroha_crypto::sm::OpenSslProvider::set_preview_enabled(enabled);
}

#[cfg(not(feature = "sm-ffi-openssl"))]
fn apply_sm_openssl_preview(_: bool) {}

/// Optional observations for one V1 typed page-query execution.
///
/// The host leaves collection disabled unless a benchmark explicitly enables
/// it, so normal consensus execution does not maintain diagnostic state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CoreQueryPageMetrics {
    /// Number of bounded host query-engine invocations.
    pub host_queries: u64,
    /// Number of typed projection payload decode attempts.
    pub projection_decodes: u64,
    /// Canonical Norito bytes in the most recently decoded projection page.
    pub projection_payload_bytes: u64,
    /// Pointer-ABI TLV bytes prepared for typed leaves in that page.
    pub leaf_tlv_bytes: u64,
}

enum PreparedCoreQueryWord {
    Tlv(Vec<u8>),
    OptionalTlv(Option<Vec<u8>>),
}

impl PreparedCoreQueryWord {
    fn encoded_bytes(&self) -> u64 {
        let len = match self {
            Self::Tlv(tlv) => tlv.len(),
            Self::OptionalTlv(Some(tlv)) => tlv.len(),
            Self::OptionalTlv(None) => 0,
        };
        u64::try_from(len).unwrap_or(u64::MAX)
    }

    fn materialize(self, vm: &mut IVM) -> Result<u64, ivm::VMError> {
        match self {
            Self::Tlv(tlv) => vm.alloc_host_tlv(&tlv),
            Self::OptionalTlv(tlv) => {
                let layout =
                    ivm::sum::SumLayoutV1::option(1).map_err(|_| ivm::VMError::DecodeError)?;
                match tlv {
                    Some(tlv) => {
                        let pointer = vm.alloc_host_tlv(&tlv)?;
                        ivm::sum::allocate_words(vm, layout, 1, &[pointer])
                    }
                    None => ivm::sum::allocate_words(vm, layout, 0, &[]),
                }
            }
        }
    }
}

/// Consensus bounds for artifacts retained by one host execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostOutputLimits {
    /// Maximum queued instructions, pending FastPQ entries, durable writes, and completed AXT items.
    pub max_items: u64,
    /// Maximum aggregate encoded/retained bytes for those artifacts.
    pub max_bytes: u64,
}

impl HostOutputLimits {
    /// Construct an output budget.
    #[must_use]
    pub const fn new(max_items: u64, max_bytes: u64) -> Self {
        Self {
            max_items,
            max_bytes,
        }
    }

    /// Derive the deterministic host-output budget from on-chain parameters.
    #[must_use]
    pub const fn from_parameters(parameters: SmartContractParameters) -> Self {
        Self::new(
            parameters.max_output_items.get(),
            parameters.max_output_bytes.get(),
        )
    }

    /// Return the component-wise stricter of two budgets.
    #[must_use]
    pub const fn restrict(self, stricter: Self) -> Self {
        Self::new(
            if self.max_items < stricter.max_items {
                self.max_items
            } else {
                stricter.max_items
            },
            if self.max_bytes < stricter.max_bytes {
                self.max_bytes
            } else {
                stricter.max_bytes
            },
        )
    }
}

impl Default for HostOutputLimits {
    fn default() -> Self {
        Self::from_parameters(SmartContractParameters::default())
    }
}

/// Sticky reason a bounded host stopped retaining execution output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostOutputBudgetViolation {
    /// Retained item count would exceed the configured limit.
    ItemCount {
        /// Item count that would have been retained.
        attempted: u64,
        /// Configured maximum item count.
        limit: u64,
    },
    /// Retained bytes would exceed the configured limit.
    EncodedBytes {
        /// Byte count that would have been retained.
        attempted: u64,
        /// Configured maximum retained bytes.
        limit: u64,
    },
}

impl HostOutputBudgetViolation {
    fn into_vm_error(self) -> ivm::VMError {
        match self {
            Self::ItemCount { attempted, limit } => ivm::VMError::HostOutputBudgetExceeded {
                resource: ivm::HostOutputResource::Items,
                attempted,
                limit,
            },
            Self::EncodedBytes { attempted, limit } => ivm::VMError::HostOutputBudgetExceeded {
                resource: ivm::HostOutputResource::Bytes,
                attempted,
                limit,
            },
        }
    }
}

struct BoundedCountingWriter {
    written: usize,
    max: usize,
}

impl std::io::Write for BoundedCountingWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let next = self
            .written
            .checked_add(bytes.len())
            .ok_or_else(|| std::io::Error::other("encoded output length overflow"))?;
        if next > self.max {
            return Err(std::io::Error::other("encoded output exceeds host limit"));
        }
        self.written = next;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Verifying-key metadata prepared and cached for repeated host-side proof checks.
#[derive(Clone, Debug, PartialEq, Eq)]
struct PreparedVerifyingKey {
    record: Arc<VerifyingKeyRecord>,
    backend_label: Arc<str>,
    ipa_k: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HostExecutionClass {
    Generic,
    StateFreeGeneric,
    Contract,
    View,
    IvmProvedContract,
    LocalContractDebug,
    LocalViewDebug,
}

impl HostExecutionClass {
    fn ensure_syscall_allowed(self, number: u32) -> Result<(), ivm::VMError> {
        if matches!(self, Self::Generic | Self::StateFreeGeneric)
            && !crate::smartcontracts::ivm::cache::is_generic_syscall_allowed(number)
        {
            return Err(ivm::VMError::GenericSyscallNotAllowed { syscall: number });
        }
        if matches!(self, Self::StateFreeGeneric | Self::LocalContractDebug)
            && ivm::syscalls::is_axt_syscall(number)
        {
            return Err(ivm::VMError::PermissionDenied);
        }
        if matches!(self, Self::View | Self::LocalViewDebug)
            && matches!(
                ivm::syscalls::syscall_access(number),
                ivm::syscalls::SyscallAccess::StateWrite
                    | ivm::syscalls::SyscallAccess::LedgerWrite
                    | ivm::syscalls::SyscallAccess::Dynamic
            )
        {
            return Err(ivm::VMError::PermissionDenied);
        }
        Ok(())
    }
}

/// Core host adapter used by Iroha to run IVM bytecode.
///
/// Stateful operations must be translated into ISIs and executed via the
/// executor. Durable-state syscalls are only forwarded to an in-memory
/// overlay when access logging is enabled for prepass execution.
pub struct CoreHostImpl<QS> {
    authority: AccountId,
    execution_class: HostExecutionClass,
    local_debug_artifacts: bool,
    current_contract_runtime_context: Option<ContractRuntimeExecutionContext>,
    current_entrypoint_authorization: Option<ContractEntrypointAuthorizationSnapshot>,
    nested_contract_call_depth: usize,
    default: ivm::host::DefaultHost,
    codec_host: IvmCodecHost,
    access_log_enabled: bool,
    halo2_config: ivm::host::ZkHalo2Config,
    zk_gas_schedule: ivm::gas::ZkGasScheduleV1,
    stark_config: iroha_config::parameters::actual::Stark,
    crypto: Arc<iroha_config::parameters::actual::Crypto>,
    queued: Vec<QueuedInstruction>,
    instruction_queue_limits: HostOutputLimits,
    instruction_queue_count: u64,
    instruction_queue_encoded_bytes: u64,
    instruction_queue_violation: Option<HostOutputBudgetViolation>,
    fastpq_batch_entries: Option<Vec<TransferAssetBatchEntry>>,
    // Snapshot of accounts available for simple iteration helpers used by samples.
    accounts_snapshot: Arc<Vec<AccountId>>,
    // Optional owned contract registry snapshot for nested resolution without a live query view.
    bound_contract_records_by_subject:
        BTreeMap<AccountId, crate::smartcontracts::code::BoundContractRecord>,
    // Bounded immutable artifact cache shared with the outer runtime pool.
    prepared_contract_cache: PreparedContractCache,
    // Live read-only state view used to execute queries during IVM runs.
    query_state: QS,
    // Optional counters enabled only by typed-query performance validation.
    core_query_page_metrics: Option<CoreQueryPageMetrics>,
    // Simple counter for sample-generated NFT ids to guarantee uniqueness across calls.
    nft_seq: u64,
    // Optional trigger arguments for by-call entrypoints.
    args: Option<iroha_primitives::json::Json>,
    // Canonical schema-bound record for a parameterized contract entrypoint.
    entrypoint_argument_record: Option<ivm::PreparedArgumentRecord>,
    // Pointer returned by GET_PUBLIC_INPUT for the prepared record. The
    // subsequent decode syscall must present this exact immutable allocation.
    prepared_argument_record_pointer: Option<u64>,
    // Trigger identifier for the current execution (time/by-call triggers).
    current_trigger_id: Option<TriggerId>,
    // Block creation timestamp (UTC ms) for the current execution.
    current_block_time_ms: Option<u64>,
    // Current block height for the execution context.
    current_block_height: Option<u64>,
    // Snapshot of durable smart-contract state persisted in WSV.
    durable_state_base: BTreeMap<StatePath, Vec<u8>>,
    // Overlay of durable state updates staged by the current VM execution.
    durable_state_overlay: BTreeMap<StatePath, Option<Vec<u8>>>,
    // Immutable authorization captured separately for every staged durable write.
    durable_state_authorizations:
        BTreeMap<StatePath, Option<ContractEntrypointAuthorizationSnapshot>>,
    // Access log for durable-state reads/writes (prepass).
    state_access_log: ivm::host::AccessLog,
    // Per-call undo records. Each journal stores only keys first touched while
    // it is active, so nesting does not clone the complete durable overlay.
    nested_contract_call_journals: Vec<NestedContractCallJournal>,
    // Active atomic cross-transaction (AXT) envelope state.
    axt_state: Option<Arc<axt::HostAxtState>>,
    // Completed AXT envelopes awaiting export into WSV/block artifacts.
    completed_axt: Vec<axt::HostAxtState>,
    // Snapshots of streaming session capabilities advertised by the VM.
    transport_caps_snapshot: Option<TransportCapabilityResolutionSnapshot>,
    negotiated_caps_snapshot: Option<CapabilityFlags>,
    // ZK-proof verification state (gates ISI mutations)
    zk_verified_transfer: Arc<VecDeque<[u8; 32]>>,
    zk_verified_unshield: Arc<VecDeque<[u8; 32]>>,
    zk_verified_ballot: Arc<VecDeque<[u8; 32]>>,
    zk_verified_tally: Arc<VecDeque<[u8; 32]>>,
    // Snapshots for state-read syscalls
    zk_roots: BTreeMap<AssetDefinitionId, Vec<[u8; 32]>>,
    zk_elections: BTreeMap<String, (u32, bool, Vec<u64>)>,
    vrf_epoch_seeds: BTreeMap<u64, [u8; 32]>,
    // Registry snapshot of verifying keys.
    verifying_keys: BTreeMap<VerifyingKeyId, Arc<VerifyingKeyRecord>>,
    prepared_verifying_keys: BTreeMap<[u8; 32], PreparedVerifyingKey>,
    // Registry snapshot of public inputs exposed via SYSCALL_GET_PUBLIC_INPUT.
    public_inputs: BTreeMap<Name, PublicInputRecord>,
    // Chain id bytes for domain-tag binding.
    chain_id_bytes: Vec<u8>,
    // Policy hook for AXT validation (deny-wins).
    axt_policy: Arc<dyn ivm::axt::AxtPolicy>,
    // AXT timing configuration sourced from `iroha_config`.
    axt_timing: iroha_config::parameters::actual::NexusAxt,
    // Current manifest id for namespace binding (None -> core/built-in).
    current_manifest_id: Option<String>,
    // Cap for ZK roots read responses
    zk_root_history_cap: usize,
    // Optional: include explicit empty-tree root for assets with no commitments
    zk_include_empty_root_when_empty: bool,
    // Depth used to compute the explicit empty-tree root when the above is enabled
    zk_empty_root_depth: u8,
    // Last seen verify envelope hashes per ZK op type (from pointer‑ABI TLVs)
    zk_last_env_hash_transfer: Arc<VecDeque<[u8; 32]>>,
    zk_last_env_hash_unshield: Arc<VecDeque<[u8; 32]>>,
    zk_last_env_hash_ballot: Arc<VecDeque<[u8; 32]>>,
    zk_last_env_hash_tally: Arc<VecDeque<[u8; 32]>>,
    // Cached AXT policy snapshot (if available) for telemetry and richer errors.
    axt_policy_snapshot: Option<AxtPolicySnapshot>,
    // Bounded replay ledger hydrated from WSV.
    axt_replay_ledger: Arc<BTreeMap<AxtHandleReplayKey, AxtReplayRecord>>,
    // Slot for which cached AXT proofs were verified.
    axt_proof_cache_slot: Option<u64>,
    // Cache of per-dataspace proofs validated in the current slot.
    axt_proof_cache: Arc<BTreeMap<DataSpaceId, CachedProofEntry>>,
    // Last observed AXT rejection for structured error reporting.
    last_axt_reject: Option<AxtRejectContext>,
    // Static analysis of the currently executing program for AMX budgeting.
    amx_analysis: Option<ProgramAnalysis>,
    // Configured AMX execution budgets (per-dataspace and group).
    amx_limits: AmxLimits,
    // Cached AMX budget violation for structured rejection reporting.
    amx_budget_violation: Option<AmxBudgetViolation>,
    #[cfg(feature = "telemetry")]
    telemetry: Option<StateTelemetry>,
}

/// Core host variant without query support (default for VM-attached hosts).
pub type CoreHost = CoreHostImpl<NoQueryState>;

/// Errors returned while constructing a core host from a state snapshot.
#[derive(Debug, thiserror::Error)]
pub enum CoreHostStateError {
    /// The world-state ZK registry is internally inconsistent.
    #[error("invalid ZK snapshot state: {0}")]
    ZkSnapshot(ivm::VMError),
    /// The world-state AXT policy snapshot is not canonical.
    #[error("invalid AXT policy snapshot: {0}")]
    AxtPolicySnapshot(AxtPolicySnapshotValidationError),
}

/// Marker query slot for hosts that do not run queries.
#[derive(Default, Copy, Clone)]
pub struct NoQueryState;

/// Deterministic maximum number of active `CALL_CONTRACT` child frames.
const MAX_NESTED_CONTRACT_CALL_DEPTH: usize = 32;

/// Slot storing a live queryable state reference for a host run.
pub struct QueryStateSlot<QRef> {
    state: Option<QRef>,
}

impl<QRef> Default for QueryStateSlot<QRef> {
    fn default() -> Self {
        Self { state: None }
    }
}

/// Borrowed query-state reference used during IVM query syscalls.
#[derive(Copy, Clone)]
pub enum QueryStateRef<'block, 'tx, 'state> {
    /// Query against a state view snapshot.
    View(&'block StateView<'state>),
    /// Query against a lightweight state query snapshot.
    QueryView(&'block StateQueryView<'state>),
    /// Query against a state block snapshot.
    Block(&'block StateBlock<'state>),
    /// Query against a state transaction snapshot.
    Transaction(&'block StateTransaction<'tx, 'state>),
}

/// Adapter for state containers that can serve IVM queries.
pub trait QueryStateSource {
    /// Query-state reference type for a given borrow lifetime.
    type Ref<'a>: Copy + QueryStateExecute + QueryStateRefOps + 'a
    where
        Self: 'a;
    /// Borrow the state as a query-state reference.
    fn as_query_state_ref(&self) -> Self::Ref<'_>;

    /// Current block-height hint for sysvar exposure, when available.
    fn block_height_hint(&self) -> Option<u64> {
        None
    }
}

impl<'state> QueryStateSource for StateView<'state> {
    type Ref<'a>
        = QueryStateRef<'a, 'state, 'state>
    where
        Self: 'a;

    fn as_query_state_ref(&self) -> Self::Ref<'_> {
        QueryStateRef::View(self)
    }

    fn block_height_hint(&self) -> Option<u64> {
        Some(u64::try_from(self.height()).unwrap_or(u64::MAX))
    }
}

impl<'state> QueryStateSource for StateQueryView<'state> {
    type Ref<'a>
        = QueryStateRef<'a, 'state, 'state>
    where
        Self: 'a;

    fn as_query_state_ref(&self) -> Self::Ref<'_> {
        QueryStateRef::QueryView(self)
    }

    fn block_height_hint(&self) -> Option<u64> {
        Some(u64::try_from(self.height()).unwrap_or(u64::MAX))
    }
}

impl<'state> QueryStateSource for StateBlock<'state> {
    type Ref<'a>
        = QueryStateRef<'a, 'state, 'state>
    where
        Self: 'a;

    fn as_query_state_ref(&self) -> Self::Ref<'_> {
        QueryStateRef::Block(self)
    }

    fn block_height_hint(&self) -> Option<u64> {
        Some(u64::try_from(self.height()).unwrap_or(u64::MAX))
    }
}

impl<'block, 'state> QueryStateSource for StateTransaction<'block, 'state>
where
    'state: 'block,
{
    type Ref<'a>
        = QueryStateRef<'a, 'block, 'state>
    where
        Self: 'a;

    fn as_query_state_ref(&self) -> Self::Ref<'_> {
        QueryStateRef::Transaction(self)
    }

    fn block_height_hint(&self) -> Option<u64> {
        Some(self.block_height())
    }
}

/// Execute a query against a concrete state reference.
pub trait QueryStateExecute {
    /// Execute a query request for the provided authority.
    ///
    /// Returns the query response and processed item count or a VM error.
    ///
    /// # Errors
    ///
    /// Returns an [`ivm::VMError`] if the query cannot be executed or fails validation.
    fn execute_query(
        self,
        authority: &AccountId,
        request: QueryRequest,
    ) -> Result<QueryExecutionResult, ivm::VMError>
    where
        Self: Sized;

    /// Execute a query request with a deterministic item-and-byte budget.
    ///
    /// Returns the query response and processed item count or a VM error.
    ///
    /// # Errors
    ///
    /// Returns an [`ivm::VMError`] if the query cannot be executed or fails validation.
    fn execute_query_with_budget(
        self,
        authority: &AccountId,
        request: QueryRequest,
        budget: Option<QueryExecutionBudget>,
    ) -> Result<QueryExecutionResult, ivm::VMError>
    where
        Self: Sized;

    /// Execute one singular query while representing a missing entity as
    /// `None` instead of a VM failure.
    ///
    /// # Errors
    ///
    /// Returns an [`ivm::VMError`] for permission failures, malformed queries,
    /// and execution failures other than an absent entity.
    fn execute_optional_singular_query(
        self,
        authority: &AccountId,
        request: QueryRequest,
        budget: Option<QueryExecutionBudget>,
    ) -> Result<(Option<SingularQueryOutputBox>, QueryExecutionStats), ivm::VMError>
    where
        Self: Sized;

    /// Execute a bounded iterable query that stops after its first page and a
    /// single lookahead item.
    ///
    /// # Errors
    ///
    /// Returns an [`ivm::VMError`] if validation or execution fails.
    fn execute_bounded_query_with_budget(
        self,
        authority: &AccountId,
        request: QueryRequest,
        budget: Option<QueryExecutionBudget>,
    ) -> Result<QueryExecutionResult, ivm::VMError>
    where
        Self: Sized;
}

impl QueryStateExecute for QueryStateRef<'_, '_, '_> {
    fn execute_query(
        self,
        authority: &AccountId,
        request: QueryRequest,
    ) -> Result<QueryExecutionResult, ivm::VMError> {
        QueryStateRef::execute_query(self, authority, request)
    }

    fn execute_query_with_budget(
        self,
        authority: &AccountId,
        request: QueryRequest,
        budget: Option<QueryExecutionBudget>,
    ) -> Result<QueryExecutionResult, ivm::VMError> {
        QueryStateRef::execute_query_with_budget(self, authority, request, budget)
    }

    fn execute_optional_singular_query(
        self,
        authority: &AccountId,
        request: QueryRequest,
        budget: Option<QueryExecutionBudget>,
    ) -> Result<(Option<SingularQueryOutputBox>, QueryExecutionStats), ivm::VMError> {
        QueryStateRef::execute_optional_singular_query(self, authority, request, budget)
    }

    fn execute_bounded_query_with_budget(
        self,
        authority: &AccountId,
        request: QueryRequest,
        budget: Option<QueryExecutionBudget>,
    ) -> Result<QueryExecutionResult, ivm::VMError> {
        QueryStateRef::execute_bounded_query_with_budget(self, authority, request, budget)
    }
}

/// Query-state access shim for host types that may or may not carry a state reference.
pub trait QueryStateAccess {
    /// Query-state reference type for a given borrow lifetime.
    type Ref<'a>: QueryStateExecute + QueryStateRefOps
    where
        Self: 'a;

    /// Fetch the configured query-state reference, if any.
    fn get(&self) -> Option<Self::Ref<'_>>;
}

impl QueryStateAccess for NoQueryState {
    type Ref<'a>
        = QueryStateRef<'a, 'a, 'a>
    where
        Self: 'a;

    fn get(&self) -> Option<Self::Ref<'_>> {
        None
    }
}

impl<QRef> QueryStateAccess for QueryStateSlot<QRef>
where
    QRef: Copy + QueryStateExecute + QueryStateRefOps,
{
    type Ref<'a>
        = QRef
    where
        Self: 'a;

    fn get(&self) -> Option<Self::Ref<'_>> {
        self.state
    }
}

fn map_query_validation_error(error: &ValidationFail) -> ivm::VMError {
    match error {
        ValidationFail::NotPermitted(_) => ivm::VMError::PermissionDenied,
        _ => ivm::VMError::DecodeError,
    }
}

fn map_validation_fail(error: &ValidationFail) -> ivm::VMError {
    match error {
        ValidationFail::NotPermitted(_) => ivm::VMError::PermissionDenied,
        _ => ivm::VMError::DecodeError,
    }
}

fn map_query_execution_error(error: &QueryExecutionFail) -> ivm::VMError {
    match error {
        QueryExecutionFail::GasBudgetExceeded => ivm::VMError::OutOfGas,
        _ => ivm::VMError::DecodeError,
    }
}

/// Query response plus processed item count for gas accounting.
#[derive(Debug)]
pub struct QueryExecutionResult {
    /// Query response payload.
    pub response: QueryResponse,
    /// Number of items processed during query execution.
    pub processed_items: u64,
    /// Encoded bytes traversed or returned during query execution.
    pub processed_bytes: u64,
}

struct HostQueryValidator<'a, R: StateReadOnly> {
    authority: &'a AccountId,
    state: &'a R,
}

impl<R: StateReadOnly> IvmQueryValidator for HostQueryValidator<'_, R> {
    fn authority(&self) -> &AccountId {
        self.authority
    }

    fn validate_query(
        &mut self,
        authority: &AccountId,
        query: &QueryRequest,
    ) -> Result<(), ValidationFail> {
        self.state
            .world()
            .executor()
            .validate_query(self.state, authority, query)
    }
}

fn is_missing_query_error(error: &QueryExecutionFail) -> bool {
    matches!(
        error,
        QueryExecutionFail::Find(_) | QueryExecutionFail::NotFound
    )
}

fn execute_query_on_state_with_count_mode<R: StateReadOnly>(
    state: &R,
    authority: &AccountId,
    request: QueryRequest,
    budget: Option<QueryExecutionBudget>,
    count_mode: QueryCountMode,
) -> Result<QueryExecutionResult, ivm::VMError> {
    let mut validator = HostQueryValidator { authority, state };
    let limits = match count_mode {
        QueryCountMode::Exact => QueryLimits::from_pipeline(state.pipeline()),
        QueryCountMode::Bounded => QueryLimits::new(QUERY_PAGE_CAPACITY_V1 as u64),
    }
    .with_count_mode(count_mode);
    let validated = ValidQueryRequest::validate_for_ivm(request, &mut validator, limits)
        .map_err(|err| map_query_validation_error(&err))?;
    let (response, stats) = validated
        .execute_ephemeral_with_stats(state.query_handle(), state, authority, budget)
        .map_err(|err| map_query_execution_error(&err))?;
    Ok(QueryExecutionResult {
        response,
        processed_items: stats.processed_items(),
        processed_bytes: stats.processed_bytes(),
    })
}

fn execute_query_on_state_with_budget<R: StateReadOnly>(
    state: &R,
    authority: &AccountId,
    request: QueryRequest,
    budget: Option<QueryExecutionBudget>,
) -> Result<QueryExecutionResult, ivm::VMError> {
    execute_query_on_state_with_count_mode(state, authority, request, budget, QueryCountMode::Exact)
}

fn execute_bounded_query_on_state_with_budget<R: StateReadOnly>(
    state: &R,
    authority: &AccountId,
    request: QueryRequest,
    budget: Option<QueryExecutionBudget>,
) -> Result<QueryExecutionResult, ivm::VMError> {
    execute_query_on_state_with_count_mode(
        state,
        authority,
        request,
        budget,
        QueryCountMode::Bounded,
    )
}

fn execute_optional_singular_query_on_state<R: StateReadOnly>(
    state: &R,
    authority: &AccountId,
    request: QueryRequest,
    budget: Option<QueryExecutionBudget>,
) -> Result<(Option<SingularQueryOutputBox>, QueryExecutionStats), ivm::VMError> {
    if !matches!(request, QueryRequest::Singular(_)) {
        return Err(ivm::VMError::DecodeError);
    }
    let mut validator = HostQueryValidator { authority, state };
    let limits = QueryLimits::from_pipeline(state.pipeline());
    let validated = match ValidQueryRequest::validate_for_ivm(request, &mut validator, limits) {
        Ok(validated) => validated,
        Err(ValidationFail::QueryFailed(error)) if is_missing_query_error(&error) => {
            return Ok((None, QueryExecutionStats::default()));
        }
        Err(error) => return Err(map_query_validation_error(&error)),
    };
    match validated.execute_ephemeral_with_stats(state.query_handle(), state, authority, budget) {
        Ok((QueryResponse::Singular(output), stats)) => Ok((Some(output), stats)),
        Ok((QueryResponse::Iterable(_), _)) => Err(ivm::VMError::DecodeError),
        Err(error) if is_missing_query_error(&error) => Ok((None, QueryExecutionStats::default())),
        Err(error) => Err(map_query_execution_error(&error)),
    }
}

#[derive(Copy, Clone)]
struct QueryGasContext {
    base: u64,
    per_item: u64,
    offset_items: u64,
}

impl QueryGasContext {
    fn singular() -> Self {
        Self {
            base: CoreHostImpl::<NoQueryState>::QUERY_GAS_BASE_SINGULAR,
            per_item: CoreHostImpl::<NoQueryState>::QUERY_GAS_PER_ITEM,
            offset_items: 0,
        }
    }

    fn from_request(request: &QueryRequest) -> Self {
        let sort_requested = CoreHostImpl::<NoQueryState>::query_sort_requested(request);
        let base = match request {
            QueryRequest::Singular(_) => CoreHostImpl::<NoQueryState>::QUERY_GAS_BASE_SINGULAR,
            QueryRequest::Start(_) | QueryRequest::Continue(_) => {
                CoreHostImpl::<NoQueryState>::QUERY_GAS_BASE_ITERABLE
            }
        };
        let per_item = if sort_requested {
            CoreHostImpl::<NoQueryState>::QUERY_GAS_PER_ITEM
                .saturating_mul(CoreHostImpl::<NoQueryState>::QUERY_GAS_SORT_MULTIPLIER)
        } else {
            CoreHostImpl::<NoQueryState>::QUERY_GAS_PER_ITEM
        };
        let offset_items = if sort_requested {
            0
        } else {
            CoreHostImpl::<NoQueryState>::query_offset_items(request)
        };
        Self {
            base,
            per_item,
            offset_items,
        }
    }
}

enum ContractInstanceLookup {
    Address(ContractAddress),
    Alias(ContractAlias),
}

impl<'tx, 'state> QueryStateRef<'_, 'tx, 'state>
where
    'state: 'tx,
{
    fn execute_query(
        self,
        authority: &AccountId,
        request: QueryRequest,
    ) -> Result<QueryExecutionResult, ivm::VMError> {
        self.execute_query_with_budget(authority, request, None)
    }

    fn execute_query_with_budget(
        self,
        authority: &AccountId,
        request: QueryRequest,
        budget: Option<QueryExecutionBudget>,
    ) -> Result<QueryExecutionResult, ivm::VMError> {
        match self {
            QueryStateRef::View(view) => {
                execute_query_on_state_with_budget(view, authority, request, budget)
            }
            QueryStateRef::QueryView(view) => {
                execute_query_on_state_with_budget(view, authority, request, budget)
            }
            QueryStateRef::Block(block) => {
                execute_query_on_state_with_budget(block, authority, request, budget)
            }
            QueryStateRef::Transaction(tx) => {
                execute_query_on_state_with_budget(tx, authority, request, budget)
            }
        }
    }

    fn execute_optional_singular_query(
        self,
        authority: &AccountId,
        request: QueryRequest,
        budget: Option<QueryExecutionBudget>,
    ) -> Result<(Option<SingularQueryOutputBox>, QueryExecutionStats), ivm::VMError> {
        match self {
            QueryStateRef::View(view) => {
                execute_optional_singular_query_on_state(view, authority, request, budget)
            }
            QueryStateRef::QueryView(view) => {
                execute_optional_singular_query_on_state(view, authority, request, budget)
            }
            QueryStateRef::Block(block) => {
                execute_optional_singular_query_on_state(block, authority, request, budget)
            }
            QueryStateRef::Transaction(tx) => {
                execute_optional_singular_query_on_state(tx, authority, request, budget)
            }
        }
    }

    fn execute_bounded_query_with_budget(
        self,
        authority: &AccountId,
        request: QueryRequest,
        budget: Option<QueryExecutionBudget>,
    ) -> Result<QueryExecutionResult, ivm::VMError> {
        match self {
            QueryStateRef::View(view) => {
                execute_bounded_query_on_state_with_budget(view, authority, request, budget)
            }
            QueryStateRef::QueryView(view) => {
                execute_bounded_query_on_state_with_budget(view, authority, request, budget)
            }
            QueryStateRef::Block(block) => {
                execute_bounded_query_on_state_with_budget(block, authority, request, budget)
            }
            QueryStateRef::Transaction(tx) => {
                execute_bounded_query_on_state_with_budget(tx, authority, request, budget)
            }
        }
    }
}

/// Resolved subscription state and billing inputs for the trigger currently being billed.
pub struct SubscriptionContext {
    executable: Executable,
    authority: AccountId,
    trigger_metadata: Metadata,
    subscription_nft_id: NftId,
    subscription_state: SubscriptionState,
    plan: SubscriptionPlan,
    charge_asset_def: AssetDefinition,
    subscriber_balance: Quantity,
    nft_owner: AccountId,
}

/// Helpers for accessing subscription data through a query-state reference.
pub trait QueryStateRefOps {
    /// Return the governed smart-contract heap ceiling in bytes.
    fn smart_contract_heap_limit(&self) -> u64;

    /// Parse and canonicalize an account alias literal using the current dataspace catalog.
    ///
    /// # Errors
    ///
    /// Returns an [`ivm::VMError`] if the alias literal is invalid.
    fn parse_account_alias(&self, alias_literal: &str) -> Result<AccountAlias, ivm::VMError>;
    /// Resolve a stable account alias to the current backing account id.
    ///
    /// # Errors
    ///
    /// Returns an [`ivm::VMError`] if the alias is missing or resolves ambiguously.
    fn resolve_account_alias(
        &self,
        authority: &AccountId,
        alias: &str,
    ) -> Result<AccountId, ivm::VMError>;
    /// Load an asset definition's balance-scope policy.
    ///
    /// # Errors
    ///
    /// Returns an [`ivm::VMError`] if the asset definition is missing.
    fn asset_balance_policy(
        &self,
        definition_id: &AssetDefinitionId,
    ) -> Result<AssetBalancePolicy, ivm::VMError>;
    /// Resolve the source balance scope for a legacy transfer-v1 syscall.
    ///
    /// # Errors
    ///
    /// Returns an [`ivm::VMError`] if the asset definition is missing or a
    /// dataspace-restricted definition cannot be mapped to its home dataspace.
    fn legacy_transfer_v1_source_scope(
        &self,
        definition_id: &AssetDefinitionId,
    ) -> Result<AssetBalanceScope, ivm::VMError>;
    /// Load a named parameter from the current parameter set.
    ///
    /// # Errors
    ///
    /// Returns an [`ivm::VMError`] if the parameter name is unknown.
    fn parameter_by_name(&self, name: &Name) -> Result<Parameter, ivm::VMError>;
    /// Load a contract instance by canonical contract address.
    ///
    /// # Errors
    ///
    /// Returns an [`ivm::VMError`] if the instance binding is missing.
    fn contract_instance_by_address(
        &self,
        contract_address: &ContractAddress,
    ) -> Result<ContractInstance, ivm::VMError>;
    /// Load a contract instance by stable contract alias.
    ///
    /// # Errors
    ///
    /// Returns an [`ivm::VMError`] if the alias or instance binding is missing.
    fn contract_instance_by_alias(
        &self,
        alias: &ContractAlias,
    ) -> Result<ContractInstance, ivm::VMError>;
    /// Resolve an authenticated contract identity, runtime subject, and artifact length without
    /// copying its manifest or bytecode.
    fn bound_contract_dispatch_identity_by_address(
        &self,
        contract_address: &ContractAddress,
    ) -> Option<(
        crate::smartcontracts::code::BoundContractIdentity,
        AccountId,
        usize,
    )>;
    /// Prepare a content-addressed cache miss while borrowing deployed bytecode in place.
    fn prepare_contract_cache_miss(
        &self,
        cache: &PreparedContractCache,
        code_hash: Hash,
    ) -> Result<Arc<ivm::PreparedContract>, ivm::VMError>;
    /// Resolve subscription context for a trigger identifier.
    ///
    /// # Errors
    ///
    /// Returns an [`ivm::VMError`] if the trigger or subscription metadata cannot be resolved.
    fn subscription_context_for_trigger(
        &self,
        trigger_id: &TriggerId,
    ) -> Result<SubscriptionContext, ivm::VMError>;
    /// Load subscription state from a subscription NFT.
    ///
    /// # Errors
    ///
    /// Returns an [`ivm::VMError`] if the subscription state is missing or invalid.
    fn subscription_state_for_nft(&self, nft_id: &NftId)
    -> Result<SubscriptionState, ivm::VMError>;
    /// Load a subscription plan from its asset definition metadata.
    ///
    /// # Errors
    ///
    /// Returns an [`ivm::VMError`] if the plan metadata cannot be decoded.
    fn subscription_plan(
        &self,
        plan_id: &AssetDefinitionId,
    ) -> Result<SubscriptionPlan, ivm::VMError>;
    /// Load deployed bytecode by its canonical complete-artifact hash.
    ///
    /// Nested dispatch calls this only after a prepared-artifact cache miss;
    /// warm calls therefore avoid cloning the stored byte vector.
    fn contract_code_bytes(&self, code_hash: &Hash) -> Option<Vec<u8>>;
    /// Enforce manifest entrypoint permission metadata against the current world snapshot.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationFail`] when the authority is missing or lacks the
    /// named entrypoint permission.
    fn enforce_named_contract_entrypoint_permission(
        &self,
        authority: &AccountId,
        contract_address: &ContractAddress,
        entrypoint: &str,
        permission: Option<&str>,
    ) -> Result<(), ValidationFail>;
    /// Validate that a nested target is not awaiting a lifecycle hook.
    ///
    /// # Errors
    /// Returns [`ValidationFail`] when the live binding changed or `hajimari`/`始まり` or
    /// `kaizen`/`改善` is still pending.
    fn ensure_contract_entrypoint_lifecycle(
        &self,
        contract_address: &ContractAddress,
        code_hash: Hash,
        kind: iroha_data_model::smart_contract::manifest::EntryPointKind,
    ) -> Result<(), ValidationFail>;
    /// Load durable smart-contract state by canonical key.
    fn durable_state_get(&self, key: &StatePath) -> Option<Vec<u8>>;
    /// Check durable smart-contract state without cloning the stored value.
    fn durable_state_contains(&self, key: &StatePath) -> bool;
    /// Read the payload length of durable smart-contract state without cloning it.
    ///
    /// # Errors
    ///
    /// Returns [`ivm::VMError::NoritoInvalid`] when the stored TLV has an
    /// unexpected pointer type.
    fn durable_state_payload_len(&self, key: &StatePath) -> Result<Option<usize>, ivm::VMError>;
    /// Visit durable-state keys whose text begins with `prefix`, in canonical order.
    ///
    /// Implementations must start at the prefix's ordered lower bound and stop
    /// when keys cease to share it; callers perform the stricter path-segment
    /// check. Values are never visited or cloned.
    ///
    /// # Errors
    ///
    /// Propagates an error returned by `visitor`.
    fn visit_durable_state_keys_with_text_prefix(
        &self,
        prefix: &str,
        visitor: &mut dyn FnMut(&StatePath) -> Result<(), ivm::VMError>,
    ) -> Result<(), ivm::VMError>;
}

fn durable_state_payload_len(stored: &[u8]) -> Result<usize, ivm::VMError> {
    ivm::host::validate_state_value_payload_len(stored.len())?;
    Ok(stored.len())
}

struct LocalDurableStateMerge<'a> {
    base: std::iter::Peekable<std::collections::btree_map::Range<'a, StatePath, Vec<u8>>>,
    overlay:
        std::iter::Peekable<std::collections::btree_map::Range<'a, StatePath, Option<Vec<u8>>>>,
}

impl<'a> LocalDurableStateMerge<'a> {
    fn new(
        base: &'a BTreeMap<StatePath, Vec<u8>>,
        overlay: &'a BTreeMap<StatePath, Option<Vec<u8>>>,
        prefix: &str,
    ) -> Self {
        Self {
            base: base
                .range::<str, _>((Bound::Included(prefix), Bound::Unbounded))
                .peekable(),
            overlay: overlay
                .range::<str, _>((Bound::Included(prefix), Bound::Unbounded))
                .peekable(),
        }
    }

    fn peek_key(&mut self) -> Option<&'a StatePath> {
        match (self.base.peek(), self.overlay.peek()) {
            (Some((base, _)), Some((overlay, _))) => {
                Some(if *base <= *overlay { *base } else { *overlay })
            }
            (Some((base, _)), None) => Some(*base),
            (None, Some((overlay, _))) => Some(*overlay),
            (None, None) => None,
        }
    }

    fn next(&mut self) -> Option<(&'a StatePath, bool)> {
        let ordering = match (self.base.peek(), self.overlay.peek()) {
            (Some((base, _)), Some((overlay, _))) => base.cmp(overlay),
            (Some(_), None) => core::cmp::Ordering::Less,
            (None, Some(_)) => core::cmp::Ordering::Greater,
            (None, None) => return None,
        };
        match ordering {
            core::cmp::Ordering::Less => {
                let (key, _) = self.base.next().expect("peeked base entry");
                Some((key, true))
            }
            core::cmp::Ordering::Greater => {
                let (key, value) = self.overlay.next().expect("peeked overlay entry");
                Some((key, value.is_some()))
            }
            core::cmp::Ordering::Equal => {
                let (key, _) = self.base.next().expect("peeked base entry");
                let (_, value) = self.overlay.next().expect("peeked overlay entry");
                Some((key, value.is_some()))
            }
        }
    }

    fn next_before(&mut self, upper: &StatePath) -> Option<(&'a StatePath, bool)> {
        (self.peek_key()? < upper).then(|| self.next()).flatten()
    }

    fn take_equal(&mut self, key: &StatePath) -> Option<bool> {
        (self.peek_key()? == key)
            .then(|| self.next().map(|(_, present)| present))
            .flatten()
    }
}

fn visit_merged_durable_state_keys(
    base: &BTreeMap<StatePath, Vec<u8>>,
    overlay: &BTreeMap<StatePath, Option<Vec<u8>>>,
    physical_prefix: &str,
    visit_live: impl FnOnce(
        &mut dyn FnMut(&StatePath) -> Result<(), ivm::VMError>,
    ) -> Result<(), ivm::VMError>,
    emit: &mut dyn FnMut(&StatePath, bool) -> Result<(), ivm::VMError>,
) -> Result<(), ivm::VMError> {
    let mut local = LocalDurableStateMerge::new(base, overlay, physical_prefix);
    let mut previous_live = String::new();
    let mut saw_live = false;
    let mut merge_live = |live_key: &StatePath| -> Result<(), ivm::VMError> {
        if !live_key.as_ref().starts_with(physical_prefix) {
            return Err(ivm::VMError::NoritoInvalid);
        }
        if saw_live && previous_live.as_str() >= live_key.as_ref() {
            return Err(ivm::VMError::NoritoInvalid);
        }
        while let Some((key, present)) = local.next_before(live_key) {
            if !key.as_ref().starts_with(physical_prefix) {
                return Err(ivm::VMError::NoritoInvalid);
            }
            emit(key, present)?;
        }
        let present = local.take_equal(live_key).unwrap_or(true);
        emit(live_key, present)?;
        previous_live.clear();
        previous_live.push_str(live_key.as_ref());
        saw_live = true;
        Ok(())
    };
    visit_live(&mut merge_live)?;
    drop(merge_live);
    while let Some((key, present)) = local.next() {
        if !key.as_ref().starts_with(physical_prefix) {
            break;
        }
        emit(key, present)?;
    }
    Ok(())
}

#[cfg(test)]
mod durable_state_merge_tests {
    use iroha_data_model::state_path::MAX_STATE_PATH_BYTES;
    use iroha_test_samples::ALICE_ID;

    use super::*;

    fn state_path(value: &str) -> StatePath {
        value.parse().expect("durable-state test path")
    }

    #[test]
    fn streaming_merge_applies_overlay_precedence_and_canonical_interleaving() {
        let base = BTreeMap::from([
            (state_path("state/b"), vec![1]),
            (state_path("state/d"), vec![1]),
            (state_path("state/f"), vec![1]),
        ]);
        let overlay = BTreeMap::from([
            (state_path("state/b"), Some(vec![2])),
            (state_path("state/c"), Some(vec![2])),
            (state_path("state/d"), None),
            (state_path("state/e"), Some(vec![2])),
        ]);
        let live = [
            state_path("state/a"),
            state_path("state/b"),
            state_path("state/d"),
            state_path("state/g"),
        ];
        let mut emitted = Vec::new();

        visit_merged_durable_state_keys(
            &base,
            &overlay,
            "state/",
            |visitor| live.iter().try_for_each(visitor),
            &mut |key, present| {
                emitted.push((key.to_string(), present));
                Ok(())
            },
        )
        .expect("merge ordered sources");

        assert_eq!(
            emitted,
            [
                ("state/a".to_owned(), true),
                ("state/b".to_owned(), true),
                ("state/c".to_owned(), true),
                ("state/d".to_owned(), false),
                ("state/e".to_owned(), true),
                ("state/f".to_owned(), true),
                ("state/g".to_owned(), true),
            ]
        );
    }

    #[test]
    fn streaming_merge_rejects_nonmonotonic_or_out_of_prefix_live_visitors() {
        let base = BTreeMap::new();
        let overlay = BTreeMap::new();
        for live in [
            vec![state_path("state/b"), state_path("state/a")],
            vec![state_path("state/a"), state_path("other/a")],
        ] {
            assert_eq!(
                visit_merged_durable_state_keys(
                    &base,
                    &overlay,
                    "state/",
                    |visitor| live.iter().try_for_each(visitor),
                    &mut |_, _| Ok(()),
                ),
                Err(ivm::VMError::NoritoInvalid)
            );
        }
    }

    #[test]
    fn production_collection_honors_offset_zero_limit_and_tombstones() {
        let mut host = CoreHost::new(ALICE_ID.clone());
        host.durable_state_base = BTreeMap::from([
            (state_path("state/a"), vec![1]),
            (state_path("state/b"), vec![1]),
        ]);
        host.durable_state_overlay = BTreeMap::from([
            (state_path("state/b"), None),
            (state_path("state/c"), Some(vec![3])),
        ]);
        let prefix = state_path("state");
        let path_len = norito::to_bytes(&prefix).expect("encode prefix").len();
        let vm = IVM::new(u64::MAX);

        let (selected, total, _) = host
            .collect_durable_state_keys(&vm, &prefix, path_len, 1, 1)
            .expect("collect offset window");
        assert_eq!(selected, [state_path("state/c")]);
        assert_eq!(total, 2);

        let (selected, total, _) = host
            .collect_durable_state_keys(&vm, &prefix, path_len, u64::MAX, 0)
            .expect("count without materializing a page");
        assert!(selected.is_empty());
        assert_eq!(total, 2);
    }

    #[test]
    fn exact_state_path_storage_bound_remains_scannable() {
        let mut host = CoreHost::new(ALICE_ID.clone());
        let stem = "state/";
        let maximum = state_path(&format!(
            "{stem}{}",
            "x".repeat(MAX_STATE_PATH_BYTES - stem.len())
        ));
        assert_eq!(maximum.as_ref().len(), MAX_STATE_PATH_BYTES);
        assert!(
            format!("{maximum}x").parse::<StatePath>().is_err(),
            "StatePath must reject a key beyond its UTF-8 byte ceiling"
        );
        host.durable_state_base.insert(maximum, vec![1]);
        let prefix = state_path("state");
        let path_len = norito::to_bytes(&prefix).expect("encode prefix").len();
        let vm = IVM::new(u64::MAX);

        let (selected, total, _) = host
            .collect_durable_state_keys(&vm, &prefix, path_len, u64::MAX, 0)
            .expect("the exact StatePath ceiling remains a valid scan candidate");
        assert!(selected.is_empty());
        assert_eq!(total, 1);
    }

    #[test]
    fn maximum_name_base_and_four_kibibyte_map_key_roundtrip_through_core_storage() {
        let base: Name = "b"
            .repeat(ivm::syscalls::STATE_MAP_MAX_BASE_BYTES)
            .parse()
            .expect("maximum Name base");
        let key = vec![0xa5; ivm::syscalls::STATE_MAP_MAX_KEY_BYTES];
        let path = ivm::host::canonical_state_map_path(&base, &key).expect("maximum StateMap path");
        assert_eq!(
            path.as_ref().len(),
            ivm::syscalls::STATE_MAP_MAX_BASE_BYTES
                + 1
                + 2 * ivm::syscalls::STATE_MAP_MAX_KEY_BYTES
        );

        let mut host = CoreHost::new(ALICE_ID.clone());
        host.durable_state_base.insert(path.clone(), vec![1]);
        let prefix = StatePath::from(&base);
        let path_len = norito::to_bytes(&prefix).expect("encode map prefix").len();
        let vm = IVM::new(u64::MAX);
        let (selected, total, _) = host
            .collect_durable_state_keys(&vm, &prefix, path_len, 0, 1)
            .expect("scan maximum StateMap path");
        assert_eq!(selected, [path]);
        assert_eq!(total, 1);
    }

    #[test]
    fn scoped_path_and_scan_reject_physical_length_overflow_before_state_access() {
        let contract = ContractAddress::derive(
            iroha_data_model::account::address::chain_discriminant(),
            &ALICE_ID,
            703,
            DataSpaceId::UNIVERSAL,
        )
        .expect("derive scoped-boundary contract");
        let mut host = CoreHost::new(ALICE_ID.clone());
        host.set_contract_runtime_context(Some(ContractRuntimeExecutionContext {
            contract_subject: contract.subject_id(),
            contract_address: contract,
            contract_alias: None,
            entrypoint: "boundary".to_owned(),
        }));
        let scope_len = host
            .durable_state_scope_prefix()
            .expect("contract context has a scope")
            .len();
        let exact = state_path(&"x".repeat(MAX_STATE_PATH_BYTES - scope_len));
        let exact_physical = host
            .scoped_durable_state_path(&exact)
            .expect("exact physical boundary is valid")
            .expect("contract path is scoped");
        assert_eq!(exact_physical.as_ref().len(), MAX_STATE_PATH_BYTES);

        let oversized = state_path(&"x".repeat(MAX_STATE_PATH_BYTES - scope_len + 1));
        assert_eq!(
            host.scoped_durable_state_path(&oversized),
            Err(ivm::VMError::NoritoInvalid)
        );
        let path_len = norito::to_bytes(&oversized)
            .expect("encode logical prefix")
            .len();
        let vm = IVM::new(u64::MAX);
        assert_eq!(
            host.collect_durable_state_keys(&vm, &oversized, path_len, 0, 1),
            Err(ivm::VMError::NoritoInvalid),
            "scans must not turn an unrepresentable physical prefix into an empty success"
        );
    }
}

fn visit_storage_keys_with_text_prefix(
    storage: &impl StorageReadOnly<StatePath, Vec<u8>>,
    prefix: &str,
    visitor: &mut dyn FnMut(&StatePath) -> Result<(), ivm::VMError>,
) -> Result<(), ivm::VMError> {
    for (key, _) in storage.range::<str>((Bound::Included(prefix), Bound::Unbounded)) {
        if !key.as_ref().starts_with(prefix) {
            break;
        }
        visitor(key)?;
    }
    Ok(())
}

impl QueryStateRefOps for QueryStateRef<'_, '_, '_> {
    fn smart_contract_heap_limit(&self) -> u64 {
        match *self {
            QueryStateRef::View(view) => view.world().parameters().smart_contract().memory().get(),
            QueryStateRef::QueryView(view) => {
                view.world().parameters().smart_contract().memory().get()
            }
            QueryStateRef::Block(block) => {
                block.world().parameters().smart_contract().memory().get()
            }
            QueryStateRef::Transaction(transaction) => transaction
                .world()
                .parameters()
                .smart_contract()
                .memory()
                .get(),
        }
    }

    fn parse_account_alias(&self, alias_literal: &str) -> Result<AccountAlias, ivm::VMError> {
        match *self {
            QueryStateRef::View(view) => {
                CoreHostImpl::<NoQueryState>::parse_account_alias(view, alias_literal)
            }
            QueryStateRef::QueryView(view) => {
                CoreHostImpl::<NoQueryState>::parse_account_alias(view, alias_literal)
            }
            QueryStateRef::Block(block) => {
                CoreHostImpl::<NoQueryState>::parse_account_alias(block, alias_literal)
            }
            QueryStateRef::Transaction(tx) => {
                CoreHostImpl::<NoQueryState>::parse_account_alias(tx, alias_literal)
            }
        }
    }

    fn resolve_account_alias(
        &self,
        authority: &AccountId,
        alias: &str,
    ) -> Result<AccountId, ivm::VMError> {
        match *self {
            QueryStateRef::View(view) => {
                CoreHostImpl::<NoQueryState>::resolve_account_alias(view, authority, alias)
            }
            QueryStateRef::QueryView(view) => {
                CoreHostImpl::<NoQueryState>::resolve_account_alias(view, authority, alias)
            }
            QueryStateRef::Block(block) => {
                CoreHostImpl::<NoQueryState>::resolve_account_alias(block, authority, alias)
            }
            QueryStateRef::Transaction(tx) => {
                CoreHostImpl::<NoQueryState>::resolve_account_alias(tx, authority, alias)
            }
        }
    }

    fn asset_balance_policy(
        &self,
        definition_id: &AssetDefinitionId,
    ) -> Result<AssetBalancePolicy, ivm::VMError> {
        match *self {
            QueryStateRef::View(view) => view
                .world()
                .asset_definition(definition_id)
                .map(|definition| definition.balance_scope_policy())
                .map_err(|_| ivm::VMError::DecodeError),
            QueryStateRef::QueryView(view) => view
                .world()
                .asset_definition(definition_id)
                .map(|definition| definition.balance_scope_policy())
                .map_err(|_| ivm::VMError::DecodeError),
            QueryStateRef::Block(block) => block
                .world()
                .asset_definition(definition_id)
                .map(|definition| definition.balance_scope_policy())
                .map_err(|_| ivm::VMError::DecodeError),
            QueryStateRef::Transaction(tx) => tx
                .world()
                .asset_definition(definition_id)
                .map(|definition| definition.balance_scope_policy())
                .map_err(|_| ivm::VMError::DecodeError),
        }
    }

    fn legacy_transfer_v1_source_scope(
        &self,
        definition_id: &AssetDefinitionId,
    ) -> Result<AssetBalanceScope, ivm::VMError> {
        match *self {
            QueryStateRef::View(view) => legacy_transfer_v1_source_scope_for_world(
                view.world(),
                &view.nexus.dataspace_catalog,
                definition_id,
            ),
            QueryStateRef::QueryView(view) => legacy_transfer_v1_source_scope_for_world(
                view.world(),
                &view.nexus.dataspace_catalog,
                definition_id,
            ),
            QueryStateRef::Block(block) => legacy_transfer_v1_source_scope_for_world(
                block.world(),
                &block.nexus.dataspace_catalog,
                definition_id,
            ),
            QueryStateRef::Transaction(tx) => legacy_transfer_v1_source_scope_for_world(
                tx.world(),
                &tx.nexus.dataspace_catalog,
                definition_id,
            ),
        }
    }

    fn parameter_by_name(&self, name: &Name) -> Result<Parameter, ivm::VMError> {
        match *self {
            QueryStateRef::View(view) => {
                CoreHostImpl::<NoQueryState>::parameter_by_name(view, name)
            }
            QueryStateRef::QueryView(view) => {
                CoreHostImpl::<NoQueryState>::parameter_by_name(view, name)
            }
            QueryStateRef::Block(block) => {
                CoreHostImpl::<NoQueryState>::parameter_by_name(block, name)
            }
            QueryStateRef::Transaction(tx) => {
                CoreHostImpl::<NoQueryState>::parameter_by_name(tx, name)
            }
        }
    }

    fn contract_instance_by_address(
        &self,
        contract_address: &ContractAddress,
    ) -> Result<ContractInstance, ivm::VMError> {
        match *self {
            QueryStateRef::View(view) => {
                CoreHostImpl::<NoQueryState>::contract_instance_by_address(view, contract_address)
            }
            QueryStateRef::QueryView(view) => {
                CoreHostImpl::<NoQueryState>::contract_instance_by_address(view, contract_address)
            }
            QueryStateRef::Block(block) => {
                CoreHostImpl::<NoQueryState>::contract_instance_by_address(block, contract_address)
            }
            QueryStateRef::Transaction(tx) => {
                CoreHostImpl::<NoQueryState>::contract_instance_by_address(tx, contract_address)
            }
        }
    }

    fn contract_instance_by_alias(
        &self,
        alias: &ContractAlias,
    ) -> Result<ContractInstance, ivm::VMError> {
        match *self {
            QueryStateRef::View(view) => {
                CoreHostImpl::<NoQueryState>::contract_instance_by_alias(view, alias)
            }
            QueryStateRef::QueryView(view) => {
                CoreHostImpl::<NoQueryState>::contract_instance_by_alias(view, alias)
            }
            QueryStateRef::Block(block) => {
                CoreHostImpl::<NoQueryState>::contract_instance_by_alias(block, alias)
            }
            QueryStateRef::Transaction(tx) => {
                CoreHostImpl::<NoQueryState>::contract_instance_by_alias(tx, alias)
            }
        }
    }

    fn bound_contract_dispatch_identity_by_address(
        &self,
        contract_address: &ContractAddress,
    ) -> Option<(
        crate::smartcontracts::code::BoundContractIdentity,
        AccountId,
        usize,
    )> {
        match *self {
            QueryStateRef::View(view) => {
                CoreHostImpl::<NoQueryState>::bound_contract_dispatch_identity(
                    view,
                    contract_address,
                )
            }
            QueryStateRef::QueryView(view) => {
                CoreHostImpl::<NoQueryState>::bound_contract_dispatch_identity(
                    view,
                    contract_address,
                )
            }
            QueryStateRef::Block(block) => {
                CoreHostImpl::<NoQueryState>::bound_contract_dispatch_identity(
                    block,
                    contract_address,
                )
            }
            QueryStateRef::Transaction(tx) => {
                CoreHostImpl::<NoQueryState>::bound_contract_dispatch_identity(tx, contract_address)
            }
        }
    }

    fn prepare_contract_cache_miss(
        &self,
        cache: &PreparedContractCache,
        code_hash: Hash,
    ) -> Result<Arc<ivm::PreparedContract>, ivm::VMError> {
        let prepared = match *self {
            QueryStateRef::View(view) => {
                crate::smartcontracts::code::with_code_bytes(view, &code_hash, |bytes| {
                    cache.get_or_prepare(code_hash, bytes)
                })
            }
            QueryStateRef::QueryView(view) => {
                crate::smartcontracts::code::with_code_bytes(view, &code_hash, |bytes| {
                    cache.get_or_prepare(code_hash, bytes)
                })
            }
            QueryStateRef::Block(block) => {
                crate::smartcontracts::code::with_code_bytes(block, &code_hash, |bytes| {
                    cache.get_or_prepare(code_hash, bytes)
                })
            }
            QueryStateRef::Transaction(tx) => {
                crate::smartcontracts::code::with_code_bytes(tx, &code_hash, |bytes| {
                    cache.get_or_prepare(code_hash, bytes)
                })
            }
        };
        prepared.ok_or(ivm::VMError::PermissionDenied)?
    }

    fn subscription_context_for_trigger(
        &self,
        trigger_id: &TriggerId,
    ) -> Result<SubscriptionContext, ivm::VMError> {
        match *self {
            QueryStateRef::View(view) => {
                CoreHostImpl::<NoQueryState>::subscription_context_for_trigger(view, trigger_id)
            }
            QueryStateRef::QueryView(view) => {
                CoreHostImpl::<NoQueryState>::subscription_context_for_trigger(view, trigger_id)
            }
            QueryStateRef::Block(block) => {
                CoreHostImpl::<NoQueryState>::subscription_context_for_trigger(block, trigger_id)
            }
            QueryStateRef::Transaction(tx) => {
                CoreHostImpl::<NoQueryState>::subscription_context_for_trigger(tx, trigger_id)
            }
        }
    }

    fn subscription_state_for_nft(
        &self,
        nft_id: &NftId,
    ) -> Result<SubscriptionState, ivm::VMError> {
        match *self {
            QueryStateRef::View(view) => {
                CoreHostImpl::<NoQueryState>::subscription_state_for_nft(view, nft_id)
            }
            QueryStateRef::QueryView(view) => {
                CoreHostImpl::<NoQueryState>::subscription_state_for_nft(view, nft_id)
            }
            QueryStateRef::Block(block) => {
                CoreHostImpl::<NoQueryState>::subscription_state_for_nft(block, nft_id)
            }
            QueryStateRef::Transaction(tx) => {
                CoreHostImpl::<NoQueryState>::subscription_state_for_nft(tx, nft_id)
            }
        }
    }

    fn subscription_plan(
        &self,
        plan_id: &AssetDefinitionId,
    ) -> Result<SubscriptionPlan, ivm::VMError> {
        match *self {
            QueryStateRef::View(view) => {
                CoreHostImpl::<NoQueryState>::subscription_plan(view, plan_id)
            }
            QueryStateRef::QueryView(view) => {
                CoreHostImpl::<NoQueryState>::subscription_plan(view, plan_id)
            }
            QueryStateRef::Block(block) => {
                CoreHostImpl::<NoQueryState>::subscription_plan(block, plan_id)
            }
            QueryStateRef::Transaction(tx) => {
                CoreHostImpl::<NoQueryState>::subscription_plan(tx, plan_id)
            }
        }
    }

    fn contract_code_bytes(&self, code_hash: &Hash) -> Option<Vec<u8>> {
        match *self {
            QueryStateRef::View(view) => {
                crate::smartcontracts::code::fetch_code_bytes(view, code_hash)
            }
            QueryStateRef::QueryView(view) => {
                crate::smartcontracts::code::fetch_code_bytes(view, code_hash)
            }
            QueryStateRef::Block(block) => {
                crate::smartcontracts::code::fetch_code_bytes(block, code_hash)
            }
            QueryStateRef::Transaction(tx) => {
                crate::smartcontracts::code::fetch_code_bytes(tx, code_hash)
            }
        }
    }

    fn enforce_named_contract_entrypoint_permission(
        &self,
        authority: &AccountId,
        contract_address: &ContractAddress,
        entrypoint: &str,
        permission: Option<&str>,
    ) -> Result<(), ValidationFail> {
        match *self {
            QueryStateRef::View(view) => {
                crate::executor::enforce_named_contract_entrypoint_permission(
                    view.world(),
                    authority,
                    contract_address,
                    entrypoint,
                    permission,
                )
            }
            QueryStateRef::QueryView(view) => {
                crate::executor::enforce_named_contract_entrypoint_permission(
                    view.world(),
                    authority,
                    contract_address,
                    entrypoint,
                    permission,
                )
            }
            QueryStateRef::Block(block) => {
                crate::executor::enforce_named_contract_entrypoint_permission(
                    block.world(),
                    authority,
                    contract_address,
                    entrypoint,
                    permission,
                )
            }
            QueryStateRef::Transaction(tx) => {
                crate::executor::enforce_named_contract_entrypoint_permission(
                    tx.world(),
                    authority,
                    contract_address,
                    entrypoint,
                    permission,
                )
            }
        }
    }

    fn ensure_contract_entrypoint_lifecycle(
        &self,
        contract_address: &ContractAddress,
        code_hash: Hash,
        kind: iroha_data_model::smart_contract::manifest::EntryPointKind,
    ) -> Result<(), ValidationFail> {
        match *self {
            QueryStateRef::View(view) => {
                crate::smartcontracts::code::ensure_contract_entrypoint_lifecycle(
                    view.world(),
                    contract_address,
                    code_hash,
                    kind,
                )
            }
            QueryStateRef::QueryView(view) => {
                crate::smartcontracts::code::ensure_contract_entrypoint_lifecycle(
                    view.world(),
                    contract_address,
                    code_hash,
                    kind,
                )
            }
            QueryStateRef::Block(block) => {
                crate::smartcontracts::code::ensure_contract_entrypoint_lifecycle(
                    block.world(),
                    contract_address,
                    code_hash,
                    kind,
                )
            }
            QueryStateRef::Transaction(tx) => {
                crate::smartcontracts::code::ensure_contract_entrypoint_lifecycle(
                    tx.world(),
                    contract_address,
                    code_hash,
                    kind,
                )
            }
        }
    }

    fn durable_state_get(&self, key: &StatePath) -> Option<Vec<u8>> {
        match *self {
            QueryStateRef::View(view) => view.world().smart_contract_state().get(key).cloned(),
            QueryStateRef::QueryView(view) => view.world().smart_contract_state().get(key).cloned(),
            QueryStateRef::Block(block) => block.world().smart_contract_state().get(key).cloned(),
            QueryStateRef::Transaction(tx) => tx.world().smart_contract_state().get(key).cloned(),
        }
    }

    fn durable_state_contains(&self, key: &StatePath) -> bool {
        match *self {
            QueryStateRef::View(view) => view.world().smart_contract_state().get(key).is_some(),
            QueryStateRef::QueryView(view) => {
                view.world().smart_contract_state().get(key).is_some()
            }
            QueryStateRef::Block(block) => block.world().smart_contract_state().get(key).is_some(),
            QueryStateRef::Transaction(tx) => tx.world().smart_contract_state().get(key).is_some(),
        }
    }

    fn durable_state_payload_len(&self, key: &StatePath) -> Result<Option<usize>, ivm::VMError> {
        let stored = match *self {
            QueryStateRef::View(view) => view.world().smart_contract_state().get(key),
            QueryStateRef::QueryView(view) => view.world().smart_contract_state().get(key),
            QueryStateRef::Block(block) => block.world().smart_contract_state().get(key),
            QueryStateRef::Transaction(tx) => tx.world().smart_contract_state().get(key),
        };
        stored
            .map(|stored| durable_state_payload_len(stored))
            .transpose()
    }

    fn visit_durable_state_keys_with_text_prefix(
        &self,
        prefix: &str,
        visitor: &mut dyn FnMut(&StatePath) -> Result<(), ivm::VMError>,
    ) -> Result<(), ivm::VMError> {
        match *self {
            QueryStateRef::View(view) => visit_storage_keys_with_text_prefix(
                view.world().smart_contract_state(),
                prefix,
                visitor,
            ),
            QueryStateRef::QueryView(view) => visit_storage_keys_with_text_prefix(
                view.world().smart_contract_state(),
                prefix,
                visitor,
            ),
            QueryStateRef::Block(block) => visit_storage_keys_with_text_prefix(
                block.world().smart_contract_state(),
                prefix,
                visitor,
            ),
            QueryStateRef::Transaction(tx) => visit_storage_keys_with_text_prefix(
                tx.world().smart_contract_state(),
                prefix,
                visitor,
            ),
        }
    }
}

/// Structured details about an AMX budget violation captured by the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AmxBudgetViolation {
    /// Dataspace associated with the violating slice.
    pub dataspace: DataSpaceId,
    /// Stage where the violation occurred.
    pub stage: AmxStage,
    /// Observed duration in milliseconds (ceil from nanoseconds).
    pub elapsed_ms: u32,
    /// Configured budget for the stage in milliseconds.
    pub budget_ms: u32,
}

impl AmxBudgetViolation {
    /// Render the violation as a canonical AMX timeout error.
    #[must_use]
    pub const fn as_canonical(self) -> CanonicalErrorKind {
        CanonicalErrorKind::AmxTimeout(AmxTimeout {
            dataspace: self.dataspace,
            stage: self.stage,
            elapsed_ms: self.elapsed_ms,
            budget_ms: self.budget_ms,
        })
    }
}

/// Execution artifacts extracted from a host run that can be applied to state later.
pub(crate) struct HostExecutionArtifacts {
    queued: Vec<QueuedInstruction>,
    entrypoint_authorization: Option<ContractEntrypointAuthorizationSnapshot>,
    confidential_gas_delta: u64,
    completed_axt: Vec<axt::HostAxtState>,
    durable_state_overlay: BTreeMap<StatePath, Option<Vec<u8>>>,
    durable_state_authorizations:
        BTreeMap<StatePath, Option<ContractEntrypointAuthorizationSnapshot>>,
}

#[derive(Clone)]
pub(crate) struct QueuedInstruction {
    pub(crate) instruction: InstructionBox,
    pub(crate) authority: AccountId,
    pub(crate) contract_runtime_context: Option<ContractRuntimeExecutionContext>,
    pub(crate) entrypoint_authorization: Option<ContractEntrypointAuthorizationSnapshot>,
}

impl core::fmt::Debug for QueuedInstruction {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("QueuedInstruction")
            .field("instruction", &self.instruction)
            .field("authority", &self.authority)
            .field(
                "has_contract_runtime_context",
                &self.contract_runtime_context.is_some(),
            )
            .field(
                "has_entrypoint_authorization",
                &self.entrypoint_authorization.is_some(),
            )
            .finish()
    }
}

impl PartialEq<InstructionBox> for QueuedInstruction {
    fn eq(&self, other: &InstructionBox) -> bool {
        self.contract_runtime_context.is_none()
            && self.entrypoint_authorization.is_none()
            && self.instruction == *other
    }
}

#[derive(Clone)]
struct DurableStateOriginal {
    overlay: Option<Option<Vec<u8>>>,
    authorization: Option<Option<ContractEntrypointAuthorizationSnapshot>>,
}

#[derive(Default)]
struct NestedContractCallJournal {
    durable_state_originals: BTreeMap<StatePath, DurableStateOriginal>,
    new_read_keys: BTreeSet<String>,
    new_write_keys: BTreeSet<String>,
    new_durable_read_paths: BTreeSet<String>,
    state_writes_len: usize,
}

#[derive(Clone, Copy)]
enum NestedContractCallOutcome {
    Commit,
    Rollback,
    RollbackViewPreservingReads,
}

struct NestedContractCallHostSnapshot {
    authority: AccountId,
    execution_class: HostExecutionClass,
    local_debug_artifacts: bool,
    current_contract_runtime_context: Option<ContractRuntimeExecutionContext>,
    current_entrypoint_authorization: Option<ContractEntrypointAuthorizationSnapshot>,
    args: Option<iroha_primitives::json::Json>,
    entrypoint_argument_record: Option<ivm::PreparedArgumentRecord>,
    prepared_argument_record_pointer: Option<u64>,
    fastpq_batch_entries: Option<Vec<TransferAssetBatchEntry>>,
    default: ivm::host::DefaultHostForwardedCallCheckpoint,
    nft_seq: u64,
    queued_len: usize,
    journal_depth: usize,
    durable_read_paths_complete: bool,
    axt_state: Option<Arc<axt::HostAxtState>>,
    completed_axt_len: usize,
    zk_verified_transfer: Arc<VecDeque<[u8; 32]>>,
    zk_verified_unshield: Arc<VecDeque<[u8; 32]>>,
    zk_verified_ballot: Arc<VecDeque<[u8; 32]>>,
    zk_verified_tally: Arc<VecDeque<[u8; 32]>>,
    zk_last_env_hash_transfer: Arc<VecDeque<[u8; 32]>>,
    zk_last_env_hash_unshield: Arc<VecDeque<[u8; 32]>>,
    zk_last_env_hash_ballot: Arc<VecDeque<[u8; 32]>>,
    zk_last_env_hash_tally: Arc<VecDeque<[u8; 32]>>,
    axt_replay_ledger: Arc<BTreeMap<AxtHandleReplayKey, AxtReplayRecord>>,
    axt_proof_cache_slot: Option<u64>,
    axt_proof_cache: Arc<BTreeMap<DataSpaceId, CachedProofEntry>>,
    last_axt_reject: Option<AxtRejectContext>,
    amx_budget_violation: Option<AmxBudgetViolation>,
    output_count_before: u64,
    output_bytes_before: u64,
    output_violation_before: Option<HostOutputBudgetViolation>,
}

impl HostExecutionArtifacts {
    fn validate_queued_authorization(
        world: &impl WorldReadOnly,
        queued: &QueuedInstruction,
    ) -> Result<(), ValidationFail> {
        match (
            queued.contract_runtime_context.as_ref(),
            queued.entrypoint_authorization.as_ref(),
        ) {
            (Some(context), Some(authorization)) => {
                let live_subject = crate::smartcontracts::code::bound_contract_subject_from_world(
                    world,
                    &context.contract_address,
                )
                .ok_or_else(|| {
                    ValidationFail::NotPermitted(format!(
                        "contract instance `{}` has no valid subject binding",
                        context.contract_address
                    ))
                })?;
                if context.contract_subject != live_subject
                    || context.contract_address != authorization.contract_address
                    || context.contract_alias != authorization.contract_alias
                    || context.entrypoint != authorization.entrypoint
                    || queued.authority != context.contract_subject
                {
                    return Err(ValidationFail::NotPermitted(
                        "queued contract effect does not match its immutable authorization snapshot"
                            .to_owned(),
                    ));
                }
                authorization.validate(world)
            }
            (Some(_), None) => Err(ValidationFail::NotPermitted(
                "queued contract effect is missing its immutable authorization snapshot".to_owned(),
            )),
            (None, Some(_)) => Err(ValidationFail::InternalError(
                "queued entrypoint authorization has no contract runtime context".to_owned(),
            )),
            (None, None) => Ok(()),
        }
    }

    fn durable_path_requires_authorization(path: &StatePath) -> bool {
        let path = path.as_ref();
        path.starts_with("sc/")
            || path.starts_with(crate::smartcontracts::code::CONTRACT_LIFECYCLE_STATE_PREFIX)
                && path
                    .as_bytes()
                    .get(crate::smartcontracts::code::CONTRACT_LIFECYCLE_STATE_PREFIX.len())
                    == Some(&b'/')
    }

    fn validate_durable_authorizations(
        world: &impl WorldReadOnly,
        durable_state_overlay: &BTreeMap<StatePath, Option<Vec<u8>>>,
        durable_state_authorizations: &BTreeMap<
            StatePath,
            Option<ContractEntrypointAuthorizationSnapshot>,
        >,
    ) -> Result<(), ValidationFail> {
        if durable_state_overlay.len() != durable_state_authorizations.len()
            || !durable_state_overlay
                .keys()
                .eq(durable_state_authorizations.keys())
        {
            return Err(ValidationFail::InternalError(
                "durable state overlay authorization keys are structurally inconsistent".to_owned(),
            ));
        }
        for (path, authorization) in durable_state_authorizations {
            if Self::durable_path_requires_authorization(path) && authorization.is_none() {
                return Err(ValidationFail::NotPermitted(format!(
                    "scoped durable state path `{path}` is missing its contract authorization snapshot"
                )));
            }
            if let Some(authorization) = authorization {
                if !authorization.owns_durable_state_path(path) {
                    return Err(ValidationFail::NotPermitted(format!(
                        "durable state path `{path}` does not belong to its contract authorization snapshot"
                    )));
                }
                authorization.validate(world)?;
            }
        }
        Ok(())
    }

    pub(crate) fn queued_instructions(&self) -> Vec<InstructionBox> {
        self.queued
            .iter()
            .map(|queued| queued.instruction.clone())
            .collect()
    }

    pub(crate) fn queued_instructions_by_authority(
        &self,
    ) -> BTreeMap<AccountId, Vec<InstructionBox>> {
        let mut grouped = BTreeMap::new();
        for queued in &self.queued {
            grouped
                .entry(queued.authority.clone())
                .or_insert_with(Vec::new)
                .push(queued.instruction.clone());
        }
        grouped
    }

    /// Preserve the global queue order together with the authority snapshot for
    /// validation rules whose effect plan spans multiple source accounts.
    pub(crate) fn queued_instructions_with_authority(&self) -> Vec<(AccountId, InstructionBox)> {
        self.queued
            .iter()
            .map(|queued| (queued.authority.clone(), queued.instruction.clone()))
            .collect()
    }

    fn seed_queued_call_hash_if_missing(
        tx: &mut StateTransaction<'_, '_>,
        queued: &[QueuedInstruction],
    ) -> Result<(), ValidationFail> {
        if tx.tx_call_hash.is_some() || queued.is_empty() {
            return Ok(());
        }
        let mut bytes = Vec::from(&b"iroha:ivm:queued-call-hash:v1|"[..]);
        let execution_identity = tx.direct_execution_identity().map_err(|error| {
            ValidationFail::InternalError(format!(
                "failed to derive queued call execution identity: {error}"
            ))
        })?;
        bytes.extend_from_slice(execution_identity.as_ref());
        for queued in queued {
            let authority = encode_canonical_norito(&queued.authority).map_err(|error| {
                ValidationFail::InternalError(format!(
                    "failed to encode queued authority for call_hash seed: {error}"
                ))
            })?;
            let instruction = encode_canonical_norito(&queued.instruction).map_err(|error| {
                ValidationFail::InternalError(format!(
                    "failed to encode queued instruction for call_hash seed: {error}"
                ))
            })?;
            bytes.extend_from_slice(
                &u64::try_from(authority.len())
                    .unwrap_or(u64::MAX)
                    .to_le_bytes(),
            );
            bytes.extend_from_slice(&authority);
            bytes.extend_from_slice(
                &u64::try_from(instruction.len())
                    .unwrap_or(u64::MAX)
                    .to_le_bytes(),
            );
            bytes.extend_from_slice(&instruction);
        }
        tx.tx_call_hash = Some(iroha_crypto::Hash::new(bytes));
        Ok(())
    }

    /// Materialize deterministically replayed AXT completions at the transaction's lane/height.
    ///
    /// Raw and proof-carrying IVM execution must use this same path so a verified replay cannot
    /// silently discard an AXT envelope or derive different persistence metadata.
    pub(crate) fn record_completed_axt_states(
        tx: &mut StateTransaction<'_, '_>,
        completed_axt: Vec<axt::HostAxtState>,
    ) {
        if completed_axt.is_empty() {
            return;
        }
        let lane = tx.current_lane_id.unwrap_or_else(|| LaneId::new(0));
        let commit_height = tx.block_height();
        for state in completed_axt {
            tx.record_axt_envelope(CoreHostImpl::<NoQueryState>::materialize_axt_record(
                &state,
                lane,
                commit_height,
            ));
        }
    }

    pub(crate) fn apply_to_transaction(
        self,
        tx: &mut StateTransaction<'_, '_>,
        authority: &AccountId,
    ) -> Result<Vec<InstructionBox>, ValidationFail> {
        self.apply_to_transaction_with_lifecycle(tx, authority, None)
    }

    pub(crate) fn apply_to_transaction_with_lifecycle(
        self,
        tx: &mut StateTransaction<'_, '_>,
        authority: &AccountId,
        lifecycle_completion: Option<(
            &ContractAddress,
            crate::smartcontracts::code::PendingContractLifecycle,
        )>,
    ) -> Result<Vec<InstructionBox>, ValidationFail> {
        let has_contract_effect = lifecycle_completion.is_some()
            || self.queued.iter().any(|queued| {
                queued.contract_runtime_context.is_some()
                    || queued.entrypoint_authorization.is_some()
            })
            || self
                .durable_state_authorizations
                .values()
                .any(Option::is_some);
        let root_authorization = self.entrypoint_authorization.as_ref();
        if has_contract_effect && root_authorization.is_none() {
            return Err(ValidationFail::NotPermitted(
                "contract execution artifacts are missing their root authorization snapshot"
                    .to_owned(),
            ));
        }
        if let Some(root) = root_authorization {
            if !root.is_root() {
                return Err(ValidationFail::NotPermitted(
                    "contract execution root authorization contains a parent invocation".to_owned(),
                ));
            }
            root.validate_for_authority(&tx.world, authority)?;
            for authorization in self
                .queued
                .iter()
                .filter_map(|queued| queued.entrypoint_authorization.as_ref())
                .chain(
                    self.durable_state_authorizations
                        .values()
                        .filter_map(Option::as_ref),
                )
            {
                if !authorization.descends_from(root) {
                    return Err(ValidationFail::NotPermitted(
                        "contract effect authorization does not retain the root invocation chain"
                            .to_owned(),
                    ));
                }
            }
        }
        for queued in &self.queued {
            Self::validate_queued_authorization(&tx.world, queued)?;
        }
        Self::validate_durable_authorizations(
            &tx.world,
            &self.durable_state_overlay,
            &self.durable_state_authorizations,
        )?;
        Self::seed_queued_call_hash_if_missing(tx, &self.queued)?;
        let executor = tx.world.executor.clone();
        for queued in &self.queued {
            if let Some(authorization) = self.entrypoint_authorization.as_ref() {
                authorization.validate_for_authority(&tx.world, authority)?;
            }
            Self::validate_queued_authorization(&tx.world, queued)?;
            executor.execute_instruction_with_contract_runtime_context(
                tx,
                &queued.authority,
                queued.instruction.clone(),
                queued.contract_runtime_context.as_ref(),
            )?;
            // A leaf can revoke its own permission or alter its binding in its final effect. Check
            // the selected root and the just-executed leaf before advancing or committing any
            // other artifact.
            if let Some(authorization) = self.entrypoint_authorization.as_ref() {
                authorization.validate_for_authority(&tx.world, authority)?;
            }
            Self::validate_queued_authorization(&tx.world, queued)?;
        }
        if let Some(authorization) = self.entrypoint_authorization.as_ref() {
            authorization.validate_for_authority(&tx.world, authority)?;
        }
        // Revalidate once after all queued effects, but before the durable lifecycle tombstone is
        // committed. A helper contract can otherwise stage a deactivate/reactivate ABA while a
        // hajimari or kaizen hook is still running.
        if let Some((contract_address, pending)) = lifecycle_completion {
            crate::smartcontracts::code::validate_contract_lifecycle_completion(
                &tx.world,
                contract_address,
                pending,
            )?;
        }
        // Queued effects may revoke the selected permission or change a contract binding. Check
        // every durable snapshot as a set before recording any additional artifact or writing the
        // first key, so a stale nested snapshot cannot cause a partial durable commit.
        Self::validate_durable_authorizations(
            &tx.world,
            &self.durable_state_overlay,
            &self.durable_state_authorizations,
        )?;
        if self.confidential_gas_delta > 0 {
            tx.record_confidential_gas_delta(self.confidential_gas_delta);
        }
        Self::record_completed_axt_states(tx, self.completed_axt);
        if !self.durable_state_overlay.is_empty() {
            for (path, value) in self.durable_state_overlay {
                if let Some(authorization) = self
                    .durable_state_authorizations
                    .get(&path)
                    .and_then(Option::as_ref)
                {
                    authorization.validate(&tx.world)?;
                }
                if let Some(stored) = value {
                    tx.world.smart_contract_state.insert(path.clone(), stored);
                } else {
                    tx.world.smart_contract_state.remove(path.clone());
                }
            }
        }
        Ok(self
            .queued
            .into_iter()
            .map(|queued| queued.instruction)
            .collect())
    }
}

#[allow(clippy::cast_possible_truncation)]
const fn nanoseconds_to_millis(ns: u64) -> u32 {
    let millis = ns.saturating_add(999_999) / 1_000_000;
    if millis > u32::MAX as u64 {
        u32::MAX
    } else {
        millis as u32
    }
}

#[allow(clippy::used_underscore_binding)]
impl<QS: Default + QueryStateAccess> CoreHostImpl<QS> {
    fn decode_escrow_id(vm: &IVM, ptr: u64) -> Result<EscrowId, ivm::VMError> {
        let name: Name = Self::decode_tlv_typed(vm, ptr, PointerType::Name)?;
        Ok(Self::escrow_id_from_name(&name))
    }

    fn decode_optional_evidence_hashes(vm: &IVM, ptr: u64) -> Result<Vec<Hash>, ivm::VMError> {
        if ptr == 0 {
            return Ok(Vec::new());
        }

        let tlv = Self::decode_pointer_tlv(vm, ptr, PointerType::NoritoBytes)?;
        decode_canonical_norito(tlv.payload).map_err(|_| ivm::VMError::DecodeError)
    }

    fn soracloud_operation_for_syscall(number: u32) -> Option<SoracloudHostOperationV1> {
        match number {
            ivm::syscalls::SYSCALL_SORACLOUD_READ_COMMITTED_STATE => {
                Some(SoracloudHostOperationV1::ReadCommittedState)
            }
            ivm::syscalls::SYSCALL_SORACLOUD_EMIT_STATE_MUTATION => {
                Some(SoracloudHostOperationV1::EmitStateMutation)
            }
            ivm::syscalls::SYSCALL_SORACLOUD_EMIT_MAILBOX_MESSAGE => {
                Some(SoracloudHostOperationV1::EmitMailboxMessage)
            }
            ivm::syscalls::SYSCALL_SORACLOUD_APPEND_JOURNAL => {
                Some(SoracloudHostOperationV1::AppendJournal)
            }
            ivm::syscalls::SYSCALL_SORACLOUD_PUBLISH_CHECKPOINT => {
                Some(SoracloudHostOperationV1::PublishCheckpoint)
            }
            ivm::syscalls::SYSCALL_SORACLOUD_READ_SECRET => {
                Some(SoracloudHostOperationV1::ReadSecret)
            }
            ivm::syscalls::SYSCALL_SORACLOUD_READ_CREDENTIAL => {
                Some(SoracloudHostOperationV1::ReadCredential)
            }
            ivm::syscalls::SYSCALL_SORACLOUD_EGRESS_FETCH => {
                Some(SoracloudHostOperationV1::EgressFetch)
            }
            ivm::syscalls::SYSCALL_SORACLOUD_READ_CONFIG => {
                Some(SoracloudHostOperationV1::ReadConfig)
            }
            ivm::syscalls::SYSCALL_SORACLOUD_READ_SECRET_ENVELOPE => {
                Some(SoracloudHostOperationV1::ReadSecretEnvelope)
            }
            _ => None,
        }
    }

    fn soracloud_payload_matches_operation(
        payload: &SoracloudHostRequestPayloadV1,
        operation: SoracloudHostOperationV1,
    ) -> bool {
        matches!(
            (operation, payload),
            (
                SoracloudHostOperationV1::ReadCommittedState,
                SoracloudHostRequestPayloadV1::ReadCommittedState(_)
            ) | (
                SoracloudHostOperationV1::EmitStateMutation,
                SoracloudHostRequestPayloadV1::EmitStateMutation(_)
            ) | (
                SoracloudHostOperationV1::EmitMailboxMessage,
                SoracloudHostRequestPayloadV1::EmitMailboxMessage(_)
            ) | (
                SoracloudHostOperationV1::AppendJournal,
                SoracloudHostRequestPayloadV1::AppendJournal(_)
            ) | (
                SoracloudHostOperationV1::PublishCheckpoint,
                SoracloudHostRequestPayloadV1::PublishCheckpoint(_)
            ) | (
                SoracloudHostOperationV1::ReadConfig,
                SoracloudHostRequestPayloadV1::ReadConfig(_)
            ) | (
                SoracloudHostOperationV1::ReadSecretEnvelope,
                SoracloudHostRequestPayloadV1::ReadSecretEnvelope(_)
            ) | (
                SoracloudHostOperationV1::ReadSecret,
                SoracloudHostRequestPayloadV1::ReadSecret(_)
            ) | (
                SoracloudHostOperationV1::ReadCredential,
                SoracloudHostRequestPayloadV1::ReadCredential(_)
            ) | (
                SoracloudHostOperationV1::EgressFetch,
                SoracloudHostRequestPayloadV1::EgressFetch(_)
            )
        )
    }

    fn reject_soracloud_syscall(vm: &IVM, number: u32) -> Result<u64, ivm::VMError> {
        let expected = Self::soracloud_operation_for_syscall(number)
            .ok_or(ivm::VMError::UnknownSyscall(number))?;
        let tlv = Self::decode_pointer_tlv(vm, vm.register(10), PointerType::SoracloudRequest)?;
        let request: SoracloudHostRequestEnvelopeV1 =
            decode_canonical_norito(tlv.payload).map_err(|_| ivm::VMError::DecodeError)?;
        request.validate().map_err(|_| ivm::VMError::DecodeError)?;
        if request.operation != expected
            || !Self::soracloud_payload_matches_operation(&request.payload, expected)
        {
            return Err(ivm::VMError::DecodeError);
        }
        Err(ivm::VMError::metered_not_implemented(
            ivm::gas::syscall_byte_gas(ivm::gas::G_SORACLOUD, tlv.payload.len(), 0),
            number,
        ))
    }

    /// Create a new host for the given authority.
    pub fn new(authority: AccountId) -> Self {
        let default_crypto = iroha_config::parameters::actual::Crypto::default();
        let mut default = ivm::host::DefaultHost::new();
        default.set_sm_enabled(default_crypto.sm_helpers_enabled());
        apply_sm_openssl_preview(default_crypto.enable_sm_openssl_preview);
        let crypto = Arc::new(default_crypto);
        Self {
            authority,
            execution_class: HostExecutionClass::Generic,
            local_debug_artifacts: false,
            current_contract_runtime_context: None,
            current_entrypoint_authorization: None,
            nested_contract_call_depth: 0,
            default,
            codec_host: IvmCodecHost::new(),
            access_log_enabled: false,
            halo2_config: ivm::host::ZkHalo2Config::default(),
            zk_gas_schedule: ivm::gas::ZkGasScheduleV1::default(),
            stark_config: iroha_config::parameters::actual::Stark::default(),
            crypto,
            queued: Vec::new(),
            instruction_queue_limits: HostOutputLimits::default(),
            instruction_queue_count: 0,
            instruction_queue_encoded_bytes: 0,
            instruction_queue_violation: None,
            fastpq_batch_entries: None,
            accounts_snapshot: Arc::new(Vec::new()),
            bound_contract_records_by_subject: BTreeMap::new(),
            prepared_contract_cache: PreparedContractCache::default(),
            query_state: QS::default(),
            core_query_page_metrics: None,
            nft_seq: 0,
            args: None,
            entrypoint_argument_record: None,
            prepared_argument_record_pointer: None,
            current_trigger_id: None,
            current_block_time_ms: None,
            current_block_height: None,
            durable_state_base: BTreeMap::new(),
            durable_state_overlay: BTreeMap::new(),
            durable_state_authorizations: BTreeMap::new(),
            state_access_log: ivm::host::AccessLog::default(),
            nested_contract_call_journals: Vec::new(),
            axt_state: None,
            completed_axt: Vec::new(),
            transport_caps_snapshot: None,
            negotiated_caps_snapshot: None,
            zk_verified_transfer: Arc::new(VecDeque::new()),
            zk_verified_unshield: Arc::new(VecDeque::new()),
            zk_verified_ballot: Arc::new(VecDeque::new()),
            zk_verified_tally: Arc::new(VecDeque::new()),
            zk_roots: BTreeMap::new(),
            zk_elections: BTreeMap::new(),
            vrf_epoch_seeds: BTreeMap::new(),
            verifying_keys: BTreeMap::new(),
            prepared_verifying_keys: BTreeMap::new(),
            public_inputs: BTreeMap::new(),
            chain_id_bytes: Vec::new(),
            axt_policy: Arc::new(ivm::axt::AllowAllAxtPolicy),
            axt_timing: iroha_config::parameters::actual::NexusAxt::default(),
            current_manifest_id: None,
            zk_root_history_cap: iroha_config::parameters::defaults::zk::ledger::ROOT_HISTORY_CAP,
            zk_include_empty_root_when_empty: false,
            zk_empty_root_depth: 0,
            zk_last_env_hash_transfer: Arc::new(VecDeque::new()),
            zk_last_env_hash_unshield: Arc::new(VecDeque::new()),
            zk_last_env_hash_ballot: Arc::new(VecDeque::new()),
            zk_last_env_hash_tally: Arc::new(VecDeque::new()),
            axt_policy_snapshot: None,
            axt_replay_ledger: Arc::new(BTreeMap::new()),
            axt_proof_cache_slot: None,
            axt_proof_cache: Arc::new(BTreeMap::new()),
            last_axt_reject: None,
            amx_analysis: None,
            amx_limits: AmxLimits::default(),
            amx_budget_violation: None,
            #[cfg(feature = "telemetry")]
            telemetry: None,
        }
    }

    /// Enable and reset typed page-query performance counters.
    ///
    /// Counters are disabled by default and do not affect consensus execution.
    pub fn enable_core_query_page_metrics(&mut self) {
        self.core_query_page_metrics = Some(CoreQueryPageMetrics::default());
    }

    /// Reset enabled typed page-query performance counters.
    pub fn reset_core_query_page_metrics(&mut self) {
        if let Some(metrics) = &mut self.core_query_page_metrics {
            *metrics = CoreQueryPageMetrics::default();
        }
    }

    /// Return enabled typed page-query performance counters.
    #[must_use]
    pub const fn core_query_page_metrics(&self) -> Option<CoreQueryPageMetrics> {
        self.core_query_page_metrics
    }

    /// Construct a host from a state snapshot, hydrating config, ZK snapshots, and AXT policy.
    ///
    /// # Errors
    ///
    /// Returns [`CoreHostStateError`] when the state contains an inconsistent
    /// ZK registry or a non-canonical AXT policy snapshot.
    pub fn from_state(
        authority: AccountId,
        state: &crate::state::State,
    ) -> Result<Self, CoreHostStateError> {
        let view = state.view();
        let mut host = Self::new(authority);
        host.set_crypto_config(Arc::clone(&view.crypto));
        host.set_zk_config(&view.zk);
        host.set_chain_id(&view.chain_id);
        host.set_block_height(u64::try_from(view.height()).unwrap_or(u64::MAX));
        host.hydrate_axt_state(&view)
            .map_err(CoreHostStateError::AxtPolicySnapshot)?;
        host.set_durable_state_snapshot_from_world(view.world());
        host.set_output_limits_from_parameters(view.world().parameters().smart_contract());
        host.set_public_inputs_from_parameters(view.world().parameters());
        host.set_vrf_epoch_seeds_from_world(view.world());
        host.set_bound_contract_records_by_subject_snapshot(
            crate::smartcontracts::code::snapshot_bound_contract_records_by_subject(&view),
        );
        host.set_zk_snapshots_from_world(view.world(), &view.zk)
            .map_err(CoreHostStateError::ZkSnapshot)?;
        host.set_amx_limits(Self::amx_limits_from_config(&view.pipeline));
        Ok(host)
    }

    /// Create host with an account snapshot for iteration helpers.
    pub fn with_accounts(authority: AccountId, accounts: Arc<Vec<AccountId>>) -> Self {
        let default_crypto = iroha_config::parameters::actual::Crypto::default();
        let mut default = ivm::host::DefaultHost::new();
        default.set_sm_enabled(default_crypto.sm_helpers_enabled());
        apply_sm_openssl_preview(default_crypto.enable_sm_openssl_preview);
        let crypto = Arc::new(default_crypto);
        Self {
            authority,
            execution_class: HostExecutionClass::Generic,
            local_debug_artifacts: false,
            current_contract_runtime_context: None,
            current_entrypoint_authorization: None,
            nested_contract_call_depth: 0,
            default,
            codec_host: IvmCodecHost::new(),
            access_log_enabled: false,
            halo2_config: ivm::host::ZkHalo2Config::default(),
            zk_gas_schedule: ivm::gas::ZkGasScheduleV1::default(),
            stark_config: iroha_config::parameters::actual::Stark::default(),
            crypto,
            queued: Vec::new(),
            instruction_queue_limits: HostOutputLimits::default(),
            instruction_queue_count: 0,
            instruction_queue_encoded_bytes: 0,
            instruction_queue_violation: None,
            fastpq_batch_entries: None,
            accounts_snapshot: accounts,
            bound_contract_records_by_subject: BTreeMap::new(),
            prepared_contract_cache: PreparedContractCache::default(),
            query_state: QS::default(),
            core_query_page_metrics: None,
            nft_seq: 0,
            args: None,
            entrypoint_argument_record: None,
            prepared_argument_record_pointer: None,
            current_trigger_id: None,
            current_block_time_ms: None,
            current_block_height: None,
            durable_state_base: BTreeMap::new(),
            durable_state_overlay: BTreeMap::new(),
            durable_state_authorizations: BTreeMap::new(),
            state_access_log: ivm::host::AccessLog::default(),
            nested_contract_call_journals: Vec::new(),
            axt_state: None,
            completed_axt: Vec::new(),
            transport_caps_snapshot: None,
            negotiated_caps_snapshot: None,
            zk_verified_transfer: Arc::new(VecDeque::new()),
            zk_verified_unshield: Arc::new(VecDeque::new()),
            zk_verified_ballot: Arc::new(VecDeque::new()),
            zk_verified_tally: Arc::new(VecDeque::new()),
            zk_roots: BTreeMap::new(),
            zk_elections: BTreeMap::new(),
            vrf_epoch_seeds: BTreeMap::new(),
            verifying_keys: BTreeMap::new(),
            prepared_verifying_keys: BTreeMap::new(),
            public_inputs: BTreeMap::new(),
            chain_id_bytes: Vec::new(),
            axt_policy: Arc::new(ivm::axt::AllowAllAxtPolicy),
            axt_timing: iroha_config::parameters::actual::NexusAxt::default(),
            current_manifest_id: None,
            zk_root_history_cap: iroha_config::parameters::defaults::zk::ledger::ROOT_HISTORY_CAP,
            zk_include_empty_root_when_empty: false,
            zk_empty_root_depth: 0,
            zk_last_env_hash_transfer: Arc::new(VecDeque::new()),
            zk_last_env_hash_unshield: Arc::new(VecDeque::new()),
            zk_last_env_hash_ballot: Arc::new(VecDeque::new()),
            zk_last_env_hash_tally: Arc::new(VecDeque::new()),
            axt_policy_snapshot: None,
            axt_replay_ledger: Arc::new(BTreeMap::new()),
            axt_proof_cache_slot: None,
            axt_proof_cache: Arc::new(BTreeMap::new()),
            last_axt_reject: None,
            amx_analysis: None,
            amx_limits: AmxLimits::default(),
            amx_budget_violation: None,
            #[cfg(feature = "telemetry")]
            telemetry: None,
        }
    }

    /// Create host with accounts and trigger args (for by-call entrypoints).
    pub fn with_accounts_and_args(
        authority: AccountId,
        accounts: Arc<Vec<AccountId>>,
        args: iroha_primitives::json::Json,
    ) -> Self {
        let default_crypto = iroha_config::parameters::actual::Crypto::default();
        let mut default = ivm::host::DefaultHost::new();
        default.set_sm_enabled(default_crypto.sm_helpers_enabled());
        apply_sm_openssl_preview(default_crypto.enable_sm_openssl_preview);
        let crypto = Arc::new(default_crypto);
        Self {
            authority,
            execution_class: HostExecutionClass::Generic,
            local_debug_artifacts: false,
            current_contract_runtime_context: None,
            current_entrypoint_authorization: None,
            nested_contract_call_depth: 0,
            default,
            codec_host: IvmCodecHost::new(),
            access_log_enabled: false,
            halo2_config: ivm::host::ZkHalo2Config::default(),
            zk_gas_schedule: ivm::gas::ZkGasScheduleV1::default(),
            stark_config: iroha_config::parameters::actual::Stark::default(),
            crypto,
            queued: Vec::new(),
            instruction_queue_limits: HostOutputLimits::default(),
            instruction_queue_count: 0,
            instruction_queue_encoded_bytes: 0,
            instruction_queue_violation: None,
            fastpq_batch_entries: None,
            accounts_snapshot: accounts,
            bound_contract_records_by_subject: BTreeMap::new(),
            prepared_contract_cache: PreparedContractCache::default(),
            query_state: QS::default(),
            core_query_page_metrics: None,
            nft_seq: 0,
            args: Some(args),
            entrypoint_argument_record: None,
            prepared_argument_record_pointer: None,
            current_trigger_id: None,
            current_block_time_ms: None,
            current_block_height: None,
            durable_state_base: BTreeMap::new(),
            durable_state_overlay: BTreeMap::new(),
            durable_state_authorizations: BTreeMap::new(),
            state_access_log: ivm::host::AccessLog::default(),
            nested_contract_call_journals: Vec::new(),
            axt_state: None,
            completed_axt: Vec::new(),
            transport_caps_snapshot: None,
            negotiated_caps_snapshot: None,
            zk_verified_transfer: Arc::new(VecDeque::new()),
            zk_verified_unshield: Arc::new(VecDeque::new()),
            zk_verified_ballot: Arc::new(VecDeque::new()),
            zk_verified_tally: Arc::new(VecDeque::new()),
            zk_roots: BTreeMap::new(),
            zk_elections: BTreeMap::new(),
            vrf_epoch_seeds: BTreeMap::new(),
            verifying_keys: BTreeMap::new(),
            prepared_verifying_keys: BTreeMap::new(),
            public_inputs: BTreeMap::new(),
            chain_id_bytes: Vec::new(),
            axt_policy: Arc::new(ivm::axt::AllowAllAxtPolicy),
            axt_timing: iroha_config::parameters::actual::NexusAxt::default(),
            current_manifest_id: None,
            zk_root_history_cap: iroha_config::parameters::defaults::zk::ledger::ROOT_HISTORY_CAP,
            zk_include_empty_root_when_empty: false,
            zk_empty_root_depth: 0,
            zk_last_env_hash_transfer: Arc::new(VecDeque::new()),
            zk_last_env_hash_unshield: Arc::new(VecDeque::new()),
            zk_last_env_hash_ballot: Arc::new(VecDeque::new()),
            zk_last_env_hash_tally: Arc::new(VecDeque::new()),
            axt_replay_ledger: Arc::new(BTreeMap::new()),
            axt_policy_snapshot: None,
            axt_proof_cache_slot: None,
            axt_proof_cache: Arc::new(BTreeMap::new()),
            last_axt_reject: None,
            amx_analysis: None,
            amx_limits: AmxLimits::default(),
            amx_budget_violation: None,
            #[cfg(feature = "telemetry")]
            telemetry: None,
        }
    }

    /// Create a host for an optional, validated contract-entrypoint record.
    pub fn with_accounts_and_argument_record(
        authority: AccountId,
        accounts: Arc<Vec<AccountId>>,
        record: Option<ivm::PreparedArgumentRecord>,
    ) -> Self {
        let mut host = Self::with_accounts_and_args(
            authority,
            accounts,
            iroha_primitives::json::Json::default(),
        );
        host.args = None;
        host.entrypoint_argument_record = record;
        host.prepared_argument_record_pointer = None;
        host
    }

    /// Replace the current contract-entrypoint argument record.
    pub fn set_entrypoint_argument_record(&mut self, record: Option<ivm::PreparedArgumentRecord>) {
        self.args = None;
        self.entrypoint_argument_record = record;
        self.prepared_argument_record_pointer = None;
    }

    /// Enable the contract syscall surface for an unauthenticated local debug run.
    ///
    /// This mode deliberately leaves deployed-contract identity and authorization
    /// unset. Callers may inspect the resulting in-memory queue and durable-state
    /// overlay, but must not treat those local artifacts as authorized for commit.
    pub fn set_local_contract_debug_execution(&mut self) {
        self.clear_contract_runtime_binding();
        self.execution_class = HostExecutionClass::LocalContractDebug;
        self.local_debug_artifacts = true;
    }

    /// Enable the read-only contract syscall surface for an unauthenticated local debug run.
    ///
    /// State and ledger writes remain rejected, and deployed-contract identity and
    /// authorization remain unset. This is intended only for inspecting local views.
    pub fn set_local_contract_debug_view_execution(&mut self) {
        self.clear_contract_runtime_binding();
        self.execution_class = HostExecutionClass::LocalViewDebug;
        self.local_debug_artifacts = true;
    }

    /// Preserve the currently executing contract identity for queued runtime instructions.
    pub(crate) fn set_contract_runtime_context(
        &mut self,
        contract_runtime_context: Option<ContractRuntimeExecutionContext>,
    ) {
        self.execution_class = if contract_runtime_context.is_some() {
            HostExecutionClass::Contract
        } else {
            HostExecutionClass::Generic
        };
        self.current_contract_runtime_context = contract_runtime_context;
        self.current_entrypoint_authorization = None;
    }

    /// Bind this host to an admitted contract-less program.
    ///
    /// The explicit execution class is defense in depth for the static generic
    /// syscall profile; absence of a contract context alone is not a safe
    /// discriminator because hosts are also assembled before contract binding.
    pub(crate) fn set_generic_execution(&mut self) {
        // A host may be pooled or reused after a contract/view run. Generic
        // execution must not inherit the prior contract subject as its effect
        // authority, even in release builds where a debug assertion would not
        // protect the boundary.
        self.clear_contract_runtime_binding();
    }

    /// Bind this host to a generic program running without a live state view.
    ///
    /// The generic ABI surface remains unchanged, but AXT is rejected by this
    /// execution class because its policy, replay ledger, and completion
    /// persistence all require one coherent world-state snapshot.
    pub(crate) fn set_state_free_generic_execution(&mut self) {
        self.clear_contract_runtime_binding();
        self.execution_class = HostExecutionClass::StateFreeGeneric;
    }

    /// Scope SCCP recording to an authenticated top-level `IvmProved` contract execution.
    ///
    /// The caller must invoke this only while deriving or deterministically replaying an
    /// `Executable::IvmProved` payload. Merely executing a contract, or presenting an unbound
    /// generic IVM image, must not grant the capability because the resulting overlay would not
    /// yet be committed by an execution proof.
    pub(crate) fn enable_sccp_recording_for_ivm_proved_execution(
        &mut self,
    ) -> Result<(), ivm::VMError> {
        if !matches!(self.execution_class, HostExecutionClass::Contract)
            || !self.has_root_contract_execution_context()
        {
            return Err(ivm::VMError::PermissionDenied);
        }
        self.execution_class = HostExecutionClass::IvmProvedContract;
        Ok(())
    }

    /// Preserve the immutable dispatch authorization for every effect emitted by this frame.
    pub(crate) fn set_contract_entrypoint_authorization(
        &mut self,
        authorization: Option<ContractEntrypointAuthorizationSnapshot>,
    ) {
        if authorization.is_none()
            && matches!(self.execution_class, HostExecutionClass::IvmProvedContract)
        {
            self.execution_class = if self.current_contract_runtime_context.is_some() {
                HostExecutionClass::Contract
            } else {
                HostExecutionClass::Generic
            };
        }
        if let (Some(context), Some(authorization)) = (
            self.current_contract_runtime_context.as_ref(),
            authorization.as_ref(),
        ) {
            debug_assert_eq!(context.contract_address, authorization.contract_address);
            debug_assert_eq!(context.contract_alias, authorization.contract_alias);
            debug_assert_eq!(context.entrypoint, authorization.entrypoint);
        }
        self.current_entrypoint_authorization = authorization;
    }

    /// Seed deployed contract records for nested resolution when no live query view is available.
    pub(crate) fn set_bound_contract_records_by_subject_snapshot(
        &mut self,
        snapshot: BTreeMap<AccountId, crate::smartcontracts::code::BoundContractRecord>,
    ) {
        self.bound_contract_records_by_subject = snapshot;
    }

    /// Stage successful consumption of a consensus-validated lifecycle transition.
    ///
    /// The caller validates the exact pending record before VM execution and again before live
    /// apply. Recording the physical marker as a durable read makes block-start overlays rebuild
    /// if another transaction consumes or replaces the transition first. The tombstone is only
    /// exported when the VM run succeeds and its host artifacts are drained.
    pub(crate) fn set_contract_lifecycle_transition(
        &mut self,
        contract_address: &iroha_data_model::smart_contract::ContractAddress,
        _transition: crate::smartcontracts::code::PendingContractLifecycle,
    ) {
        debug_assert_eq!(
            self.current_contract_runtime_context
                .as_ref()
                .map(|context| &context.contract_address),
            Some(contract_address),
            "lifecycle transition must belong to the bound runtime contract"
        );
        let marker = crate::smartcontracts::code::contract_lifecycle_state_key(contract_address);
        if self.access_log_enabled {
            self.insert_access_read_key(format!("lifecycle:{contract_address}"));
            self.insert_access_write_key(format!("lifecycle:{contract_address}"));
            self.insert_access_durable_read_path(marker.to_string());
        }
        self.stage_durable_state_update(marker, None);
    }

    /// Bind an authenticated deployed runtime subject and its selected authorization snapshot.
    pub(crate) fn bind_contract_runtime_context(
        &mut self,
        contract_subject: AccountId,
        authorization: ContractEntrypointAuthorizationSnapshot,
    ) {
        self.execution_class = HostExecutionClass::Contract;
        self.current_contract_runtime_context = Some(ContractRuntimeExecutionContext {
            contract_address: authorization.contract_address.clone(),
            contract_subject,
            contract_alias: authorization.contract_alias.clone(),
            entrypoint: authorization.entrypoint.clone(),
        });
        self.current_entrypoint_authorization = Some(authorization);
    }

    fn clear_contract_runtime_binding(&mut self) {
        self.execution_class = HostExecutionClass::Generic;
        self.current_contract_runtime_context = None;
        self.current_entrypoint_authorization = None;
    }

    fn verified_deployed_contract_runtime_identity(
        &self,
        state: &impl StateReadOnly,
        contract_address: &ContractAddress,
        expected_alias: Option<&ContractAlias>,
        contract: &ivm::PreparedContract,
    ) -> Result<
        (
            crate::smartcontracts::code::BoundContractIdentity,
            AccountId,
        ),
        ValidationFail,
    > {
        let identity =
            crate::smartcontracts::code::fetch_bound_contract_identity(state, contract_address)
                .ok_or_else(|| {
                    ValidationFail::NotPermitted(format!(
                        "contract instance `{contract_address}` has no valid live identity binding"
                    ))
                })?;
        if identity.contract_alias.as_ref() != expected_alias {
            return Err(ValidationFail::NotPermitted(format!(
                "contract instance `{contract_address}` alias changed before runtime binding"
            )));
        }
        if identity.code_hash != contract.code_hash() {
            return Err(ValidationFail::NotPermitted(format!(
                "contract instance `{contract_address}` code binding changed before runtime binding"
            )));
        }
        let contract_subject =
            crate::smartcontracts::code::fetch_bound_contract_subject(state, contract_address)
                .ok_or_else(|| {
                    ValidationFail::NotPermitted(format!(
                        "contract instance `{contract_address}` has no valid subject binding"
                    ))
                })?;
        Ok((identity, contract_subject))
    }

    /// Revalidate and bind a transaction-capable deployed contract runtime against one immutable
    /// state view.
    ///
    /// App-facing simulation paths use this boundary instead of constructing runtime provenance
    /// from caller-supplied address, alias, code hash, subject, or permission fields. Read-only
    /// selectors are deliberately rejected here and must use the view-specific boundary below.
    /// A rejected rebind clears any earlier provenance so callers cannot accidentally execute
    /// under a stale authorization snapshot.
    ///
    /// # Errors
    /// Returns an error if the live identity, alias, subject, or code binding is absent or changed;
    /// if the selector is not a transaction-capable entrypoint; if its lifecycle is unavailable;
    /// or if the host authority lacks its state-derived permission.
    pub fn bind_authorized_deployed_contract_runtime_context(
        &mut self,
        state: &impl StateReadOnly,
        contract_address: &ContractAddress,
        expected_alias: Option<&ContractAlias>,
        contract: &ivm::PreparedContract,
        selector: &str,
    ) -> Result<(), ValidationFail> {
        self.clear_contract_runtime_binding();
        let (identity, contract_subject) = self.verified_deployed_contract_runtime_identity(
            state,
            contract_address,
            expected_alias,
            contract,
        )?;
        let authorization = crate::executor::authorize_prepared_contract_selector(
            state.world(),
            &self.authority,
            contract,
            selector,
            &identity,
        )?;
        let descriptor = contract.entrypoint_descriptor(selector).ok_or_else(|| {
            ValidationFail::NotPermitted(format!("unknown contract entrypoint `{selector}`"))
        })?;
        crate::smartcontracts::code::ensure_contract_entrypoint_lifecycle(
            state.world(),
            contract_address,
            identity.code_hash,
            descriptor.kind,
        )?;
        self.bind_contract_runtime_context(contract_subject, authorization);
        Ok(())
    }

    /// Revalidate and bind a read-only deployed contract view against one immutable state view.
    ///
    /// This boundary captures the same live identity and subject provenance as transaction
    /// simulation while requiring the selected artifact entrypoint to be declared as `view`.
    /// Rejection clears any previously bound runtime provenance.
    ///
    /// # Errors
    /// Returns an error if the live identity, alias, subject, or code binding is absent or changed;
    /// if the selector is not a read-only view; if the lifecycle blocks views; or if the host
    /// authority lacks its state-derived permission.
    pub fn bind_authorized_deployed_contract_view_runtime_context(
        &mut self,
        state: &impl StateReadOnly,
        contract_address: &ContractAddress,
        expected_alias: Option<&ContractAlias>,
        contract: &ivm::PreparedContract,
        selector: &str,
    ) -> Result<(), ValidationFail> {
        self.clear_contract_runtime_binding();
        let (identity, contract_subject) = self.verified_deployed_contract_runtime_identity(
            state,
            contract_address,
            expected_alias,
            contract,
        )?;
        let authorization = crate::executor::authorize_prepared_contract_view_selector(
            state.world(),
            &self.authority,
            contract,
            selector,
            &identity,
        )?;
        crate::smartcontracts::code::ensure_contract_ready_for_view(
            state.world(),
            contract_address,
            identity.code_hash,
        )?;
        self.bind_contract_runtime_context(contract_subject, authorization);
        self.execution_class = HostExecutionClass::View;
        Ok(())
    }

    /// Share the outer runtime's bounded immutable contract-artifact cache.
    pub fn set_prepared_contract_cache(&mut self, cache: PreparedContractCache) {
        self.prepared_contract_cache = cache;
    }

    /// Enable access logging for prepass execution.
    #[must_use]
    pub fn with_access_logging(mut self) -> Self {
        self.access_log_enabled = true;
        self
    }

    /// Snapshot the transport capabilities negotiated during streaming handshakes.
    pub fn record_transport_caps_snapshot(
        &mut self,
        snapshot: TransportCapabilityResolutionSnapshot,
    ) {
        self.transport_caps_snapshot = Some(snapshot);
    }

    /// Snapshot the negotiated capability flags from streaming negotiation.
    pub fn record_negotiated_caps_snapshot(&mut self, caps: CapabilityFlags) {
        self.negotiated_caps_snapshot = Some(caps);
    }

    /// Latest transport capability snapshot recorded by the host.
    #[must_use]
    pub fn transport_caps_snapshot(&self) -> Option<&TransportCapabilityResolutionSnapshot> {
        self.transport_caps_snapshot.as_ref()
    }

    /// Latest negotiated capability flags recorded by the host.
    #[must_use]
    pub fn negotiated_caps_snapshot(&self) -> Option<&CapabilityFlags> {
        self.negotiated_caps_snapshot.as_ref()
    }

    /// Snapshot the AXT proof cache for diagnostics/tests.
    #[cfg(any(test, feature = "iroha-core-tests"))]
    pub fn axt_proof_cache_snapshot(&self) -> Vec<AxtProofCacheSnapshot> {
        self.axt_proof_cache
            .iter()
            .map(|(dsid, entry)| AxtProofCacheSnapshot {
                dsid: *dsid,
                digest: entry.digest,
                expiry_slot: entry.expiry_slot,
                verified_slot: entry.verified_slot,
                manifest_root: entry.manifest_root,
                valid: entry.valid,
                status: entry.status,
            })
            .collect()
    }

    /// Seed the NFT sequence counter used by sample syscalls so ids remain unique across calls.
    pub fn set_nft_seq_base(&mut self, base: u64) {
        self.nft_seq = base;
    }

    /// Return the next deterministic NFT sequence after this host's completed execution.
    #[must_use]
    pub(crate) fn next_nft_sequence(&self) -> u64 {
        self.nft_seq
    }

    /// Update cryptography configuration and propagate toggles to the helper host.
    pub fn set_crypto_config(&mut self, crypto: Arc<iroha_config::parameters::actual::Crypto>) {
        self.crypto = crypto;
        self.default
            .set_sm_enabled(self.crypto.sm_helpers_enabled());
        apply_sm_openssl_preview(self.crypto.enable_sm_openssl_preview);
        self.notify_telemetry_crypto_config();
    }

    /// Override the configured AXT timing (slot length + skew tolerance).
    ///
    /// A successful timing replacement aborts any active AXT envelope. The
    /// guest must issue `AXT_BEGIN` again before recording proofs under the new
    /// timing.
    ///
    /// # Errors
    ///
    /// Returns [`AxtPolicySnapshotValidationError`] without changing the host
    /// when an installed snapshot is no longer canonical.
    pub fn set_axt_timing(
        &mut self,
        timing: iroha_config::parameters::actual::NexusAxt,
    ) -> Result<(), AxtPolicySnapshotValidationError> {
        let policy = self
            .axt_policy_snapshot
            .as_ref()
            .map(|snapshot| {
                ivm::axt::SnapshotAxtPolicy::new_with_timing(
                    snapshot,
                    timing.slot_length_ms,
                    timing.max_clock_skew_ms,
                )
            })
            .transpose()?;
        self.axt_timing = timing;
        if let (Some(snapshot), Some(policy)) = (self.axt_policy_snapshot.clone(), policy) {
            self.install_validated_axt_policy_snapshot(&snapshot, policy);
        } else {
            self.abort_active_axt_envelope_for_policy_change();
            self.clear_axt_proof_cache();
        }
        self.note_axt_proof_cache_event(AXT_PROOF_CACHE_CLEARED);
        Ok(())
    }

    /// Set the AXT timing configuration and return the updated host (builder style).
    ///
    /// A successful timing replacement aborts any active AXT envelope.
    ///
    /// # Errors
    ///
    /// Returns [`AxtPolicySnapshotValidationError`] when an installed snapshot
    /// is no longer canonical.
    pub fn with_axt_timing(
        mut self,
        timing: iroha_config::parameters::actual::NexusAxt,
    ) -> Result<Self, AxtPolicySnapshotValidationError> {
        self.set_axt_timing(timing)?;
        Ok(self)
    }

    /// Override the default allow-all AXT policy (e.g., in tests or when wiring UAID manifests).
    ///
    /// Replacing the policy aborts any active AXT envelope.
    #[must_use]
    pub fn with_axt_policy(mut self, policy: Arc<dyn ivm::axt::AxtPolicy>) -> Self {
        self.abort_active_axt_envelope_for_policy_change();
        self.axt_policy = policy;
        self.axt_policy_snapshot = None;
        self.clear_axt_proof_cache();
        self
    }

    /// Override the default AXT policy using a Space Directory snapshot.
    ///
    /// A successful snapshot replacement aborts any active AXT envelope.
    ///
    /// # Errors
    ///
    /// Returns [`AxtPolicySnapshotValidationError`] when the snapshot is not
    /// canonically ordered or its version does not bind its exact entries.
    pub fn with_axt_policy_snapshot(
        mut self,
        snapshot: &AxtPolicySnapshot,
    ) -> Result<Self, AxtPolicySnapshotValidationError> {
        let policy = ivm::axt::SnapshotAxtPolicy::new_with_timing(
            snapshot,
            self.axt_timing.slot_length_ms,
            self.axt_timing.max_clock_skew_ms,
        )?;
        self.install_validated_axt_policy_snapshot(snapshot, policy);
        Ok(self)
    }

    fn install_validated_axt_policy_snapshot(
        &mut self,
        snapshot: &AxtPolicySnapshot,
        policy: ivm::axt::SnapshotAxtPolicy,
    ) {
        self.abort_active_axt_envelope_for_policy_change();
        self.axt_policy = Arc::new(policy);
        self.axt_policy_snapshot = Some(snapshot.clone());
        self.clear_axt_proof_cache();
        self.axt_proof_cache_slot = Self::policy_current_slot(snapshot);
    }

    fn clear_axt_proof_cache(&mut self) {
        for (dsid, entry) in core::mem::take(Arc::make_mut(&mut self.axt_proof_cache)) {
            self.clear_axt_proof_cache_state(dsid, &entry);
        }
        self.axt_proof_cache_slot = None;
    }

    /// Drop an in-progress envelope when its proof-validation assumptions change.
    ///
    /// Proofs already recorded in the envelope were accepted under the previous
    /// policy and timing. Keeping them across a replacement would allow a
    /// mixed-policy envelope to commit.
    fn abort_active_axt_envelope_for_policy_change(&mut self) {
        self.axt_state = None;
    }

    /// Refresh the active AXT policy snapshot without rebuilding the host.
    ///
    /// A successful refresh clears proof caches and aborts any active AXT
    /// envelope. The guest must issue `AXT_BEGIN` again before recording proofs
    /// under the refreshed policy.
    ///
    /// # Errors
    ///
    /// Returns [`AxtPolicySnapshotValidationError`] without changing the host
    /// when the supplied snapshot is not canonical.
    pub fn refresh_axt_policy_snapshot(
        &mut self,
        snapshot: &AxtPolicySnapshot,
    ) -> Result<(), AxtPolicySnapshotValidationError> {
        let policy = ivm::axt::SnapshotAxtPolicy::new_with_timing(
            snapshot,
            self.axt_timing.slot_length_ms,
            self.axt_timing.max_clock_skew_ms,
        )?;
        self.install_validated_axt_policy_snapshot(snapshot, policy);
        self.note_axt_proof_cache_event(AXT_PROOF_CACHE_CLEARED);
        Ok(())
    }

    /// Attach static AMX program analysis for budget enforcement.
    pub fn set_amx_analysis(&mut self, analysis: ProgramAnalysis) {
        self.amx_analysis = Some(analysis);
    }

    /// Override AMX budget limits (used for config plumbing and tests).
    pub fn set_amx_limits(&mut self, limits: AmxLimits) {
        self.amx_limits = limits;
    }

    /// Take and clear the last recorded AMX budget violation (if any).
    pub(crate) fn take_amx_budget_violation(&mut self) -> Option<AmxBudgetViolation> {
        self.amx_budget_violation.take()
    }

    /// Take and clear the last recorded AXT rejection (if any).
    pub(crate) fn take_axt_reject(&mut self) -> Option<AxtRejectContext> {
        self.last_axt_reject.take()
    }

    /// Expose the last recorded AMX budget violation for tests.
    #[cfg(any(test, feature = "iroha-core-tests"))]
    pub fn take_amx_budget_violation_for_tests(&mut self) -> Option<AmxBudgetViolation> {
        self.take_amx_budget_violation()
    }

    /// Expose the last recorded AXT rejection for tests.
    #[cfg(any(test, feature = "iroha-core-tests"))]
    pub fn take_axt_reject_for_tests(&mut self) -> Option<AxtRejectContext> {
        self.take_axt_reject()
    }

    /// Expose cached proof validity for tests.
    #[cfg(any(test, feature = "iroha-core-tests"))]
    pub fn axt_cached_proof_status(&self, dsid: DataSpaceId) -> Option<(bool, Option<[u8; 32]>)> {
        self.axt_proof_cache
            .get(&dsid)
            .map(|entry| (entry.valid, entry.manifest_root))
    }

    /// Expose recorded AXT proofs for tests.
    #[cfg(any(test, feature = "iroha-core-tests"))]
    pub fn axt_recorded_proof_payload(&self, dsid: DataSpaceId) -> Option<Vec<u8>> {
        self.axt_state
            .as_ref()
            .and_then(|state| state.proofs().get(&dsid))
            .map(|blob| blob.payload.clone())
    }

    pub(crate) fn amx_limits_from_config(
        pipeline: &iroha_config::parameters::actual::Pipeline,
    ) -> AmxLimits {
        AmxLimits {
            per_dataspace_budget_ms: pipeline.amx_per_dataspace_budget_ms,
            group_budget_ms: pipeline.amx_group_budget_ms,
            per_instruction_ns: pipeline.amx_per_instruction_ns,
            per_memory_access_ns: pipeline.amx_per_memory_access_ns,
            per_syscall_ns: pipeline.amx_per_syscall_ns,
        }
    }

    /// Derive an AXT policy snapshot from the Space Directory and lane catalog.
    ///
    /// The snapshot is built from active capability manifests per dataspace;
    /// entries are keyed by dataspace id and use the lane catalog to map to the
    /// target lane. When multiple manifests are active for the same dataspace,
    /// the newest activation epoch wins. Manifest roots are taken directly from
    /// the recorded manifest hash. Handle-era minima use the manifest activation
    /// epoch and the current slot falls back to the committed block height so
    /// expiry checks remain deterministic even before a dedicated slot clock is
    /// plumbed through. When bindings exist without an active manifest we still
    /// emit a zeroed manifest root to ensure lane gating remains active.
    #[must_use]
    pub fn derive_axt_policy_snapshot_from_directory(
        state: &(impl StateReadOnly + ?Sized),
    ) -> Option<AxtPolicySnapshot> {
        use std::collections::{BTreeMap, btree_map::Entry};

        let mut lane_for_dataspace = BTreeMap::new();
        let nexus = state.nexus();
        let state_height = u64::try_from(state.height()).unwrap_or(u64::MAX);
        for lane in nexus.lane_catalog.lanes() {
            let Some(dataspace_id) =
                crate::state::nexus_active_lane_dataspace_at_height(lane.id, nexus, state_height)
            else {
                continue;
            };
            lane_for_dataspace.entry(dataspace_id).or_insert(lane.id);
        }

        if lane_for_dataspace.is_empty() {
            return None;
        }

        let mut bindings: BTreeMap<DataSpaceId, (AxtPolicyEntry, Option<u64>)> = BTreeMap::new();
        let current_slot = current_axt_slot_for_state(state);
        let manifests = WorldReadOnly::space_directory_manifests(state.world());
        let bindings_view = WorldReadOnly::uaid_dataspaces(state.world());
        for (uaid, manifest_set) in manifests.iter() {
            for (dsid, record) in manifest_set.iter() {
                if !record.is_active() {
                    continue;
                }
                let digest = record.manifest_hash.as_ref();
                let is_zero_sentinel = digest[..Hash::LENGTH - 1].iter().all(|byte| *byte == 0)
                    && digest[Hash::LENGTH - 1] == 1;
                if is_zero_sentinel {
                    iroha_logger::warn!(
                        %uaid,
                        dataspace_id = dsid.as_u64(),
                        "Skipping AXT policy entry for Space Directory manifest with zeroed hash"
                    );
                    continue;
                }
                let Some(&target_lane) = lane_for_dataspace.get(dsid) else {
                    continue;
                };

                let mut manifest_root = [0u8; 32];
                manifest_root.copy_from_slice(record.manifest_hash.as_ref());

                let entry = AxtPolicyEntry {
                    manifest_root,
                    target_lane,
                    min_handle_era: record
                        .lifecycle
                        .activated_epoch
                        .unwrap_or(record.manifest.activation_epoch),
                    min_sub_nonce: 0,
                    current_slot,
                };
                let activated_epoch = record.lifecycle.activated_epoch;
                match bindings.entry(*dsid) {
                    Entry::Vacant(slot) => {
                        slot.insert((entry, activated_epoch));
                    }
                    Entry::Occupied(mut slot) => {
                        let replace = match (activated_epoch, slot.get().1) {
                            (Some(newer), Some(prev)) => newer >= prev,
                            (Some(_), None) => true,
                            (None, _) => false,
                        };
                        if replace {
                            slot.insert((entry, activated_epoch));
                        }
                    }
                }
            }
        }

        for (_uaid, binding_for_uaid) in bindings_view.iter() {
            // Ensure each bound dataspace gets a policy entry even when the manifest is missing.
            for (dsid, _) in binding_for_uaid.iter() {
                if bindings.contains_key(dsid) {
                    continue;
                }
                let Some(&target_lane) = lane_for_dataspace.get(dsid) else {
                    continue;
                };
                bindings.insert(
                    *dsid,
                    (
                        AxtPolicyEntry {
                            manifest_root: [0; 32],
                            target_lane,
                            min_handle_era: 0,
                            min_sub_nonce: 0,
                            current_slot,
                        },
                        None,
                    ),
                );
            }
        }

        if bindings.is_empty() {
            return None;
        }

        let entries: Vec<AxtPolicyBinding> = bindings
            .into_iter()
            .map(|(dsid, (policy, _))| AxtPolicyBinding { dsid, policy })
            .collect();
        let version = AxtPolicySnapshot::compute_version(&entries);
        Some(AxtPolicySnapshot { version, entries })
    }

    /// Load an AXT policy snapshot from cached WSV entries when available.
    #[must_use]
    pub fn axt_policy_snapshot_from_state(state: &impl StateReadOnly) -> Option<AxtPolicySnapshot> {
        let current_slot = current_axt_slot_for_state(state);
        let (snapshot, cache_event) = {
            let policies = state.world().axt_policies();
            if policies.is_empty() {
                (
                    Self::derive_axt_policy_snapshot_from_directory(state),
                    AxtPolicyCacheEvent::CacheMiss,
                )
            } else {
                let nexus = state.nexus();
                let state_height = u64::try_from(state.height()).unwrap_or(u64::MAX);
                let mut entries: Vec<_> = policies
                    .iter()
                    .filter_map(|(dsid, policy)| {
                        let active_dataspace = crate::state::nexus_active_lane_dataspace_at_height(
                            policy.target_lane,
                            nexus,
                            state_height,
                        )?;
                        if active_dataspace != *dsid {
                            return None;
                        }
                        let mut policy = *policy;
                        policy.current_slot = current_slot;
                        Some(AxtPolicyBinding {
                            dsid: *dsid,
                            policy,
                        })
                    })
                    .collect();
                entries.sort_by_key(|entry| entry.dsid);
                if entries.is_empty() {
                    (
                        Self::derive_axt_policy_snapshot_from_directory(state),
                        AxtPolicyCacheEvent::CacheMiss,
                    )
                } else {
                    let version = AxtPolicySnapshot::compute_version(&entries);
                    (
                        Some(AxtPolicySnapshot { version, entries }),
                        AxtPolicyCacheEvent::CacheHit,
                    )
                }
            }
        };

        #[cfg(feature = "telemetry")]
        {
            let telemetry = state.metrics();
            telemetry.note_axt_policy_snapshot_cache_event(cache_event.label());
            if let Some(ref snapshot) = snapshot {
                telemetry.set_axt_policy_snapshot_version(snapshot);
            } else {
                let default_snapshot = AxtPolicySnapshot::default();
                telemetry.set_axt_policy_snapshot_version(&default_snapshot);
            }
        }
        #[cfg(not(feature = "telemetry"))]
        let _ = cache_event;

        snapshot
    }

    #[doc(hidden)]
    pub fn force_sm_enabled_for_tests(&mut self, enabled: bool) {
        #[cfg(feature = "sm")]
        {
            use iroha_config::parameters::defaults::crypto as defaults;
            use iroha_crypto::Algorithm;

            fn adjust(cfg: &mut iroha_config::parameters::actual::Crypto, enabled: bool) {
                if enabled {
                    if !cfg
                        .allowed_signing
                        .iter()
                        .any(|algo| matches!(algo, Algorithm::Sm2))
                    {
                        cfg.allowed_signing.push(Algorithm::Sm2);
                    }
                    cfg.allowed_signing.sort();
                    cfg.allowed_signing.dedup();
                    if !cfg.default_hash.eq_ignore_ascii_case("sm3-256") {
                        cfg.default_hash = "sm3-256".to_owned();
                    }
                    if cfg.sm2_distid_default.trim().is_empty() {
                        cfg.sm2_distid_default = defaults::sm2_distid_default();
                    }
                } else {
                    cfg.allowed_signing
                        .retain(|algo| !matches!(algo, Algorithm::Sm2));
                    if cfg.default_hash.eq_ignore_ascii_case("sm3-256") {
                        cfg.default_hash = defaults::default_hash();
                    }
                }
            }

            if let Some(cfg) = Arc::get_mut(&mut self.crypto) {
                adjust(cfg, enabled);
            } else {
                let mut cfg = iroha_config::parameters::actual::Crypto::default();
                adjust(&mut cfg, enabled);
                self.crypto = Arc::new(cfg);
            }
        }
        #[cfg(not(feature = "sm"))]
        {
            let _ = enabled;
        }

        self.default
            .set_sm_enabled(self.crypto.sm_helpers_enabled());
    }

    /// Configure Halo2 verification limits for forwarded `ZK_VERIFY` syscalls
    /// using `iroha_config.zk.halo2` values.
    pub fn set_halo2_config(&mut self, cfg: &iroha_config::parameters::actual::Halo2) {
        let curve = match cfg.curve {
            iroha_config::parameters::actual::ZkCurve::Pallas => ivm::host::ZkCurve::Pallas,
            iroha_config::parameters::actual::ZkCurve::Pasta => ivm::host::ZkCurve::Pasta,
            iroha_config::parameters::actual::ZkCurve::Goldilocks => ivm::host::ZkCurve::Goldilocks,
            iroha_config::parameters::actual::ZkCurve::Bn254 => ivm::host::ZkCurve::Bn254,
        };
        let backend = match cfg.backend {
            iroha_config::parameters::actual::Halo2Backend::Ipa => ivm::host::ZkHalo2Backend::Ipa,
        };
        let new_cfg = ivm::host::ZkHalo2Config {
            enabled: cfg.enabled,
            curve,
            backend,
            max_k: cfg.max_k,
            verifier_budget_ms: cfg.verifier_budget_ms,
            verifier_max_batch: cfg.verifier_max_batch,
            max_envelope_bytes: cfg.max_envelope_bytes,
            max_proof_bytes: cfg.max_proof_bytes,
            max_transcript_label_len: cfg.max_transcript_label_len,
            enforce_transcript_label_ascii: cfg.enforce_transcript_label_ascii,
        };
        self.halo2_config = new_cfg;
        self.default.set_zk_halo2_config(new_cfg);
        self.notify_telemetry_halo2_config();
    }

    /// Configure STARK verification limits for forwarded `ZK_VERIFY` syscalls.
    pub fn set_stark_config(&mut self, cfg: &iroha_config::parameters::actual::Stark) {
        self.stark_config = *cfg;
    }

    /// Configure all ZK verification limits for forwarded `ZK_VERIFY` syscalls.
    pub fn set_zk_config(&mut self, cfg: &iroha_config::parameters::actual::Zk) {
        let schedule = ivm::gas::ZkGasScheduleV1::from_rates(
            cfg.gas.proof_base,
            cfg.gas.per_public_input,
            cfg.gas.per_proof_byte,
        );
        self.zk_gas_schedule = schedule;
        self.default.set_zk_gas_schedule(schedule);
        self.set_halo2_config(&cfg.halo2);
        self.set_stark_config(&cfg.stark);
    }

    /// Return the immutable ZK gas schedule snapshot selected for this host.
    #[must_use]
    pub const fn zk_gas_schedule(&self) -> ivm::gas::ZkGasScheduleV1 {
        self.zk_gas_schedule
    }

    #[cfg(feature = "telemetry")]
    /// Attach a telemetry sink to the host and align it with the current SM state toggle.
    pub fn set_telemetry(&mut self, telemetry: StateTelemetry) {
        self.telemetry = Some(telemetry);
        self.align_telemetry_snapshot();
    }

    #[cfg(feature = "telemetry")]
    fn notify_telemetry_crypto_config(&self) {
        if let Some(telemetry) = self.telemetry.as_ref() {
            telemetry.set_sm_openssl_preview(self.crypto.enable_sm_openssl_preview);
        }
    }

    #[cfg(not(feature = "telemetry"))]
    fn notify_telemetry_crypto_config(&self) {
        let _ = self;
    }

    #[cfg(feature = "telemetry")]
    fn notify_telemetry_halo2_config(&self) {
        if let Some(telemetry) = self.telemetry.as_ref() {
            telemetry.set_halo2_runtime_config(self.halo2_config);
        }
    }

    #[cfg(not(feature = "telemetry"))]
    fn notify_telemetry_halo2_config(&self) {
        let _ = self;
    }

    #[cfg(feature = "telemetry")]
    fn align_telemetry_snapshot(&mut self) {
        if let Some(telemetry) = self.telemetry.as_ref() {
            telemetry.set_sm_openssl_preview(self.crypto.enable_sm_openssl_preview);
            telemetry.set_halo2_runtime_config(self.halo2_config);
        }
    }

    pub(crate) fn clear_axt_reject(&mut self) {
        self.last_axt_reject = None;
    }

    fn record_axt_reject_detail(
        &mut self,
        reason: AxtRejectReason,
        dataspace: Option<DataSpaceId>,
        lane: Option<LaneId>,
        detail: impl Into<String>,
        next_min_handle_era: Option<u64>,
        next_min_sub_nonce: Option<u64>,
    ) {
        let detail = detail.into();
        let ctx = AxtRejectContext {
            reason,
            dataspace,
            lane,
            snapshot_version: self.current_axt_policy_version(),
            detail,
            next_min_handle_era,
            next_min_sub_nonce,
        };
        #[cfg(feature = "telemetry")]
        if let Some(telemetry) = self.telemetry.as_ref() {
            if let (Some(lane), Some(snapshot_version)) = (lane, ctx.snapshot_version) {
                telemetry.note_axt_policy_reject(lane, reason, snapshot_version);
            }
            if let (Some(dsid), Some(lane), Some(min_handle_era), Some(min_sub_nonce)) =
                (dataspace, lane, next_min_handle_era, next_min_sub_nonce)
            {
                telemetry.set_axt_reject_hint(dsid, lane, min_handle_era, min_sub_nonce, reason);
            }
        }
        iroha_logger::warn!(
            target = "iroha::axt",
            reason = reason.label(),
            snapshot_version = ?ctx.snapshot_version,
            ?dataspace,
            ?lane,
            detail = %ctx.detail,
            next_min_handle_era = ?ctx.next_min_handle_era,
            next_min_sub_nonce = ?ctx.next_min_sub_nonce,
            "AXT policy rejection recorded"
        );
        self.last_axt_reject = Some(ctx);
    }

    fn record_axt_reject(
        &mut self,
        reason: AxtRejectReason,
        dataspace: Option<DataSpaceId>,
        lane: Option<LaneId>,
        detail: impl Into<String>,
    ) {
        self.record_axt_reject_detail(reason, dataspace, lane, detail, None, None);
    }
    #[cfg(feature = "telemetry")]
    fn sm_labels(number: u32) -> (&'static str, &'static str) {
        match number {
            ivm::syscalls::SYSCALL_SM3_HASH => ("hash", "-"),
            ivm::syscalls::SYSCALL_SM2_VERIFY => ("verify", "-"),
            ivm::syscalls::SYSCALL_SM4_GCM_SEAL => ("seal", "gcm"),
            ivm::syscalls::SYSCALL_SM4_GCM_OPEN => ("open", "gcm"),
            ivm::syscalls::SYSCALL_SM4_CCM_SEAL => ("seal", "ccm"),
            ivm::syscalls::SYSCALL_SM4_CCM_OPEN => ("open", "ccm"),
            _ => ("other", "-"),
        }
    }

    #[cfg(feature = "telemetry")]
    fn sm_error_reason(error: &ivm::VMError) -> &'static str {
        use ivm::VMError::*;
        match error {
            PermissionDenied => "permission_denied",
            NoritoInvalid => "norito_invalid",
            DecodeError => "decode_error",
            OutOfGas => "out_of_gas",
            OutOfMemory => "out_of_memory",
            MemoryAccessViolation { .. } | MemoryOutOfBounds | MemoryPermissionDenied => {
                "memory_violation"
            }
            NotImplemented { .. } => "not_implemented",
            UnknownSyscall(_) => "unknown_syscall",
            PrivacyViolation => "privacy_violation",
            VectorExtensionDisabled => "vector_disabled",
            ZkExtensionDisabled => "zk_disabled",
            _ => "other",
        }
    }

    #[cfg(feature = "telemetry")]
    fn record_sm_syscall<T>(
        telemetry: &StateTelemetry,
        number: u32,
        result: &Result<T, ivm::VMError>,
    ) {
        let (kind, mode) = Self::sm_labels(number);
        match result {
            Ok(_) => telemetry.note_sm_syscall_success(kind, mode),
            Err(err) => {
                let reason = Self::sm_error_reason(err);
                telemetry.note_sm_syscall_failure(kind, mode, reason);
            }
        }
    }

    /// Set chain id for VRF binding. When set, the underlying `DefaultHost` will
    /// enforce and use this chain id for VRF prehashing.
    pub fn set_chain_id(&mut self, chain: &iroha_data_model::ChainId) {
        // Mutably set chain id in the underlying DefaultHost (no reset of other state)
        self.default
            .set_chain_id_bytes(chain.to_string().into_bytes());
        self.chain_id_bytes = chain.to_string().into_bytes();
    }

    /// Provide public inputs retrievable via `SYSCALL_GET_PUBLIC_INPUT`.
    #[must_use]
    pub fn with_public_inputs(mut self, inputs: BTreeMap<Name, Vec<u8>>) -> Self {
        self.set_public_inputs(inputs);
        self
    }

    /// Replace the public input map used by `SYSCALL_GET_PUBLIC_INPUT`.
    pub fn set_public_inputs(&mut self, inputs: BTreeMap<Name, Vec<u8>>) {
        self.public_inputs = Self::public_inputs_from_tlvs(inputs);
    }

    /// Refresh the public input registry from on-chain parameters when present.
    pub fn set_public_inputs_from_parameters(&mut self, params: &Parameters) {
        if let Some(map) = Self::public_inputs_from_parameters(params) {
            self.public_inputs = map;
        }
    }

    fn public_inputs_from_tlvs(
        inputs: BTreeMap<Name, Vec<u8>>,
    ) -> BTreeMap<Name, PublicInputRecord> {
        let mut map = BTreeMap::new();
        for (name, bytes) in inputs {
            match PublicInputRecord::from_tlv_bytes(bytes) {
                Ok(record) => {
                    map.insert(name, record);
                }
                Err(err) => {
                    iroha_logger::warn!(
                        %name,
                        ?err,
                        "Skipping invalid public input TLV"
                    );
                }
            }
        }
        map
    }

    fn public_inputs_from_parameters(
        params: &Parameters,
    ) -> Option<BTreeMap<Name, PublicInputRecord>> {
        let id = ivm_metadata::public_inputs_id();
        let custom = params.custom().get(&id)?;
        let entries = match custom
            .payload()
            .try_into_any_norito::<Vec<PublicInputDescriptor>>()
        {
            Ok(entries) => entries,
            Err(error) => {
                iroha_logger::warn!(
                    ?error,
                    "Failed to decode ivm_public_inputs custom parameter payload"
                );
                return Some(BTreeMap::new());
            }
        };
        let mut map = BTreeMap::new();
        for entry in entries {
            let name = entry.name.clone();
            match PublicInputRecord::from_descriptor(entry) {
                Ok((name, record)) => {
                    if map.insert(name.clone(), record).is_some() {
                        iroha_logger::warn!(
                            %name,
                            "Duplicate public input name in ivm_public_inputs registry"
                        );
                    }
                }
                Err(err) => {
                    iroha_logger::warn!(
                        %name,
                        ?err,
                        "Skipping invalid public input registry entry"
                    );
                }
            }
        }
        Some(map)
    }

    /// Install a read-only snapshot of ZK roots per asset for state-read syscalls.
    pub fn set_zk_roots_snapshot(&mut self, map: BTreeMap<AssetDefinitionId, Vec<[u8; 32]>>) {
        self.zk_roots = map;
    }

    /// Hydrate VRF epoch seed snapshots from world storage.
    pub fn set_vrf_epoch_seeds_from_world(&mut self, world: &impl WorldReadOnly) {
        self.vrf_epoch_seeds = world
            .vrf_epochs()
            .iter()
            .map(|(epoch, record)| (*epoch, record.seed))
            .collect();
    }

    /// Hydrate ZK snapshots (roots, elections, verifying keys) from a world view.
    ///
    /// # Errors
    /// Returns an error if an election shape or verifying key registry entry is inconsistent.
    pub(crate) fn set_zk_snapshots_from_world(
        &mut self,
        world: &impl WorldReadOnly,
        zk_cfg: &iroha_config::parameters::actual::Zk,
    ) -> Result<(), ivm::VMError> {
        let mut elections = BTreeMap::new();
        for (id, st) in world.elections().iter() {
            iroha_data_model::isi::zk::validate_election_tally_v1(st.options, st.tally.len())
                .map_err(|_| ivm::VMError::NoritoInvalid)?;
            elections.insert(id.clone(), (st.options, st.finalized, st.tally.clone()));
        }

        let mut roots = BTreeMap::new();
        for (ad, st) in world.zk_assets().iter() {
            roots.insert(ad.clone(), st.root_history.clone());
        }

        let mut vks = BTreeMap::new();
        for (id, rec) in world.verifying_keys().iter() {
            vks.insert(id.clone(), rec.clone());
        }
        self.set_verifying_keys(vks)?;
        self.set_zk_root_history_cap(zk_cfg.root_history_cap);
        self.set_zk_empty_root_policy(zk_cfg.empty_root_on_empty, zk_cfg.merkle_depth);
        self.set_zk_roots_snapshot(roots);
        self.set_zk_elections_snapshot(elections)?;
        Ok(())
    }

    /// Snapshot durable smart-contract state from the provided world view.
    pub fn set_durable_state_snapshot_from_world(&mut self, world: &impl WorldReadOnly) {
        self.durable_state_base = world
            .smart_contract_state()
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        self.durable_state_overlay.clear();
        self.durable_state_authorizations.clear();
    }

    /// Replace the durable smart-contract state snapshot with a prebuilt offline fixture.
    pub fn set_durable_state_snapshot(&mut self, snapshot: BTreeMap<StatePath, Vec<u8>>) {
        self.durable_state_base = snapshot;
        self.durable_state_overlay.clear();
        self.durable_state_authorizations.clear();
    }

    /// Set the chain id for ZK domain binding.
    pub fn set_chain_id_bytes(&mut self, chain_id: Vec<u8>) {
        self.chain_id_bytes = chain_id;
        self.default.set_chain_id_bytes(self.chain_id_bytes.clone());
    }

    /// Set the current manifest id for namespace binding.
    pub fn set_current_manifest_id(&mut self, manifest: Option<String>) {
        self.current_manifest_id = manifest;
    }

    /// Apply the active VK registry snapshot for verification-time binding.
    ///
    /// # Errors
    /// Returns an error when a stored commitment does not match the stored verifying key bytes.
    pub fn set_verifying_keys(
        &mut self,
        map: BTreeMap<VerifyingKeyId, VerifyingKeyRecord>,
    ) -> Result<(), ivm::VMError> {
        let mut records = BTreeMap::new();
        let mut prepared_by_commitment = BTreeMap::new();
        // Early sanity: ensure commitments and backend labels match the
        // production no-trusted-setup verifier policy.
        for (id, rec) in map {
            if !id.is_portable_registry_id() {
                return Err(ivm::VMError::NoritoInvalid);
            }
            let Some(registry_backend_tag) =
                crate::zk::verifier_backend_registry_tag_v1(id.backend.as_str())
            else {
                return Err(ivm::VMError::NoritoInvalid);
            };
            if registry_backend_tag != rec.backend {
                return Err(ivm::VMError::NoritoInvalid);
            }
            if rec.commitment.iter().all(|byte| *byte == 0)
                || rec.public_inputs_schema_hash.iter().all(|byte| *byte == 0)
            {
                return Err(ivm::VMError::NoritoInvalid);
            }
            if !Self::verifying_key_record_metadata_is_portable(&rec) {
                return Err(ivm::VMError::NoritoInvalid);
            }
            if rec.circuit_id.len() > iroha_data_model::zk::OPEN_VERIFY_DEFAULT_MAX_CIRCUIT_ID_BYTES
                || !iroha_data_model::zk::open_verify_circuit_id_is_portable(&rec.circuit_id)
                || iroha_data_model::zk::open_verify_circuit_id_uses_reserved_privacy_protocol_label_v1(
                    &rec.circuit_id,
                )
            {
                return Err(ivm::VMError::NoritoInvalid);
            }
            let backend_label = Self::backend_label_for_record(&id, &rec);
            if !Self::production_backend_label_matches_record(&backend_label, rec.backend) {
                return Err(ivm::VMError::NoritoInvalid);
            }
            if let Some(ref vk) = rec.key {
                let c = crate::zk::hash_vk(vk);
                if c != rec.commitment {
                    return Err(ivm::VMError::NoritoInvalid);
                }
            }
            let ipa_k = if crate::zk::is_stark_fri_v1_backend(&backend_label) {
                None
            } else {
                rec.key
                    .as_ref()
                    .and_then(|vk| Self::parse_zk1_ipa_k(&vk.bytes))
            };
            let commitment = rec.commitment;
            let record = Arc::new(rec);
            let prepared = PreparedVerifyingKey {
                record: Arc::clone(&record),
                backend_label: Arc::from(backend_label),
                ipa_k,
            };
            if prepared_by_commitment
                .insert(commitment, prepared)
                .is_some()
            {
                return Err(ivm::VMError::NoritoInvalid);
            }
            records.insert(id, record);
        }
        self.verifying_keys = records;
        self.prepared_verifying_keys = prepared_by_commitment;
        Ok(())
    }

    fn verifying_key_record_metadata_is_portable(rec: &VerifyingKeyRecord) -> bool {
        if !iroha_data_model::proof::verifying_key_id_field_is_portable(&rec.namespace) {
            return false;
        }
        if rec.owner_manifest_id.as_ref().is_some_and(|owner| {
            !iroha_data_model::proof::verifying_key_id_field_is_portable(owner)
        }) {
            return false;
        }
        let Some(gas_schedule_id) = rec.gas_schedule_id.as_deref() else {
            return false;
        };
        if !iroha_data_model::proof::verifying_key_id_field_is_portable(gas_schedule_id) {
            return false;
        }
        if rec
            .metadata_uri_cid
            .as_ref()
            .is_some_and(|uri| !Self::verifying_key_content_uri_is_portable(uri))
        {
            return false;
        }
        if rec
            .vk_bytes_cid
            .as_ref()
            .is_some_and(|uri| !Self::verifying_key_content_uri_is_portable(uri))
        {
            return false;
        }
        !matches!(
            (rec.activation_height, rec.withdraw_height),
            (Some(activation), Some(withdraw)) if withdraw <= activation
        )
    }

    fn verifying_key_content_uri_is_portable(uri: &str) -> bool {
        const MAX_URI_BYTES: usize = 512;

        if uri.is_empty()
            || uri.len() > MAX_URI_BYTES
            || uri.trim() != uri
            || uri
                .as_bytes()
                .iter()
                .any(|byte| !byte.is_ascii_graphic() || matches!(*byte, b'\\' | b'?' | b'#' | b'@'))
        {
            return false;
        }

        let body = uri
            .strip_prefix("ipfs://")
            .or_else(|| uri.strip_prefix("cid:"))
            .unwrap_or(uri);

        if body.is_empty()
            || body.starts_with('/')
            || body.ends_with('/')
            || body.contains("..")
            || body.contains("//")
        {
            return false;
        }

        body.split('/').all(|segment| {
            !segment.is_empty()
                && segment
                    .as_bytes()
                    .iter()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(*byte, b'-' | b'_' | b'.'))
        })
    }

    fn backend_label_for_record(id: &VerifyingKeyId, rec: &VerifyingKeyRecord) -> String {
        if let Some(ref vk) = rec.key {
            return vk.backend.clone();
        }
        let registry_backend = id.backend.as_str();
        if !registry_backend.is_empty() {
            return registry_backend.to_string();
        }
        if let Some(prefix) = rec.circuit_id.split(':').next() {
            if !prefix.is_empty() {
                return prefix.to_string();
            }
        }
        match rec.backend {
            BackendTag::Halo2IpaPasta => "halo2/ipa",
            BackendTag::Stark => "stark",
        }
        .to_string()
    }

    fn production_backend_label_matches_record(
        backend_label: &str,
        backend_tag: BackendTag,
    ) -> bool {
        matches!(backend_tag, BackendTag::Halo2IpaPasta | BackendTag::Stark)
            && crate::zk::verifier_backend_registry_tag_v1(backend_label)
                .is_some_and(|expected| expected == backend_tag)
    }

    #[cfg(test)]
    fn hash_vk_bytes(backend: &str, bytes: &[u8]) -> [u8; 32] {
        crate::zk::hash_vk_bytes(backend, bytes)
    }

    fn validate_envelope_header(
        &self,
        env: &iroha_data_model::zk::OpenVerifyEnvelope,
        payload_len: usize,
    ) -> Result<(), u64> {
        match env.backend {
            iroha_data_model::zk::BackendTag::Halo2IpaPasta => {
                if payload_len > self.halo2_config.max_envelope_bytes {
                    return Err(ivm::host::ERR_ENVELOPE_SIZE);
                }
                if !self.halo2_config.enabled {
                    return Err(ivm::host::ERR_DISABLED);
                }
                if self.halo2_config.backend != ivm::host::ZkHalo2Backend::Ipa {
                    return Err(ivm::host::ERR_BACKEND);
                }
            }
            iroha_data_model::zk::BackendTag::Stark => {
                if payload_len > self.stark_config.max_envelope_bytes {
                    return Err(ivm::host::ERR_ENVELOPE_SIZE);
                }
                if !self.stark_config.enabled {
                    return Err(ivm::host::ERR_DISABLED);
                }
            }
        }
        Ok(())
    }

    fn normalize_halo2_circuit_id(raw: &str) -> Option<String> {
        if raw.len() > iroha_data_model::zk::OPEN_VERIFY_DEFAULT_MAX_CIRCUIT_ID_BYTES
            || !iroha_data_model::zk::open_verify_circuit_id_is_portable(raw)
            || iroha_data_model::zk::open_verify_circuit_id_uses_reserved_privacy_protocol_label_v1(
                raw,
            )
        {
            return None;
        }
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        if let Some(rest) = trimmed.strip_prefix("halo2/pasta/ipa/") {
            return (!rest.is_empty()).then(|| trimmed.to_string());
        }
        if let Some(rest) = trimmed.strip_prefix("halo2/pasta/") {
            return (!rest.is_empty()).then(|| format!("halo2/pasta/ipa/{rest}"));
        }
        if let Some(rest) = trimmed.strip_prefix("halo2/ipa::") {
            return (!rest.is_empty()).then(|| format!("halo2/pasta/ipa/{rest}"));
        }
        if let Some(rest) = trimmed.strip_prefix("halo2/ipa:") {
            return (!rest.is_empty()).then(|| format!("halo2/pasta/ipa/{rest}"));
        }
        if let Some(rest) = trimmed.strip_prefix("halo2/ipa/") {
            return (!rest.is_empty()).then(|| format!("halo2/pasta/ipa/{rest}"));
        }
        Some(format!("halo2/pasta/ipa/{trimmed}"))
    }

    fn circuit_id_matches(backend: &str, record_id: &str, env_id: &str) -> bool {
        let is_admissible = |circuit_id: &str| {
            circuit_id.len() <= iroha_data_model::zk::OPEN_VERIFY_DEFAULT_MAX_CIRCUIT_ID_BYTES
                && iroha_data_model::zk::open_verify_circuit_id_is_portable(circuit_id)
                && !iroha_data_model::zk::open_verify_circuit_id_uses_reserved_privacy_protocol_label_v1(
                    circuit_id,
                )
        };
        if !is_admissible(record_id) || !is_admissible(env_id) {
            return false;
        }
        if backend == "halo2/ipa" {
            match (
                Self::normalize_halo2_circuit_id(record_id),
                Self::normalize_halo2_circuit_id(env_id),
            ) {
                (Some(rec), Some(env)) => rec == env,
                _ => record_id == env_id,
            }
        } else {
            record_id == env_id
        }
    }

    fn load_vk_record_any_namespace(
        &self,
        vk_commitment: [u8; 32],
    ) -> Result<PreparedVerifyingKey, u64> {
        let prepared = self
            .prepared_verifying_keys
            .get(&vk_commitment)
            .cloned()
            .ok_or(ivm::host::ERR_VK_MISSING)?;
        let active = self.current_block_height.map_or_else(
            || prepared.record.is_active(),
            |height| prepared.record.is_active_at(height),
        );
        if !active {
            return Err(ivm::host::ERR_VK_INACTIVE);
        }
        if !Self::production_backend_label_matches_record(
            prepared.backend_label.as_ref(),
            prepared.record.backend,
        ) {
            return Err(ivm::host::ERR_BACKEND);
        }
        Ok(prepared)
    }

    fn validate_proof_len(
        &self,
        vk_rec: &VerifyingKeyRecord,
        backend_label: &str,
        env: &iroha_data_model::zk::OpenVerifyEnvelope,
    ) -> Result<(), u64> {
        let proof_len_bytes = env.proof_bytes.len();
        let proof_limit = u32::try_from(proof_len_bytes).unwrap_or(u32::MAX);
        if vk_rec.max_proof_bytes > 0 && proof_limit > vk_rec.max_proof_bytes {
            return Err(ivm::host::ERR_PROOF_LEN);
        }
        if crate::zk::is_stark_fri_v1_backend(backend_label) {
            if proof_len_bytes > self.stark_config.max_proof_bytes {
                return Err(ivm::host::ERR_PROOF_LEN);
            }
            let open: iroha_data_model::zk::StarkFriOpenProofV1 =
                decode_canonical_norito(&env.proof_bytes).map_err(|_| ivm::host::ERR_DECODE)?;
            if open.envelope_bytes.len() > self.stark_config.max_proof_bytes {
                return Err(ivm::host::ERR_PROOF_LEN);
            }
        } else if proof_len_bytes > self.halo2_config.max_proof_bytes {
            return Err(ivm::host::ERR_PROOF_LEN);
        }
        Ok(())
    }

    fn map_open_verify_envelope_validation_error(err: OpenVerifyEnvelopeValidationError) -> u64 {
        ivm::host::map_open_verify_validation_error(err)
    }

    fn parse_zk1_ipa_k(vk_bytes: &[u8]) -> Option<u32> {
        const MAGIC: &[u8; 4] = b"ZK1\0";
        if vk_bytes.len() < 4 || &vk_bytes[..4] != MAGIC {
            return None;
        }
        let mut cursor = 4usize;
        while cursor.checked_add(8)? <= vk_bytes.len() {
            let tag = &vk_bytes[cursor..cursor + 4];
            cursor += 4;
            let len = u32::from_le_bytes(vk_bytes[cursor..cursor + 4].try_into().ok()?) as usize;
            cursor += 4;
            let end = cursor.checked_add(len)?;
            if end > vk_bytes.len() {
                return None;
            }
            if tag == b"IPAK" && len == 4 {
                return Some(u32::from_le_bytes(vk_bytes[cursor..end].try_into().ok()?));
            }
            cursor = end;
        }
        None
    }

    fn curve_is_allowed(&self, backend_label: &str, curve_label: &str) -> bool {
        if crate::zk::is_stark_fri_v1_backend(backend_label) {
            return curve_label == "goldilocks";
        }
        match self.halo2_config.curve {
            ivm::host::ZkCurve::Pallas | ivm::host::ZkCurve::Pasta => {
                curve_label == "pallas" || curve_label == "pasta"
            }
            ivm::host::ZkCurve::Goldilocks => curve_label == "goldilocks",
            ivm::host::ZkCurve::Bn254 => curve_label == "bn254",
        }
    }

    fn enforce_zk_envelope_value_impl(
        &self,
        env: iroha_data_model::zk::OpenVerifyEnvelope,
        payload_len: usize,
        namespace: Option<&str>,
    ) -> Result<
        (
            iroha_data_model::zk::OpenVerifyEnvelope,
            PreparedVerifyingKey,
        ),
        u64,
    > {
        self.validate_envelope_header(&env, payload_len)?;
        let max_proof_bytes = match env.backend {
            BackendTag::Stark => self.stark_config.max_proof_bytes,
            _ => self.halo2_config.max_proof_bytes,
        };
        env.validate_with_bounds(OpenVerifyEnvelopeBounds {
            max_proof_bytes,
            ..OpenVerifyEnvelopeBounds::default()
        })
        .map_err(Self::map_open_verify_envelope_validation_error)?;
        let prepared = self.load_vk_record_any_namespace(env.vk_hash)?;
        let vk_rec = prepared.record.as_ref();
        let backend_label = prepared.backend_label.as_ref();
        let expected_env_backend = crate::zk::verifier_backend_registry_tag_v1(backend_label)
            .ok_or(ivm::host::ERR_BACKEND)?;
        if env.backend != expected_env_backend {
            return Err(ivm::host::ERR_BACKEND);
        }
        if let Some(expected_namespace) = namespace
            && vk_rec.namespace != expected_namespace
        {
            return Err(ivm::host::ERR_NAMESPACE);
        }
        if !Self::circuit_id_matches(backend_label, &vk_rec.circuit_id, &env.circuit_id) {
            return Err(ivm::host::ERR_VK_MISMATCH);
        }
        vk_rec.key.as_ref().ok_or(ivm::host::ERR_VK_MISSING)?;
        let current_manifest = self.current_manifest_id.as_deref().unwrap_or("core");
        if vk_rec.owner_manifest_id.as_deref().unwrap_or("core") != current_manifest {
            return Err(ivm::host::ERR_NAMESPACE);
        }
        if !self.curve_is_allowed(backend_label, &vk_rec.curve) {
            return Err(ivm::host::ERR_CURVE);
        }
        if !crate::zk::is_stark_fri_v1_backend(backend_label) {
            let Some(k) = prepared.ipa_k else {
                return Err(ivm::host::ERR_DECODE);
            };
            if k > self.halo2_config.max_k {
                return Err(ivm::host::ERR_K);
            }
        }
        let schema_hash: [u8; 32] = Hash::new(&env.public_inputs).into();
        if schema_hash != vk_rec.public_inputs_schema_hash {
            return Err(ivm::host::ERR_VK_MISMATCH);
        }
        self.validate_proof_len(vk_rec, backend_label, &env)?;
        Ok((env, prepared))
    }

    #[cfg(test)]
    fn enforce_zk_envelope(
        &self,
        payload: &[u8],
        namespace: &str,
    ) -> Result<
        (
            iroha_data_model::zk::OpenVerifyEnvelope,
            PreparedVerifyingKey,
        ),
        u64,
    > {
        let env = ivm::host::decode_canonical_zk_envelope(payload)?;
        self.enforce_zk_envelope_value_impl(env, payload.len(), Some(namespace))
    }

    fn enforce_zk_envelope_value(
        &self,
        env: iroha_data_model::zk::OpenVerifyEnvelope,
        payload_len: usize,
        namespace: &str,
    ) -> Result<
        (
            iroha_data_model::zk::OpenVerifyEnvelope,
            PreparedVerifyingKey,
        ),
        u64,
    > {
        self.enforce_zk_envelope_value_impl(env, payload_len, Some(namespace))
    }

    fn enforce_zk_envelope_any_namespace_value(
        &self,
        env: iroha_data_model::zk::OpenVerifyEnvelope,
        payload_len: usize,
    ) -> Result<
        (
            iroha_data_model::zk::OpenVerifyEnvelope,
            PreparedVerifyingKey,
        ),
        u64,
    > {
        self.enforce_zk_envelope_value_impl(env, payload_len, None)
    }

    fn zk_verify_guardrails(&self) -> crate::zk::ZkVerifyGuardrails {
        crate::zk::ZkVerifyGuardrails {
            halo2_enabled: self.halo2_config.enabled,
            halo2_max_envelope_bytes: self.halo2_config.max_envelope_bytes,
            halo2_max_proof_bytes: self.halo2_config.max_proof_bytes,
            stark_enabled: self.stark_config.enabled,
            stark_max_envelope_bytes: self.stark_config.max_envelope_bytes,
            stark_max_proof_bytes: self.stark_config.max_proof_bytes,
        }
    }

    fn verify_bound_envelope(
        &self,
        env: iroha_data_model::zk::OpenVerifyEnvelope,
        payload: &[u8],
        namespace: &str,
    ) -> Result<bool, u64> {
        let (_env, prepared) = self.enforce_zk_envelope_value(env, payload.len(), namespace)?;
        let vk_box = prepared
            .record
            .key
            .as_ref()
            .ok_or(ivm::host::ERR_VK_MISSING)?;
        let backend_label = prepared.backend_label.as_ref();
        let proof = ProofBox::new(backend_label.into(), payload.to_vec());
        let guardrails = self.zk_verify_guardrails();
        Ok(crate::zk::verify_backend_with_timing_guardrails(
            backend_label,
            &proof,
            Some(vk_box),
            guardrails,
        )
        .ok)
    }

    fn verify_any_namespace_envelope(
        &self,
        env: iroha_data_model::zk::OpenVerifyEnvelope,
        payload: &[u8],
    ) -> Result<bool, u64> {
        let (_env, prepared) = self.enforce_zk_envelope_any_namespace_value(env, payload.len())?;
        let vk_box = prepared
            .record
            .key
            .as_ref()
            .ok_or(ivm::host::ERR_VK_MISSING)?;
        let backend_label = prepared.backend_label.as_ref();
        let proof = ProofBox::new(backend_label.into(), payload.to_vec());
        let guardrails = self.zk_verify_guardrails();
        Ok(crate::zk::verify_backend_with_timing_guardrails(
            backend_label,
            &proof,
            Some(vk_box),
            guardrails,
        )
        .ok)
    }

    /// Install a validated read-only snapshot of elections for state-read syscalls.
    ///
    /// # Errors
    ///
    /// Returns [`ivm::VMError::NoritoInvalid`] without replacing the current snapshot when an
    /// election has an out-of-range option count or a mismatched tally length.
    pub fn set_zk_elections_snapshot(
        &mut self,
        map: BTreeMap<String, (u32, bool, Vec<u64>)>,
    ) -> Result<(), ivm::VMError> {
        Self::validate_zk_elections_snapshot(&map)?;
        self.zk_elections = map;
        Ok(())
    }

    fn validate_zk_elections_snapshot(
        map: &BTreeMap<String, (u32, bool, Vec<u64>)>,
    ) -> Result<(), ivm::VMError> {
        for (options, _, tally) in map.values() {
            iroha_data_model::isi::zk::validate_election_tally_v1(*options, tally.len())
                .map_err(|_| ivm::VMError::NoritoInvalid)?;
        }
        Ok(())
    }

    /// Configure the cap for recent shielded Merkle roots returned by `ZK_ROOTS_GET`.
    pub fn set_zk_root_history_cap(&mut self, cap: usize) {
        self.zk_root_history_cap = cap.max(1);
    }

    /// Optionally include an explicit empty‑tree root for assets with no commitments.
    /// Disabled by default. When enabled and an asset has zero recorded roots, the
    /// `ZK_ROOTS_GET` response will contain `latest = R_depth` and `roots = [R_depth]`
    /// where `R_depth` is computed as repeated `Hash(r||r)` starting from the
    /// domain‑tagged zero leaf at depth 0.
    pub fn set_zk_empty_root_policy(&mut self, include: bool, depth: u8) {
        self.zk_include_empty_root_when_empty = include;
        self.zk_empty_root_depth = depth;
    }

    /// Drain queued ISIs collected during the last VM run.
    pub fn drain_instructions(&mut self) -> Vec<InstructionBox> {
        self.drain_queued_instructions()
            .into_iter()
            .map(|queued| queued.instruction)
            .collect()
    }

    /// Configure the aggregate output budget from consensus parameters.
    ///
    /// Call this before execution. Every constructor starts with the same
    /// on-chain defaults so a missed configuration site remains bounded.
    pub fn set_output_limits_from_parameters(&mut self, parameters: SmartContractParameters) {
        self.instruction_queue_limits = HostOutputLimits::from_parameters(parameters);
        self.instruction_queue_count = 0;
        self.instruction_queue_encoded_bytes = 0;
        self.instruction_queue_violation = None;
    }

    /// Apply an additional local/transport cap without widening consensus limits.
    ///
    /// This is intended for read-only tooling and must be called before
    /// execution. Consensus validity never depends on this stricter cap.
    pub fn restrict_output_limits(&mut self, limits: HostOutputLimits) {
        self.instruction_queue_limits = self.instruction_queue_limits.restrict(limits);
        self.instruction_queue_count = 0;
        self.instruction_queue_encoded_bytes = 0;
        self.instruction_queue_violation = None;
    }

    /// Return the first output-budget violation observed by this host.
    #[must_use]
    pub const fn output_budget_violation(&self) -> Option<HostOutputBudgetViolation> {
        self.instruction_queue_violation
    }

    /// Number of items currently accounted against a configured output budget.
    #[must_use]
    pub const fn retained_output_items(&self) -> u64 {
        self.instruction_queue_count
    }

    /// Encoded/retained bytes currently accounted against a configured output budget.
    #[must_use]
    pub const fn retained_output_bytes(&self) -> u64 {
        self.instruction_queue_encoded_bytes
    }

    fn try_reserve_output(&mut self, items: usize, bytes: usize) -> bool {
        let limits = self.instruction_queue_limits;
        if self.instruction_queue_violation.is_some() {
            return false;
        }
        let items = u64::try_from(items).unwrap_or(u64::MAX);
        let bytes = u64::try_from(bytes).unwrap_or(u64::MAX);
        let attempted_items = self
            .instruction_queue_count
            .checked_add(items)
            .unwrap_or(u64::MAX);
        if attempted_items > limits.max_items {
            self.instruction_queue_violation = Some(HostOutputBudgetViolation::ItemCount {
                attempted: attempted_items,
                limit: limits.max_items,
            });
            return false;
        }
        let attempted_bytes = self
            .instruction_queue_encoded_bytes
            .checked_add(bytes)
            .unwrap_or(u64::MAX);
        if attempted_bytes > limits.max_bytes {
            self.instruction_queue_violation = Some(HostOutputBudgetViolation::EncodedBytes {
                attempted: attempted_bytes,
                limit: limits.max_bytes,
            });
            return false;
        }
        self.instruction_queue_count = attempted_items;
        self.instruction_queue_encoded_bytes = attempted_bytes;
        true
    }

    fn try_reserve_serialized_output<T: NoritoSerialize>(
        &mut self,
        value: &T,
        items: usize,
    ) -> bool {
        const RETAINED_ITEM_OVERHEAD_BYTES: u64 = 64;
        let limits = self.instruction_queue_limits;
        if self.instruction_queue_violation.is_some() {
            return false;
        }
        let remaining = limits
            .max_bytes
            .saturating_sub(self.instruction_queue_encoded_bytes);
        // Count directly into a bounded sink, avoiding a temporary encoded
        // allocation while enforcing the exact aggregate consensus budget.
        let payload_limit = remaining.saturating_sub(RETAINED_ITEM_OVERHEAD_BYTES);
        let mut writer = BoundedCountingWriter {
            written: 0,
            max: usize::try_from(payload_limit).unwrap_or(usize::MAX),
        };
        let serialization = {
            let _canonical_flags =
                norito::core::DecodeFlagsGuard::enter(norito::core::default_encode_flags());
            norito::core::serialize_to_writer(value, &mut writer)
        };
        if serialization.is_err() {
            self.instruction_queue_violation = Some(HostOutputBudgetViolation::EncodedBytes {
                attempted: limits.max_bytes.saturating_add(1),
                limit: limits.max_bytes,
            });
            return false;
        }
        self.try_reserve_output(
            items,
            usize::try_from(
                u64::try_from(writer.written)
                    .unwrap_or(u64::MAX)
                    .saturating_add(RETAINED_ITEM_OVERHEAD_BYTES),
            )
            .unwrap_or(usize::MAX),
        )
    }

    fn try_reserve_durable_state_update(&mut self, key: &StatePath, value_len: usize) -> bool {
        const DURABLE_ENTRY_OVERHEAD_BYTES: u64 = 64;
        let key_len = u64::try_from(key.as_ref().len()).unwrap_or(u64::MAX);
        let value_len = u64::try_from(value_len).unwrap_or(u64::MAX);
        let new_bytes = key_len
            .saturating_add(value_len)
            .saturating_add(DURABLE_ENTRY_OVERHEAD_BYTES);
        let old_bytes = self.durable_state_overlay.get(key).map_or(0, |value| {
            key_len
                .saturating_add(
                    value
                        .as_ref()
                        .map_or(0, |bytes| u64::try_from(bytes.len()).unwrap_or(u64::MAX)),
                )
                .saturating_add(DURABLE_ENTRY_OVERHEAD_BYTES)
        });
        let items = usize::from(old_bytes == 0);
        if new_bytes >= old_bytes {
            self.try_reserve_output(
                items,
                usize::try_from(new_bytes - old_bytes).unwrap_or(usize::MAX),
            )
        } else {
            self.instruction_queue_encoded_bytes = self
                .instruction_queue_encoded_bytes
                .saturating_sub(old_bytes - new_bytes);
            true
        }
    }

    fn drain_queued_instructions(&mut self) -> Vec<QueuedInstruction> {
        self.flush_pending_fastpq_batch();
        mem::take(&mut self.queued)
    }

    fn drain_queued_instructions_with_fallback(
        &mut self,
        fallback: Option<ContractRuntimeExecutionContext>,
    ) -> Vec<QueuedInstruction> {
        let fallback = fallback.or_else(|| self.current_contract_runtime_context.clone());
        let authorization_fallback = self.current_entrypoint_authorization.clone();
        self.drain_queued_instructions()
            .into_iter()
            .map(|mut queued| {
                if queued.contract_runtime_context.is_none() {
                    queued.contract_runtime_context = fallback.clone();
                }
                if queued.entrypoint_authorization.is_none() {
                    queued.entrypoint_authorization = authorization_fallback.clone();
                }
                queued
            })
            .collect()
    }

    pub(crate) fn drain_queued_instructions_with_contract_runtime_context(
        &mut self,
        contract_runtime_context: Option<ContractRuntimeExecutionContext>,
    ) -> Vec<QueuedInstruction> {
        self.drain_queued_instructions_with_fallback(contract_runtime_context)
    }

    /// Drain durable contract-state writes collected during the last VM run.
    pub fn drain_durable_state_overlay(&mut self) -> BTreeMap<StatePath, Option<Vec<u8>>> {
        self.durable_state_authorizations.clear();
        mem::take(&mut self.durable_state_overlay)
    }

    /// Drain durable writes together with the immutable authorization for each write.
    pub(crate) fn drain_durable_state_overlay_with_authorizations(
        &mut self,
    ) -> (
        BTreeMap<StatePath, Option<Vec<u8>>>,
        BTreeMap<StatePath, Option<ContractEntrypointAuthorizationSnapshot>>,
    ) {
        (
            mem::take(&mut self.durable_state_overlay),
            mem::take(&mut self.durable_state_authorizations),
        )
    }

    /// Drain completed AXT states so deterministic proof replay can persist them after
    /// verification using the same lane/height materialization as raw execution.
    pub(crate) fn drain_completed_axt_states(&mut self) -> Vec<axt::HostAxtState> {
        mem::take(&mut self.completed_axt)
    }

    /// Test helper: seed the transfer verification latch with a known envelope hash.
    #[cfg(test)]
    pub fn __test_seed_transfer_latch(&mut self, hash: [u8; 32]) {
        Arc::make_mut(&mut self.zk_verified_transfer).push_back(hash);
        Arc::make_mut(&mut self.zk_last_env_hash_transfer).push_back(hash);
    }

    /// Test helper: seed the unshield verification latch with a known envelope hash.
    #[cfg(any(test, feature = "iroha-core-tests"))]
    pub fn __test_seed_unshield_latch(&mut self, hash: [u8; 32]) {
        Arc::make_mut(&mut self.zk_verified_unshield).push_back(hash);
        Arc::make_mut(&mut self.zk_last_env_hash_unshield).push_back(hash);
    }

    /// Test helper: seed the ballot verification latch with a known envelope hash.
    #[cfg(any(test, feature = "iroha-core-tests"))]
    pub fn __test_seed_ballot_latch(&mut self, hash: [u8; 32]) {
        Arc::make_mut(&mut self.zk_verified_ballot).push_back(hash);
        Arc::make_mut(&mut self.zk_last_env_hash_ballot).push_back(hash);
    }

    /// Test helper: seed the tally verification latch with a known envelope hash.
    #[cfg(any(test, feature = "iroha-core-tests"))]
    pub fn __test_seed_tally_latch(&mut self, hash: [u8; 32]) {
        Arc::make_mut(&mut self.zk_verified_tally).push_back(hash);
        Arc::make_mut(&mut self.zk_last_env_hash_tally).push_back(hash);
    }

    /// Test-only: replace the pending transfer envelope hash queue with a single entry.
    #[cfg(test)]
    pub fn __test_set_last_env_hash_transfer(&mut self, h: [u8; 32]) {
        *Arc::make_mut(&mut self.zk_last_env_hash_transfer) = VecDeque::from([h]);
    }
    /// Test helper: replace the pending unshield envelope hash queue with a single entry.
    #[cfg(any(test, feature = "iroha-core-tests"))]
    pub fn __test_set_last_env_hash_unshield(&mut self, h: [u8; 32]) {
        *Arc::make_mut(&mut self.zk_last_env_hash_unshield) = VecDeque::from([h]);
    }
    /// Test-only: replace the pending ballot envelope hash queue with a single entry.
    #[cfg(any(test, feature = "iroha-core-tests"))]
    pub fn __test_set_last_env_hash_ballot(&mut self, h: [u8; 32]) {
        *Arc::make_mut(&mut self.zk_last_env_hash_ballot) = VecDeque::from([h]);
    }
    /// Test-only: replace the pending tally envelope hash queue with a single entry.
    #[cfg(test)]
    pub fn __test_set_last_env_hash_tally(&mut self, h: [u8; 32]) {
        *Arc::make_mut(&mut self.zk_last_env_hash_tally) = VecDeque::from([h]);
    }

    fn validate_queued_for_zk(&mut self, queued: &[InstructionBox]) -> Result<(), ValidationFail> {
        for instr in queued {
            let any: &dyn iroha_data_model::isi::Instruction = &**instr;
            let any_ref = any.as_any();
            if let Some(z) = any_ref.downcast_ref::<DMZk::ZkTransfer>() {
                let Some(expected_hash) = Arc::make_mut(&mut self.zk_verified_transfer).pop_front()
                else {
                    return Err(ValidationFail::NotPermitted(
                        "missing ZK_VERIFY_TRANSFER prior to ZkTransfer".to_owned(),
                    ));
                };
                let actual_hash = z.proof.envelope_hash.ok_or_else(|| {
                    ValidationFail::NotPermitted(
                        "ZkTransfer missing envelope_hash after verification".to_owned(),
                    )
                })?;
                if actual_hash != expected_hash {
                    return Err(ValidationFail::NotPermitted(
                        "ZkTransfer envelope hash mismatch; requires fresh verification".to_owned(),
                    ));
                }
            }
            if let Some(u) = any_ref.downcast_ref::<DMZk::Unshield>() {
                let Some(expected_hash) = Arc::make_mut(&mut self.zk_verified_unshield).pop_front()
                else {
                    return Err(ValidationFail::NotPermitted(
                        "missing ZK_VERIFY_UNSHIELD prior to Unshield".to_owned(),
                    ));
                };
                let actual_hash = u.proof.envelope_hash.ok_or_else(|| {
                    ValidationFail::NotPermitted(
                        "Unshield missing envelope_hash after verification".to_owned(),
                    )
                })?;
                if actual_hash != expected_hash {
                    return Err(ValidationFail::NotPermitted(
                        "Unshield envelope hash mismatch; requires fresh verification".to_owned(),
                    ));
                }
            }
            if let Some(sb) = any_ref.downcast_ref::<DMZk::SubmitBallot>() {
                let Some(expected_hash) = Arc::make_mut(&mut self.zk_verified_ballot).pop_front()
                else {
                    return Err(ValidationFail::NotPermitted(
                        "missing ZK_VOTE_VERIFY_BALLOT prior to SubmitBallot".to_owned(),
                    ));
                };
                let actual_hash = sb.ballot_proof.envelope_hash.ok_or_else(|| {
                    ValidationFail::NotPermitted(
                        "SubmitBallot missing envelope_hash after verification".to_owned(),
                    )
                })?;
                if actual_hash != expected_hash {
                    return Err(ValidationFail::NotPermitted(
                        "SubmitBallot envelope hash mismatch; requires fresh verification"
                            .to_owned(),
                    ));
                }
            }
            if let Some(ft) = any_ref.downcast_ref::<DMZk::FinalizeElection>() {
                let Some(expected_hash) = Arc::make_mut(&mut self.zk_verified_tally).pop_front()
                else {
                    return Err(ValidationFail::NotPermitted(
                        "missing ZK_VOTE_VERIFY_TALLY prior to FinalizeElection".to_owned(),
                    ));
                };
                let actual_hash = ft.tally_proof.envelope_hash.ok_or_else(|| {
                    ValidationFail::NotPermitted(
                        "FinalizeElection missing envelope_hash after verification".to_owned(),
                    )
                })?;
                if actual_hash != expected_hash {
                    return Err(ValidationFail::NotPermitted(
                        "FinalizeElection envelope hash mismatch; requires fresh verification"
                            .to_owned(),
                    ));
                }
            }
        }
        Ok(())
    }

    fn ensure_view_execution_has_no_effect_artifacts(&self) -> Result<(), ValidationFail> {
        if matches!(
            self.execution_class,
            HostExecutionClass::View | HostExecutionClass::LocalViewDebug
        ) && (!self.queued.is_empty()
            || self.fastpq_batch_entries.is_some()
            || !self.durable_state_overlay.is_empty()
            || !self.durable_state_authorizations.is_empty()
            || self.axt_state.is_some()
            || !self.completed_axt.is_empty()
            || self.instruction_queue_violation.is_some())
        {
            return Err(ValidationFail::NotPermitted(
                "read-only view execution retained mutable host artifacts".to_owned(),
            ));
        }
        Ok(())
    }

    fn ensure_execution_artifacts_are_committable(&self) -> Result<(), ValidationFail> {
        if self.local_debug_artifacts {
            return Err(ValidationFail::NotPermitted(
                "local debug execution artifacts cannot be committed".to_owned(),
            ));
        }
        Ok(())
    }

    fn ensure_output_budget(&self) -> Result<(), ivm::VMError> {
        self.instruction_queue_violation
            .map_or(Ok(()), |violation| Err(violation.into_vm_error()))
    }

    pub(crate) fn into_execution_artifacts(
        mut self,
        contract_runtime_context: Option<ContractRuntimeExecutionContext>,
    ) -> Result<HostExecutionArtifacts, ValidationFail> {
        self.ensure_output_budget()
            .map_err(|error| ValidationFail::NotPermitted(error.to_string()))?;
        self.ensure_execution_artifacts_are_committable()?;
        self.ensure_view_execution_has_no_effect_artifacts()?;
        let queued = self.drain_queued_instructions_with_fallback(contract_runtime_context);
        self.validate_queued_for_zk(
            &queued
                .iter()
                .map(|queued| queued.instruction.clone())
                .collect::<Vec<_>>(),
        )?;
        let confidential_gas_delta = queued
            .iter()
            .map(|queued| crate::gas::confidential_gas_cost(&queued.instruction))
            .sum::<u64>();
        let completed_axt = mem::take(&mut self.completed_axt);
        let durable_state_overlay = mem::take(&mut self.durable_state_overlay);
        let durable_state_authorizations = mem::take(&mut self.durable_state_authorizations);
        Ok(HostExecutionArtifacts {
            queued,
            entrypoint_authorization: self.current_entrypoint_authorization.clone(),
            confidential_gas_delta,
            completed_axt,
            durable_state_overlay,
            durable_state_authorizations,
        })
    }

    /// Apply queued ISIs via the executor, returning the executed instructions.
    ///
    /// # Errors
    /// Returns a `ValidationFail` if an instruction fails permission checks or execution.
    pub fn apply_queued(
        &mut self,
        tx: &mut StateTransaction<'_, '_>,
        authority: &AccountId,
    ) -> Result<Vec<InstructionBox>, ValidationFail> {
        self.apply_queued_with_contract_runtime_context(tx, authority, None)
    }

    /// Apply queued ISIs via the executor while preserving an optional
    /// contract runtime context for nested contract execution.
    pub(crate) fn apply_queued_with_contract_runtime_context(
        &mut self,
        tx: &mut StateTransaction<'_, '_>,
        authority: &AccountId,
        contract_runtime_context: Option<&ContractRuntimeExecutionContext>,
    ) -> Result<Vec<InstructionBox>, ValidationFail> {
        self.ensure_execution_artifacts_are_committable()?;
        self.ensure_view_execution_has_no_effect_artifacts()?;
        let queued =
            self.drain_queued_instructions_with_fallback(contract_runtime_context.cloned());
        self.validate_queued_for_zk(
            &queued
                .iter()
                .map(|queued| queued.instruction.clone())
                .collect::<Vec<_>>(),
        )?;
        let has_contract_effect = queued.iter().any(|queued| {
            queued.contract_runtime_context.is_some() || queued.entrypoint_authorization.is_some()
        }) || self
            .durable_state_authorizations
            .values()
            .any(Option::is_some);
        let root_authorization = self.current_entrypoint_authorization.as_ref();
        if has_contract_effect && root_authorization.is_none() {
            return Err(ValidationFail::NotPermitted(
                "contract execution is missing its root authorization snapshot".to_owned(),
            ));
        }
        if let Some(root) = root_authorization {
            if !root.is_root() {
                return Err(ValidationFail::NotPermitted(
                    "contract execution root authorization contains a parent invocation".to_owned(),
                ));
            }
            root.validate_for_authority(&tx.world, authority)?;
            if queued
                .iter()
                .filter_map(|queued| queued.entrypoint_authorization.as_ref())
                .chain(
                    self.durable_state_authorizations
                        .values()
                        .filter_map(Option::as_ref),
                )
                .any(|authorization| !authorization.descends_from(root))
            {
                return Err(ValidationFail::NotPermitted(
                    "contract effect authorization does not retain the root invocation chain"
                        .to_owned(),
                ));
            }
        }
        for queued in &queued {
            HostExecutionArtifacts::validate_queued_authorization(&tx.world, queued)?;
        }
        HostExecutionArtifacts::validate_durable_authorizations(
            &tx.world,
            &self.durable_state_overlay,
            &self.durable_state_authorizations,
        )?;
        HostExecutionArtifacts::seed_queued_call_hash_if_missing(tx, &queued)?;
        let executor = tx.world.executor.clone();
        for queued in &queued {
            HostExecutionArtifacts::validate_queued_authorization(&tx.world, queued)?;
            executor.execute_instruction_with_contract_runtime_context(
                tx,
                &queued.authority,
                queued.instruction.clone(),
                queued
                    .contract_runtime_context
                    .as_ref()
                    .or(contract_runtime_context),
            )?;
            if let Some(root) = self.current_entrypoint_authorization.as_ref() {
                root.validate_for_authority(&tx.world, authority)?;
            }
            HostExecutionArtifacts::validate_queued_authorization(&tx.world, queued)?;
        }
        HostExecutionArtifacts::validate_durable_authorizations(
            &tx.world,
            &self.durable_state_overlay,
            &self.durable_state_authorizations,
        )?;
        if !queued.is_empty() {
            let delta = queued
                .iter()
                .map(|queued| crate::gas::confidential_gas_cost(&queued.instruction))
                .sum::<u64>();
            if delta > 0 {
                tx.record_confidential_gas_delta(delta);
            }
        }
        self.flush_completed_axt(tx);
        self.flush_durable_state(tx)?;
        Ok(queued
            .into_iter()
            .map(|queued| queued.instruction)
            .collect())
    }

    fn journal_durable_state_before_write(&mut self, key: &StatePath) {
        if self.nested_contract_call_journals.is_empty() {
            return;
        }
        let original = DurableStateOriginal {
            overlay: self.durable_state_overlay.get(key).cloned(),
            authorization: self.durable_state_authorizations.get(key).cloned(),
        };
        for journal in &mut self.nested_contract_call_journals {
            journal
                .durable_state_originals
                .entry(key.clone())
                .or_insert_with(|| original.clone());
        }
    }

    fn stage_durable_state_update(&mut self, key: StatePath, value: Option<Vec<u8>>) {
        self.journal_durable_state_before_write(&key);
        self.durable_state_overlay.insert(key.clone(), value);
        self.durable_state_authorizations
            .insert(key, self.current_entrypoint_authorization.clone());
    }

    fn insert_access_read_key(&mut self, key: String) {
        if self.state_access_log.read_keys.insert(key.clone()) {
            for journal in &mut self.nested_contract_call_journals {
                journal.new_read_keys.insert(key.clone());
            }
        }
    }

    fn insert_access_write_key(&mut self, key: String) {
        if self.state_access_log.write_keys.insert(key.clone()) {
            for journal in &mut self.nested_contract_call_journals {
                journal.new_write_keys.insert(key.clone());
            }
        }
    }

    fn insert_access_durable_read_path(&mut self, path: String) {
        if self
            .state_access_log
            .durable_read_paths
            .insert(path.clone())
        {
            for journal in &mut self.nested_contract_call_journals {
                journal.new_durable_read_paths.insert(path.clone());
            }
        }
    }

    fn log_state_read_key(&mut self, key: &str) {
        if !self.access_log_enabled {
            return;
        }
        let physical_path = if let Some(scope_prefix) = self.durable_state_scope_prefix() {
            format!("{scope_prefix}{key}")
        } else {
            key.to_string()
        };
        let new_logical_key = !self.state_access_log.read_keys.contains(key);
        let new_physical_path = !self
            .state_access_log
            .durable_read_paths
            .contains(&physical_path);
        let items = usize::from(new_logical_key).saturating_add(usize::from(new_physical_path));
        let bytes = new_logical_key
            .then_some(key.len().saturating_add(64))
            .unwrap_or(0)
            .saturating_add(
                new_physical_path
                    .then_some(physical_path.len().saturating_add(64))
                    .unwrap_or(0),
            );
        if !self.try_reserve_output(items, bytes) {
            self.state_access_log.durable_read_paths_complete = false;
            return;
        }
        self.insert_access_read_key(key.to_string());
        self.insert_access_durable_read_path(physical_path);
    }

    fn log_state_write_key(&mut self, key: &str) {
        if !self.access_log_enabled {
            return;
        }
        let unique_key = !self.state_access_log.write_keys.contains(key);
        let items = 1_usize.saturating_add(usize::from(unique_key));
        let bytes = key.len().saturating_add(64).saturating_add(
            unique_key
                .then_some(key.len().saturating_add(32))
                .unwrap_or(0),
        );
        if !self.try_reserve_output(items, bytes) {
            return;
        }
        self.insert_access_write_key(key.to_string());
        self.state_access_log
            .state_writes
            .push(ivm::parallel::StateUpdate {
                key: key.to_string(),
                value: 1,
            });
    }

    fn contract_state_key_matches_namespace(key: &str, prefix: &str) -> bool {
        if let Some(root) = prefix
            .strip_suffix('/')
            .or_else(|| prefix.strip_suffix('_'))
        {
            return key == root || key.starts_with(prefix);
        }
        key == prefix
            || key
                .strip_prefix(prefix)
                .is_some_and(|suffix| suffix.starts_with('_') || suffix.starts_with('/'))
    }

    fn contract_state_namespace_access(key: &str) -> ContractStateNamespaceAccess {
        if OPAQUE_SYSTEM_CONTRACT_STATE_PREFIXES
            .iter()
            .any(|prefix| Self::contract_state_key_matches_namespace(key, prefix))
        {
            ContractStateNamespaceAccess::OpaqueSystem
        } else if READ_ONLY_SYSTEM_CONTRACT_STATE_PREFIXES
            .iter()
            .any(|prefix| Self::contract_state_key_matches_namespace(key, prefix))
        {
            ContractStateNamespaceAccess::ReadOnlySystem
        } else {
            ContractStateNamespaceAccess::User
        }
    }

    fn ensure_contract_state_read_allowed(path: &StatePath) -> Result<(), ivm::VMError> {
        if Self::contract_state_namespace_access(path.as_ref())
            == ContractStateNamespaceAccess::OpaqueSystem
        {
            return Err(ivm::VMError::PermissionDenied);
        }
        Ok(())
    }

    fn ensure_contract_state_write_allowed(path: &StatePath) -> Result<(), ivm::VMError> {
        if Self::contract_state_namespace_access(path.as_ref())
            != ContractStateNamespaceAccess::User
        {
            return Err(ivm::VMError::PermissionDenied);
        }
        Ok(())
    }

    fn scoped_durable_state_path(
        &self,
        path: &StatePath,
    ) -> Result<Option<StatePath>, ivm::VMError> {
        let Some(scope_prefix) = self.durable_state_scope_prefix() else {
            self.ensure_raw_durable_state_path_allowed(path)?;
            return Ok(None);
        };
        let scoped = format!("{scope_prefix}{}", path.as_ref());
        scoped
            .parse()
            .map(Some)
            .map_err(|_| ivm::VMError::NoritoInvalid)
    }

    fn ensure_raw_durable_state_path_allowed(&self, path: &StatePath) -> Result<(), ivm::VMError> {
        if self.current_contract_runtime_context.is_none()
            && (Self::state_key_matches_prefix(path.as_ref(), "sc")
                || Self::state_key_matches_prefix(
                    path.as_ref(),
                    crate::smartcontracts::code::CONTRACT_LIFECYCLE_STATE_PREFIX,
                ))
        {
            // `sc/<contract-address-hash>/...` and `lc/<contract-address-hash>` are
            // runtime-owned namespaces. An unscoped raw IVM program must not be able to
            // read, enumerate, overwrite, or tombstone either by spelling its physical path.
            return Err(ivm::VMError::PermissionDenied);
        }
        Ok(())
    }

    fn durable_state_scope_prefix(&self) -> Option<String> {
        let Some(context) = self.current_contract_runtime_context.as_ref() else {
            return None;
        };

        // Durable state belongs to one deployed contract instance. Alias bindings
        // can move across redeploys, so the immutable contract address is the
        // stable namespace key.
        let scope_id = context.contract_address.to_string();
        let digest = hex::encode(Hash::new(scope_id.as_bytes()).as_ref());
        Some(format!("sc/{digest}/"))
    }

    fn state_key_matches_prefix(key: &str, prefix: &str) -> bool {
        key == prefix
            || key
                .strip_prefix(prefix)
                .is_some_and(|suffix| suffix.starts_with('/'))
    }

    fn durable_state_key_present(&self, key: &StatePath) -> Result<bool, ivm::VMError> {
        if let Some(scoped_path) = self.scoped_durable_state_path(key)? {
            if let Some(entry) = self.durable_state_overlay.get(&scoped_path) {
                return Ok(entry.is_some());
            }
            return Ok(self.durable_state_base_or_live_contains(&scoped_path));
        }
        if let Some(entry) = self.durable_state_overlay.get(key) {
            return Ok(entry.is_some());
        }
        Ok(self.durable_state_base_or_live_contains(key))
    }

    fn durable_state_value_payload_len(stored: &[u8]) -> Result<usize, ivm::VMError> {
        durable_state_payload_len(stored)
    }

    fn durable_state_value_len(&self, key: &StatePath) -> Result<Option<usize>, ivm::VMError> {
        if let Some(scoped_path) = self.scoped_durable_state_path(key)? {
            if let Some(entry) = self.durable_state_overlay.get(&scoped_path) {
                return entry
                    .as_deref()
                    .map(Self::durable_state_value_payload_len)
                    .transpose();
            }
            return self.durable_state_base_or_live_value_len(&scoped_path);
        }
        if let Some(entry) = self.durable_state_overlay.get(key) {
            return entry
                .as_deref()
                .map(Self::durable_state_value_payload_len)
                .transpose();
        }
        self.durable_state_base_or_live_value_len(key)
    }

    fn durable_state_base_or_live_contains(&self, key: &StatePath) -> bool {
        self.durable_state_base.contains_key(key)
            || self
                .query_state
                .get()
                .is_some_and(|state| state.durable_state_contains(key))
    }

    fn durable_state_base_or_live_value_len(
        &self,
        key: &StatePath,
    ) -> Result<Option<usize>, ivm::VMError> {
        if let Some(stored) = self.durable_state_base.get(key) {
            return Self::durable_state_value_payload_len(stored).map(Some);
        }
        self.query_state
            .get()
            .map_or(Ok(None), |state| state.durable_state_payload_len(key))
    }

    fn durable_state_base_or_live_get<'a>(&'a self, key: &StatePath) -> Option<Cow<'a, [u8]>> {
        if let Some(stored) = self.durable_state_base.get(key) {
            return Some(Cow::Borrowed(stored.as_slice()));
        }
        self.query_state
            .get()
            .and_then(|state| state.durable_state_get(key))
            .map(Cow::Owned)
    }

    fn state_query_gas(payload_len: usize) -> u64 {
        16_u64.saturating_add(u64::try_from(payload_len).unwrap_or(u64::MAX))
    }

    fn roots_get_response(
        &self,
        request: &ivm::zk_verify::RootsGetRequest,
    ) -> Result<ivm::zk_verify::RootsGetResponse, ivm::VMError> {
        let asset: AssetDefinitionId = request
            .asset_id
            .parse()
            .map_err(|_| ivm::VMError::NoritoInvalid)?;
        let roots = self.zk_roots.get(&asset).cloned().unwrap_or_default();
        let height = Self::len_to_u32(roots.len())?;
        let latest = if roots.is_empty() && self.zk_include_empty_root_when_empty {
            iroha_crypto::MerkleTree::<[u8; 32]>::shielded_empty_root(self.zk_empty_root_depth)
        } else {
            roots.last().copied().unwrap_or([0; 32])
        };
        let wanted = if request.max == 0 {
            self.zk_root_history_cap
        } else {
            self.zk_root_history_cap.min(request.max as usize)
        };
        let roots = if roots.is_empty() && self.zk_include_empty_root_when_empty {
            if wanted == 0 {
                Vec::new()
            } else {
                vec![latest]
            }
        } else if roots.len() <= wanted {
            roots
        } else {
            roots[roots.len() - wanted..].to_vec()
        };
        Ok(ivm::zk_verify::RootsGetResponse {
            latest,
            roots,
            height,
        })
    }

    fn vote_get_tally_response(
        &self,
        request: &ivm::zk_verify::VoteGetTallyRequest,
    ) -> Result<ivm::zk_verify::VoteGetTallyResponse, ivm::VMError> {
        let Some((options, finalized, tally)) = self.zk_elections.get(&request.election_id) else {
            return Ok(ivm::zk_verify::VoteGetTallyResponse {
                finalized: false,
                tally: Vec::new(),
            });
        };
        iroha_data_model::isi::zk::validate_election_tally_v1(*options, tally.len())
            .map_err(|_| ivm::VMError::NoritoInvalid)?;
        Ok(ivm::zk_verify::VoteGetTallyResponse {
            finalized: *finalized,
            tally: tally.clone(),
        })
    }

    fn vrf_epoch_seed_response(
        &self,
        request: &ivm::vrf::VrfEpochSeedRequest,
    ) -> ivm::vrf::VrfEpochSeedResponse {
        let resolved = self
            .vrf_epoch_seeds
            .get(&request.epoch)
            .map(|seed| (request.epoch, *seed))
            .or_else(|| {
                if request.fallback_to_latest {
                    self.vrf_epoch_seeds
                        .iter()
                        .next_back()
                        .map(|(epoch, seed)| (*epoch, *seed))
                } else {
                    None
                }
            });
        let (found, epoch, seed) = resolved
            .map_or((false, request.epoch, [0; 32]), |(epoch, seed)| {
                (true, epoch, seed)
            });
        ivm::vrf::VrfEpochSeedResponse { found, epoch, seed }
    }

    fn sysvar_gas(payload_len: usize) -> u64 {
        16_u64.saturating_add(u64::try_from(payload_len).unwrap_or(u64::MAX))
    }

    fn smartcontract_depth_gas() -> u64 {
        SMARTCONTRACT_DEPTH_GAS
    }

    fn create_nfts_for_all_gas() -> u64 {
        CREATE_NFTS_ALL_GAS
    }

    fn create_nfts_for_all_preview(&self) -> (Vec<InstructionBox>, u64) {
        const MAX_NFTS_PER_CALL: usize = 256;

        let mut instructions = Vec::with_capacity(
            self.accounts_snapshot
                .len()
                .min(MAX_NFTS_PER_CALL)
                .saturating_mul(2),
        );
        let mut sequence = self.nft_seq;
        for account_id in self.accounts_snapshot.iter() {
            if instructions.len() / 2 >= MAX_NFTS_PER_CALL {
                break;
            }
            let Some(next_sequence) = sequence.checked_add(1) else {
                // Reusing an exhausted sequence would create duplicate NFT IDs.
                break;
            };
            let account_digest = HashOf::new(account_id);
            let name = format!(
                "nft_number_{}_for_{}",
                sequence,
                hex::encode(account_digest.as_ref())
            );
            let Ok(name) = name.parse() else {
                continue;
            };
            let nft_id = NftId::of(iroha_genesis::GENESIS_DOMAIN_ID.clone(), name);
            let register = InstructionBox::from(RegisterBox::from(Register::nft(Nft::new(
                nft_id.clone(),
                Metadata::default(),
            ))));
            let transfer = InstructionBox::from(TransferBox::from(Transfer::nft(
                self.authority.clone(),
                nft_id,
                account_id.clone(),
            )));
            instructions.push(register);
            instructions.push(transfer);
            sequence = next_sequence;
        }
        (instructions, sequence)
    }

    fn create_nfts_for_all_instructions_gas(instructions: &[InstructionBox]) -> u64 {
        instructions
            .iter()
            .fold(0_u64, |gas, instruction| {
                gas.saturating_add(crate::gas::meter_instruction(instruction))
            })
            .max(Self::create_nfts_for_all_gas())
    }

    #[cfg(test)]
    fn create_nfts_for_all_gas_quote(&self) -> u64 {
        let (instructions, _) = self.create_nfts_for_all_preview();
        Self::create_nfts_for_all_instructions_gas(&instructions)
    }

    fn axt_verify_gas(payload_len: usize) -> u64 {
        AXT_VERIFY_GAS_BASE.saturating_add(
            AXT_VERIFY_GAS_PER_BYTE.saturating_mul(u64::try_from(payload_len).unwrap_or(u64::MAX)),
        )
    }

    fn axt_gas(payload_len: usize) -> u64 {
        let bytes = u64::try_from(payload_len).unwrap_or(u64::MAX);
        AXT_GAS_BASE.saturating_add(AXT_GAS_PER_BYTE.saturating_mul(bytes))
    }

    fn axt_commit_gas(state: &axt::HostAxtState) -> u64 {
        let entries = state
            .touches()
            .len()
            .saturating_add(state.proofs().len())
            .saturating_add(state.handles().len());
        Self::axt_gas(entries)
    }

    fn relative_durable_state_key<'a>(
        key: &'a StatePath,
        scope_prefix: Option<&str>,
    ) -> Result<&'a str, ivm::VMError> {
        scope_prefix.map_or(Ok(key.as_ref()), |scope_prefix| {
            key.as_ref()
                .strip_prefix(scope_prefix)
                .ok_or(ivm::VMError::NoritoInvalid)
        })
    }

    fn collect_durable_state_keys(
        &self,
        vm: &IVM,
        prefix: &StatePath,
        path_len: usize,
        offset: u64,
        limit: u64,
    ) -> Result<(Vec<StatePath>, u64, u64), ivm::VMError> {
        let take = ivm::host::checked_state_keys_limit(limit)?;
        let prefix_str = prefix.as_ref();
        let scope_prefix = self.durable_state_scope_prefix();
        if scope_prefix.is_none() {
            self.ensure_raw_durable_state_path_allowed(prefix)?;
        }
        let physical_prefix = scope_prefix.as_ref().map_or_else(
            || prefix_str.to_owned(),
            |scope| format!("{scope}{prefix_str}"),
        );
        if scope_prefix.is_some() {
            physical_prefix
                .parse::<StatePath>()
                .map_err(|_| ivm::VMError::NoritoInvalid)?;
        }
        let mut selected = Vec::new();
        let mut selected_element_bytes = 0_usize;
        let mut response_tail_gas = ivm::host::state_keys_prepare_minimum(path_len, limit)?
            .saturating_sub(ivm::host::state_path_gas(path_len));
        let mut total = 0_u64;
        let mut scan_work_gas = u64::try_from(path_len).unwrap_or(u64::MAX);

        let mut emit = |key: &StatePath, present: bool| -> Result<(), ivm::VMError> {
            let relative = Self::relative_durable_state_key(key, scope_prefix.as_deref())?;
            ivm::host::validate_state_path_text(relative)?;
            if Self::contract_state_namespace_access(relative)
                == ContractStateNamespaceAccess::OpaqueSystem
            {
                return Ok(());
            }
            ivm::host::preflight_reserved_state_scan_work_with_tail(
                vm,
                scan_work_gas,
                key.as_ref().len(),
                response_tail_gas,
            )?;
            scan_work_gas = scan_work_gas
                .saturating_add(ivm::gas::STATE_SCAN_ITEM_GAS)
                .saturating_add(u64::try_from(key.as_ref().len()).unwrap_or(u64::MAX));
            if !present {
                return Ok(());
            }
            if !Self::state_key_matches_prefix(relative, prefix_str) {
                return Ok(());
            }
            let index = total;
            total = total.saturating_add(1);
            if index < offset || selected.len() >= take {
                return Ok(());
            }
            let (next_elements, next_response_tail) =
                ivm::host::state_keys_response_tail_after_item(
                    selected.len(),
                    selected_element_bytes,
                    relative,
                )?;
            ivm::host::preflight_reserved_syscall_gas(
                vm,
                ivm::host::STATE_QUERY_GAS_BASE
                    .saturating_add(scan_work_gas)
                    .saturating_add(u64::try_from(next_response_tail).unwrap_or(u64::MAX)),
            )?;
            let relative = relative
                .parse::<StatePath>()
                .map_err(|_| ivm::VMError::NoritoInvalid)?;
            ivm::host::validate_state_path(&relative)?;
            selected_element_bytes = next_elements;
            response_tail_gas = u64::try_from(next_response_tail).unwrap_or(u64::MAX);
            selected.push(relative);
            Ok(())
        };

        visit_merged_durable_state_keys(
            &self.durable_state_base,
            &self.durable_state_overlay,
            &physical_prefix,
            |visitor| {
                if let Some(state) = self.query_state.get() {
                    state.visit_durable_state_keys_with_text_prefix(&physical_prefix, visitor)
                } else {
                    Ok(())
                }
            },
            &mut emit,
        )?;
        drop(emit);
        Ok((selected, total, scan_work_gas))
    }

    fn decode_name_payload(payload: &[u8]) -> Result<Name, ivm::VMError> {
        decode_canonical_norito(payload).map_err(|_| ivm::VMError::DecodeError)
    }

    fn decode_durable_state_path_payload(
        &self,
        vm: &IVM,
        pointer: u64,
    ) -> Result<(StatePath, usize), ivm::VMError> {
        // Authenticated execution must bind every state path to the loaded CNTR
        // schema. Local-debug overlays are deliberately uncommittable, so they
        // may inspect ad-hoc paths without fabricating a deployable interface.
        if self.current_contract_runtime_context.is_some()
            && vm.contract_interface().is_none()
            && !self.local_debug_artifacts
        {
            return Err(ivm::VMError::InvalidMetadata);
        }
        let tlv = Self::expect_tlv(vm, pointer, PointerType::NoritoBytes)?;
        let path_len = tlv.payload.len();
        if path_len > ivm::syscalls::STATE_MAX_PATH_FRAME_BYTES {
            return Err(ivm::VMError::NoritoInvalid);
        }
        let path: StatePath =
            decode_canonical_norito(tlv.payload).map_err(|_| ivm::VMError::DecodeError)?;
        ivm::host::validate_state_path(&path)?;
        Ok((path, path_len))
    }

    fn decode_durable_state_path(
        &self,
        vm: &IVM,
        pointer: u64,
    ) -> Result<(StatePath, usize), ivm::VMError> {
        let (path, path_len) = self.decode_durable_state_path_payload(vm, pointer)?;
        ivm::host::validate_declared_state_path(vm, &path)?;
        Ok((path, path_len))
    }

    fn decode_durable_state_scan_path(
        &self,
        vm: &IVM,
        pointer: u64,
    ) -> Result<(StatePath, usize), ivm::VMError> {
        let (path, path_len) = self.decode_durable_state_path_payload(vm, pointer)?;
        ivm::host::validate_declared_state_scan_path(vm, &path)?;
        Ok((path, path_len))
    }

    fn load_state_value(vm: &mut IVM, stored: &[u8]) -> Result<(), ivm::VMError> {
        ivm::host::validate_state_value_payload_len(stored.len())?;
        let mut env = Vec::with_capacity(7 + stored.len() + Hash::LENGTH);
        env.extend_from_slice(&(PointerType::NoritoBytes as u16).to_be_bytes());
        env.push(1);
        let env_len = u32::try_from(stored.len()).map_err(|_| ivm::VMError::NoritoInvalid)?;
        env.extend_from_slice(&env_len.to_be_bytes());
        env.extend_from_slice(stored);
        let h: [u8; Hash::LENGTH] = Hash::new(stored).into();
        env.extend_from_slice(&h);
        let p = vm.alloc_host_tlv(&env)?;
        vm.set_register(10, p);
        Ok(())
    }

    /// Decode a typed TLV envelope from a provenance-valid pointer-ABI region.
    ///
    /// - `ptr` points to the start of the TLV envelope.
    /// - `expected` is the pointer‑ABI type id that must match the envelope's `type_id`.
    /// - Also enforces that the `expected` type is allowed under the program's syscall policy.
    ///
    /// Returns the decoded value on success or a structured VM error on failure.
    ///
    /// # Errors
    /// Returns an error if the pointer type does not match, the type is not allowed
    /// by the current syscall policy, or the Norito payload cannot be decoded.
    fn decode_pointer_tlv<'a>(
        vm: &'a IVM,
        ptr: u64,
        expected: PointerType,
    ) -> Result<pointer_abi::Tlv<'a>, ivm::VMError> {
        let tlv = vm.validate_tlv(ptr)?;
        if tlv.type_id != expected {
            return Err(ivm::VMError::NoritoInvalid);
        }
        Ok(tlv)
    }

    /// Decode a typed pointer-ABI TLV into a Norito value.
    ///
    /// The decoder accepts pointers in INPUT or allocated HEAP, as well as
    /// exact loader-validated literal TLVs from the contract image.
    ///
    /// # Errors
    /// Returns an error if the pointer type does not match, the type is not allowed
    /// by the current syscall policy, or the Norito payload cannot be decoded.
    pub fn decode_tlv_typed<T>(vm: &IVM, ptr: u64, expected: PointerType) -> Result<T, ivm::VMError>
    where
        T: norito::codec::Decode + norito::codec::Encode,
    {
        let tlv = Self::decode_pointer_tlv(vm, ptr, expected)?;
        decode_canonical_norito(tlv.payload).map_err(|_| ivm::VMError::DecodeError)
    }

    fn decode_quantity(vm: &IVM, ptr: u64) -> Result<Quantity, ivm::VMError> {
        let tlv = Self::decode_pointer_tlv(vm, ptr, PointerType::Quantity)?;
        QuantityValueV1::decode_frame(tlv.payload)
            .map(QuantityValueV1::into_quantity)
            .map_err(|_| ivm::VMError::DecodeError)
    }

    fn decode_optional_amount(vm: &IVM, ptr: u64) -> Result<Option<Quantity>, ivm::VMError> {
        let layout = ivm::sum::SumLayoutV1::option(1).map_err(|_| ivm::VMError::DecodeError)?;
        let (is_some, payload) = ivm::sum::read_words(vm, ptr, layout)?;
        if !is_some {
            return Ok(None);
        }
        let amount_ptr = payload.first().copied().ok_or(ivm::VMError::DecodeError)?;
        Self::decode_quantity(vm, amount_ptr).map(Some)
    }

    fn decode_optional_string(vm: &IVM, ptr: u64) -> Result<Option<String>, ivm::VMError> {
        let layout = ivm::sum::SumLayoutV1::option(1).map_err(|_| ivm::VMError::DecodeError)?;
        let (is_some, payload) = ivm::sum::read_words(vm, ptr, layout)?;
        if !is_some {
            return Ok(None);
        }
        let string_ptr = payload.first().copied().ok_or(ivm::VMError::DecodeError)?;
        let bytes = Self::decode_tlv_blob(vm, string_ptr)?;
        String::from_utf8(bytes)
            .map(Some)
            .map_err(|_| ivm::VMError::DecodeError)
    }

    fn decode_query_key<T>(vm: &IVM, ptr: u64, expected: PointerType) -> Result<T, ivm::VMError>
    where
        T: norito::codec::Decode + norito::codec::Encode,
    {
        let tlv = Self::decode_pointer_tlv(vm, ptr, expected)?;
        decode_canonical_norito(tlv.payload).map_err(|_| ivm::VMError::DecodeError)
    }

    fn decode_contract_instance_lookup(
        vm: &IVM,
        ptr: u64,
    ) -> Result<ContractInstanceLookup, ivm::VMError> {
        if let Ok(address) =
            Self::decode_tlv_typed::<ContractAddress>(vm, ptr, PointerType::NoritoBytes)
        {
            return Ok(ContractInstanceLookup::Address(address));
        }
        let alias_name = Self::decode_tlv_typed::<Name>(vm, ptr, PointerType::Name)?;
        let alias = alias_name
            .as_ref()
            .parse::<ContractAlias>()
            .map_err(|_| ivm::VMError::NoritoInvalid)?;
        Ok(ContractInstanceLookup::Alias(alias))
    }

    /// Decode a blob pointer-ABI TLV into owned bytes.
    ///
    /// # Errors
    /// Returns an error if the pointer is invalid for the active ABI policy.
    pub fn decode_tlv_blob(vm: &IVM, ptr: u64) -> Result<Vec<u8>, ivm::VMError> {
        let tlv = Self::decode_pointer_tlv(vm, ptr, PointerType::Blob)?;
        Ok(tlv.payload.to_vec())
    }

    /// Decode a JSON pointer-ABI TLV containing Norito-framed JSON.
    ///
    /// # Errors
    /// Returns an error if the pointer is invalid for the active ABI policy or the payload fails to decode.
    pub fn decode_tlv_json(vm: &IVM, ptr: u64) -> Result<Json, ivm::VMError> {
        let tlv = Self::decode_pointer_tlv(vm, ptr, PointerType::Json)?;
        decode_canonical_norito(tlv.payload).map_err(|_| ivm::VMError::DecodeError)
    }

    fn permission_from_name(name: &Name) -> Permission {
        Permission::new(name.as_ref().to_string(), Json::new(()))
    }

    fn permission_from_value(value: &json::Value) -> Result<Permission, ivm::VMError> {
        if let Some(name) = value.as_str() {
            return Ok(Permission::new(name.to_string(), Json::new(())));
        }
        if let Some(map) = value.as_object() {
            if let Ok(permission) = json::from_value::<Permission>(value.clone()) {
                return Ok(permission);
            }
            let name = map
                .get("name")
                .and_then(json::Value::as_str)
                .ok_or(ivm::VMError::DecodeError)?;
            let payload = map.get("payload").cloned().unwrap_or(json::Value::Null);
            return Ok(Permission::new(name.to_string(), Json::from(payload)));
        }
        Err(ivm::VMError::DecodeError)
    }

    fn permission_from_json(value: &Json) -> Result<Permission, ivm::VMError> {
        let value: json::Value = value
            .try_into_any_norito::<json::Value>()
            .map_err(|_| ivm::VMError::DecodeError)?;
        Self::permission_from_value(&value)
    }

    fn permissions_from_value(value: &json::Value) -> Result<Permissions, ivm::VMError> {
        if let Ok(perms) = json::from_value::<Permissions>(value.clone()) {
            return Ok(perms);
        }
        let array = value.as_array().map_or_else(
            || {
                value.as_object().and_then(|map| {
                    map.get("permissions")
                        .or_else(|| map.get("perms"))
                        .or_else(|| map.get("permission"))
                        .and_then(json::Value::as_array)
                })
            },
            Some,
        );
        if let Some(items) = array {
            let mut perms = Permissions::new();
            for item in items {
                let perm = Self::permission_from_value(item)?;
                perms.insert(perm);
            }
            return Ok(perms);
        }
        let perm = Self::permission_from_value(value)?;
        let mut perms = Permissions::new();
        perms.insert(perm);
        Ok(perms)
    }

    fn permissions_from_json(value: &Json) -> Result<Permissions, ivm::VMError> {
        let value: json::Value = value
            .try_into_any_norito::<json::Value>()
            .map_err(|_| ivm::VMError::DecodeError)?;
        Self::permissions_from_value(&value)
    }

    fn public_key_from_value(value: &json::Value) -> Result<PublicKey, ivm::VMError> {
        if let Some(key_str) = value.as_str() {
            return key_str
                .parse::<PublicKey>()
                .map_err(|_| ivm::VMError::DecodeError);
        }
        if let Some(map) = value.as_object() {
            if let Some(key_value) = map
                .get("public_key")
                .or_else(|| map.get("publicKey"))
                .or_else(|| map.get("key"))
            {
                return Self::public_key_from_value(key_value);
            }
        }
        Err(ivm::VMError::DecodeError)
    }

    fn public_key_from_json(value: &Json) -> Result<PublicKey, ivm::VMError> {
        if let Ok(key) = value.try_into_any_norito::<PublicKey>() {
            return Ok(key);
        }
        let value: json::Value = value
            .try_into_any_norito::<json::Value>()
            .map_err(|_| ivm::VMError::DecodeError)?;
        Self::public_key_from_value(&value)
    }

    fn peer_id_from_value(value: &json::Value) -> Result<PeerId, ivm::VMError> {
        if let Some(peer_str) = value.as_str() {
            if let Ok(peer_id) = PeerId::from_str(peer_str) {
                return Ok(peer_id);
            }
            if let Ok(peer) = Peer::from_str(peer_str) {
                return Ok(peer.id().clone());
            }
            return Err(ivm::VMError::DecodeError);
        }
        if let Some(map) = value.as_object() {
            if let Some(peer_value) = map
                .get("peer")
                .or_else(|| map.get("peer_id"))
                .or_else(|| map.get("peerId"))
            {
                return Self::peer_id_from_value(peer_value);
            }
            if let Some(key_value) = map
                .get("public_key")
                .or_else(|| map.get("publicKey"))
                .or_else(|| map.get("key"))
            {
                let key = Self::public_key_from_value(key_value)?;
                return Ok(PeerId::from(key));
            }
        }
        Err(ivm::VMError::DecodeError)
    }

    fn register_peer_from_json(value: &Json) -> Result<RegisterPeerWithPop, ivm::VMError> {
        if let Ok(request) = value.try_into_any_norito::<RegisterPeerWithPop>() {
            return Ok(request);
        }
        let value: json::Value = value
            .try_into_any_norito::<json::Value>()
            .map_err(|_| ivm::VMError::DecodeError)?;
        Self::register_peer_from_value(&value)
    }

    fn register_peer_from_value(value: &json::Value) -> Result<RegisterPeerWithPop, ivm::VMError> {
        if let Ok(request) = json::from_value::<RegisterPeerWithPop>(value.clone()) {
            return Ok(request);
        }
        let map = value.as_object().ok_or(ivm::VMError::DecodeError)?;
        let peer_value = map
            .get("peer")
            .or_else(|| map.get("peer_id"))
            .or_else(|| map.get("peerId"))
            .or_else(|| map.get("public_key"))
            .or_else(|| map.get("publicKey"))
            .or_else(|| map.get("key"))
            .ok_or(ivm::VMError::DecodeError)?;
        let peer_id = Self::peer_id_from_value(peer_value)?;
        let pop_value = map.get("pop").ok_or(ivm::VMError::DecodeError)?;
        let pop: Vec<u8> =
            json::from_value(pop_value.clone()).map_err(|_| ivm::VMError::DecodeError)?;
        let mut request = RegisterPeerWithPop::new(peer_id, pop);
        if let Some(value) = map.get("activation_at") {
            request.activation_at =
                Some(json::from_value(value.clone()).map_err(|_| ivm::VMError::DecodeError)?);
        }
        if let Some(value) = map.get("expiry_at") {
            request.expiry_at =
                Some(json::from_value(value.clone()).map_err(|_| ivm::VMError::DecodeError)?);
        }
        if let Some(value) = map.get("hsm") {
            request.hsm =
                Some(json::from_value(value.clone()).map_err(|_| ivm::VMError::DecodeError)?);
        }
        Ok(request)
    }

    fn decode_permission(vm: &IVM, ptr: u64) -> Result<Permission, ivm::VMError> {
        let tlv = vm.validate_tlv(ptr)?;
        match tlv.type_id {
            PointerType::Name => {
                let name: Name = Self::decode_tlv_typed(vm, ptr, PointerType::Name)?;
                Ok(Self::permission_from_name(&name))
            }
            PointerType::Json => {
                let payload = Self::decode_tlv_json(vm, ptr)?;
                Self::permission_from_json(&payload)
            }
            _ => Err(ivm::VMError::NoritoInvalid),
        }
    }

    fn decode_header<T>(payload: &[u8]) -> Result<T, ivm::VMError>
    where
        T: norito::codec::Decode + norito::codec::Encode,
    {
        decode_canonical_norito(payload).map_err(|_| ivm::VMError::NoritoInvalid)
    }

    fn expect_tlv(vm: &IVM, ptr: u64, expected: PointerType) -> Result<ivm::Tlv<'_>, ivm::VMError> {
        let tlv = vm.validate_tlv(ptr)?;
        if tlv.type_id != expected {
            return Err(ivm::VMError::NoritoInvalid);
        }
        if !is_type_allowed_for_policy(vm.syscall_policy(), expected) {
            return Err(ivm::VMError::AbiTypeNotAllowed {
                abi: vm.abi_version(),
                type_id: expected as u16,
            });
        }
        Ok(tlv)
    }

    #[cfg(feature = "telemetry")]
    fn note_axt_proof_cache_event(&self, event: &'static str) {
        if let Some(telemetry) = self.telemetry.as_ref() {
            telemetry.note_axt_proof_cache_event(event);
        }
    }

    #[cfg(feature = "telemetry")]
    fn note_axt_proof_cache_state(&self, dsid: DataSpaceId, entry: &CachedProofEntry) {
        let manifest_root = entry.manifest_root.unwrap_or([0; 32]);
        if let Some(telemetry) = self.telemetry.as_ref() {
            telemetry.set_axt_proof_cache_state(
                dsid,
                entry.status,
                manifest_root,
                entry.verified_slot,
                entry.expiry_slot,
            );
        }
    }

    #[cfg(not(feature = "telemetry"))]
    #[allow(clippy::unused_self)]
    fn note_axt_proof_cache_state(&self, _dsid: DataSpaceId, _entry: &CachedProofEntry) {}

    #[cfg(feature = "telemetry")]
    fn clear_axt_proof_cache_state(&self, dsid: DataSpaceId, entry: &CachedProofEntry) {
        let manifest_root = entry.manifest_root.unwrap_or([0; 32]);
        if let Some(telemetry) = self.telemetry.as_ref() {
            telemetry.clear_axt_proof_cache_state(
                dsid,
                entry.status,
                manifest_root,
                entry.verified_slot,
            );
        }
    }

    #[cfg(not(feature = "telemetry"))]
    #[allow(clippy::unused_self)]
    fn clear_axt_proof_cache_state(&self, _dsid: DataSpaceId, _entry: &CachedProofEntry) {}

    #[cfg(not(feature = "telemetry"))]
    #[allow(clippy::unused_self)]
    fn note_axt_proof_cache_event(&self, _event: &'static str) {}

    fn policy_current_slot(snapshot: &AxtPolicySnapshot) -> Option<u64> {
        snapshot
            .entries
            .iter()
            .map(|binding| binding.policy.current_slot)
            .filter(|slot| *slot > 0)
            .max()
    }

    fn axt_expiry_slot_with_skew(&self, expiry_slot: u64, override_ms: Option<u32>) -> u64 {
        ivm::axt::expiry_slot_with_skew(
            expiry_slot,
            self.axt_timing.slot_length_ms,
            self.axt_timing.max_clock_skew_ms,
            override_ms,
        )
    }

    fn reset_axt_proof_cache_for_slot(&mut self, slot: Option<u64>) {
        let slot = slot.filter(|value| *value > 0);
        if let Some(current_slot) = slot {
            let ttl_window = self
                .axt_timing
                .proof_cache_ttl_slots
                .get()
                .saturating_sub(1);
            let min_valid_slot = current_slot.saturating_sub(ttl_window);
            let mut expired = Vec::new();
            for (dsid, entry) in self.axt_proof_cache.iter() {
                let expired_for_slot =
                    entry.verified_slot > 0 && entry.verified_slot < min_valid_slot;
                let expired_for_expiry = entry
                    .expiry_slot
                    .is_some_and(|expiry| expiry > 0 && current_slot > expiry);
                if expired_for_slot || expired_for_expiry {
                    expired.push(*dsid);
                }
            }
            if !expired.is_empty() {
                for dsid in expired {
                    if let Some(entry) = Arc::make_mut(&mut self.axt_proof_cache).remove(&dsid) {
                        self.clear_axt_proof_cache_state(dsid, &entry);
                    }
                }
                self.note_axt_proof_cache_event(AXT_PROOF_CACHE_EXPIRED);
            }
            self.axt_proof_cache_slot = Some(current_slot);
        } else {
            self.axt_proof_cache_slot = slot.or(self.axt_proof_cache_slot);
        }
    }

    fn policy_entry_for(&self, dsid: DataSpaceId) -> Option<AxtPolicyEntry> {
        self.axt_policy_snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.entries.iter().find(|entry| entry.dsid == dsid))
            .map(|binding| binding.policy)
    }

    fn current_axt_policy_version(&self) -> Option<u64> {
        self.axt_policy_snapshot
            .as_ref()
            .map(|snapshot| snapshot.version)
    }

    fn prune_axt_replay_ledger(&mut self, current_slot: u64) {
        let retention_slots = self.axt_timing.replay_retention_slots.get();
        let stale: Vec<_> = self
            .axt_replay_ledger
            .iter()
            .filter(|(_, entry)| entry.is_expired(current_slot, retention_slots))
            .map(|(key, _)| *key)
            .collect();
        for key in stale {
            Arc::make_mut(&mut self.axt_replay_ledger).remove(&key);
        }
    }

    fn replay_retain_until_slot(&self, handle: &AssetHandle, current_slot: u64) -> u64 {
        let expiry_slot =
            self.axt_expiry_slot_with_skew(handle.expiry_slot, handle.max_clock_skew_ms);
        let retention_cap =
            current_slot.saturating_add(self.axt_timing.replay_retention_slots.get());
        expiry_slot.max(retention_cap)
    }

    /// Atomically hydrate AXT timing, policy, and replay state from one immutable snapshot.
    ///
    /// Policy construction and replay-ledger projection complete before the
    /// host is mutated. Entries already expired at the snapshot's current AXT
    /// slot are omitted. A successful replacement aborts any active envelope,
    /// because its proofs were admitted under the previous policy or timing.
    ///
    /// # Errors
    ///
    /// Returns [`AxtPolicySnapshotValidationError`] without changing the host
    /// when the state projects a non-canonical AXT policy snapshot.
    pub fn hydrate_axt_state(
        &mut self,
        state: &impl StateReadOnly,
    ) -> Result<(), AxtPolicySnapshotValidationError> {
        let timing = state.nexus().axt;
        let snapshot = state.axt_policy_snapshot();
        let policy = ivm::axt::SnapshotAxtPolicy::new_with_timing(
            &snapshot,
            timing.slot_length_ms,
            timing.max_clock_skew_ms,
        )?;
        let current_slot = current_axt_slot_for_state(state);
        let retention_slots = timing.replay_retention_slots.get();
        let mut replay_ledger = BTreeMap::new();
        for (key, entry) in state.world().axt_replay_ledger().iter() {
            if !entry.is_expired(current_slot, retention_slots) {
                replay_ledger.insert(*key, *entry);
            }
        }

        self.axt_timing = timing;
        self.axt_replay_ledger = Arc::new(replay_ledger);
        self.install_validated_axt_policy_snapshot(&snapshot, policy);
        self.note_axt_proof_cache_event(AXT_PROOF_CACHE_CLEARED);
        Ok(())
    }

    fn verify_fastpq_envelope_binding(
        &mut self,
        dsid: DataSpaceId,
        envelope: &ModelAxtProofEnvelope,
        policy: AxtPolicyEntry,
    ) -> Result<(), ivm::VMError> {
        let Some(binding) = envelope.fastpq_binding.as_ref() else {
            self.record_axt_reject(
                AxtRejectReason::Proof,
                Some(dsid),
                Some(policy.target_lane),
                "FASTPQ proof envelope is missing fastpq_binding",
            );
            return Err(ivm::VMError::PermissionDenied);
        };
        if binding.source_dsid != dsid.as_u64() {
            self.record_axt_reject(
                AxtRejectReason::Proof,
                Some(dsid),
                Some(policy.target_lane),
                "FASTPQ binding source_dsid mismatch",
            );
            return Err(ivm::VMError::PermissionDenied);
        }
        fastpq_prover::verify_axt_proof_envelope(envelope).map_err(|err| {
            self.record_axt_reject(
                AxtRejectReason::Proof,
                Some(dsid),
                Some(policy.target_lane),
                format!("FASTPQ verification failed: {err}"),
            );
            ivm::VMError::PermissionDenied
        })?;
        Ok(())
    }

    #[allow(clippy::too_many_lines)]
    fn validate_axt_proof(
        &mut self,
        dsid: DataSpaceId,
        proof: &ProofBlob,
        policy: AxtPolicyEntry,
    ) -> Result<(), ivm::VMError> {
        self.clear_axt_reject();
        let current_slot = Some(policy.current_slot);
        let expected_manifest = Some(policy.manifest_root);
        self.reset_axt_proof_cache_for_slot(current_slot);

        if policy.manifest_root.iter().all(|byte| *byte == 0) {
            self.record_axt_reject(
                AxtRejectReason::Manifest,
                Some(dsid),
                Some(policy.target_lane),
                "policy manifest root is zeroed",
            );
            return Err(ivm::VMError::PermissionDenied);
        }
        if proof.payload.is_empty() {
            self.record_axt_reject(
                AxtRejectReason::Proof,
                Some(dsid),
                Some(policy.target_lane),
                "empty proof payload",
            );
            return Err(ivm::VMError::NoritoInvalid);
        }
        if proof.expiry_slot == Some(0) {
            self.record_axt_reject(
                AxtRejectReason::Proof,
                Some(dsid),
                Some(policy.target_lane),
                "proof expiry slot is zero",
            );
            return Err(ivm::VMError::NoritoInvalid);
        }
        let expiry_with_skew = proof
            .expiry_slot
            .map(|slot| self.axt_expiry_slot_with_skew(slot, None));
        if !self.try_reserve_output(1, proof.payload.len().saturating_add(128)) {
            return Err(ivm::VMError::PermissionDenied);
        }
        // Keep the recorded proof expiry as provided; skew is only applied to cache/slot checks.
        let proof_for_state = ProofBlob {
            payload: proof.payload.clone(),
            expiry_slot: proof.expiry_slot,
        };

        let digest: [u8; 32] = Hash::new(&proof.payload).into();
        let mut cache_snapshot: Option<CachedProofEntry> = None;
        let mut cache_event: Option<&'static str> = None;
        let mut cache_hit_valid = false;
        let mut cache_hit_invalid = false;
        if let Some(entry) = Arc::make_mut(&mut self.axt_proof_cache).get_mut(&dsid) {
            if entry.digest == digest
                && entry.is_applicable_for_slot(
                    current_slot,
                    expected_manifest,
                    self.axt_timing.proof_cache_ttl_slots,
                )
            {
                entry.status = if entry.valid {
                    AXT_PROOF_CACHE_HIT
                } else {
                    AXT_PROOF_CACHE_REJECT
                };
                cache_snapshot = Some(*entry);
                cache_event = Some(entry.status);
                cache_hit_valid = entry.valid;
                cache_hit_invalid = !entry.valid;
            } else if !entry.is_applicable_for_slot(
                current_slot,
                expected_manifest,
                self.axt_timing.proof_cache_ttl_slots,
            ) {
                entry.status = AXT_PROOF_CACHE_EXPIRED;
                cache_snapshot = Some(*entry);
                cache_event = Some(AXT_PROOF_CACHE_EXPIRED);
            }
        }

        if let Some(entry) = cache_snapshot.as_ref() {
            self.note_axt_proof_cache_state(dsid, entry);
        }
        if let Some(event) = cache_event {
            self.note_axt_proof_cache_event(event);
        }
        if cache_hit_valid {
            let state = Arc::make_mut(self.axt_state.as_mut().expect("axt_state checked above"));
            state.record_proof(dsid, Some(proof_for_state.clone()), None)?;
            return Ok(());
        }
        if cache_hit_invalid {
            self.record_axt_reject(
                AxtRejectReason::ReplayCache,
                Some(dsid),
                Some(policy.target_lane),
                format!(
                    "proof cache rejected payload (manifest_root={})",
                    hex::encode(policy.manifest_root)
                ),
            );
            return Err(ivm::VMError::PermissionDenied);
        }

        let envelope =
            decode_canonical_norito::<ModelAxtProofEnvelope>(&proof.payload).map_err(|err| {
                self.record_axt_reject(
                    AxtRejectReason::Proof,
                    Some(dsid),
                    Some(policy.target_lane),
                    format!("proof payload is not an AXT proof envelope: {err}"),
                );
                self.note_axt_proof_cache_event(AXT_PROOF_CACHE_REJECT);
                ivm::VMError::NoritoInvalid
            })?;
        if envelope.dsid != dsid || envelope.manifest_root != policy.manifest_root {
            self.record_axt_reject(
                AxtRejectReason::Manifest,
                Some(dsid),
                Some(policy.target_lane),
                format!(
                    "proof does not match policy manifest_root={}",
                    hex::encode(policy.manifest_root)
                ),
            );
            self.note_axt_proof_cache_event(AXT_PROOF_CACHE_REJECT);
            return Err(ivm::VMError::PermissionDenied);
        }

        if let Some(expiry_slot) = expiry_with_skew {
            if policy.current_slot > 0 && policy.current_slot > expiry_slot {
                if let Some(entry) = Arc::make_mut(&mut self.axt_proof_cache).remove(&dsid) {
                    self.clear_axt_proof_cache_state(dsid, &entry);
                }
                self.note_axt_proof_cache_event(AXT_PROOF_CACHE_EXPIRED);
                self.record_axt_reject(
                    AxtRejectReason::Expiry,
                    Some(dsid),
                    Some(policy.target_lane),
                    format!(
                        "proof expired (policy_slot={}, expiry_slot={expiry_slot})",
                        policy.current_slot
                    ),
                );
                return Err(ivm::VMError::PermissionDenied);
            }
        }

        self.verify_fastpq_envelope_binding(dsid, &envelope, policy)?;

        let state = Arc::make_mut(self.axt_state.as_mut().expect("axt_state checked above"));
        state.record_proof(dsid, Some(proof_for_state), None)?;
        self.cache_proof_entry(
            dsid,
            digest,
            expiry_with_skew,
            current_slot,
            expected_manifest,
            true,
            AXT_PROOF_CACHE_MISS,
        );
        self.note_axt_proof_cache_event(AXT_PROOF_CACHE_MISS);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn cache_proof_entry(
        &mut self,
        dsid: DataSpaceId,
        digest: [u8; 32],
        expiry_deadline_slot: Option<u64>,
        current_slot: Option<u64>,
        manifest_root: Option<[u8; 32]>,
        valid: bool,
        status: &'static str,
    ) {
        if let Some(existing) = self.axt_proof_cache.get(&dsid) {
            self.clear_axt_proof_cache_state(dsid, existing);
        }
        Arc::make_mut(&mut self.axt_proof_cache).insert(
            dsid,
            CachedProofEntry {
                digest,
                expiry_slot: expiry_deadline_slot,
                verified_slot: current_slot.unwrap_or(0),
                manifest_root,
                valid,
                status,
            },
        );
        if let Some(slot) = current_slot.filter(|value| *value > 0) {
            self.axt_proof_cache_slot = Some(slot);
        }
        if let Some(entry) = self.axt_proof_cache.get(&dsid) {
            self.note_axt_proof_cache_state(dsid, entry);
        }
    }

    #[inline]
    #[cfg_attr(not(feature = "zk-halo2-ipa"), allow(clippy::unnecessary_wraps))]
    #[cfg(test)]
    fn compute_envelope_hash(payload: &[u8]) -> Result<[u8; 32], ivm::VMError> {
        #[cfg(feature = "zk-halo2-ipa")]
        {
            if norito::decode_from_bytes::<iroha_data_model::zk::OpenVerifyEnvelope>(payload)
                .is_err()
            {
                return Err(ivm::VMError::NoritoInvalid);
            }
        }
        Ok(iroha_crypto::Hash::new(payload).into())
    }

    fn len_to_u32(len: usize) -> Result<u32, ivm::VMError> {
        u32::try_from(len).map_err(|_| ivm::VMError::NoritoInvalid)
    }

    fn alloc_tlv_payload(
        vm: &mut IVM,
        pointer_type: PointerType,
        payload: &[u8],
    ) -> Result<u64, ivm::VMError> {
        let out = Self::encode_tlv_payload(pointer_type, payload)?;
        vm.alloc_host_tlv(&out)
    }

    fn encode_tlv_payload(
        pointer_type: PointerType,
        payload: &[u8],
    ) -> Result<Vec<u8>, ivm::VMError> {
        let payload_len = Self::len_to_u32(payload.len())?;
        let mut out = Vec::with_capacity(7 + payload.len() + Hash::LENGTH);
        out.extend_from_slice(&(pointer_type as u16).to_be_bytes());
        out.push(1);
        out.extend_from_slice(&payload_len.to_be_bytes());
        out.extend_from_slice(payload);
        let h: [u8; Hash::LENGTH] = Hash::new(payload).into();
        out.extend_from_slice(&h);
        Ok(out)
    }

    fn alloc_norito_bytes(vm: &mut IVM, payload: &[u8]) -> Result<u64, ivm::VMError> {
        Self::alloc_tlv_payload(vm, PointerType::NoritoBytes, payload)
    }

    fn snapshot_nested_contract_call(&mut self) -> NestedContractCallHostSnapshot {
        let output_count_before = self.instruction_queue_count;
        let output_bytes_before = self.instruction_queue_encoded_bytes;
        let output_violation_before = self.instruction_queue_violation;
        let journal_depth = self.nested_contract_call_journals.len();
        self.nested_contract_call_journals
            .push(NestedContractCallJournal {
                state_writes_len: self.state_access_log.state_writes.len(),
                ..NestedContractCallJournal::default()
            });
        NestedContractCallHostSnapshot {
            authority: self.authority.clone(),
            execution_class: self.execution_class,
            local_debug_artifacts: self.local_debug_artifacts,
            current_contract_runtime_context: self.current_contract_runtime_context.clone(),
            current_entrypoint_authorization: self.current_entrypoint_authorization.clone(),
            args: self.args.take(),
            entrypoint_argument_record: self.entrypoint_argument_record.take(),
            prepared_argument_record_pointer: self.prepared_argument_record_pointer,
            fastpq_batch_entries: self.fastpq_batch_entries.take(),
            default: self.default.begin_forwarded_call(),
            nft_seq: self.nft_seq,
            queued_len: self.queued.len(),
            journal_depth,
            durable_read_paths_complete: self.state_access_log.durable_read_paths_complete,
            axt_state: self.axt_state.clone(),
            completed_axt_len: self.completed_axt.len(),
            zk_verified_transfer: self.zk_verified_transfer.clone(),
            zk_verified_unshield: self.zk_verified_unshield.clone(),
            zk_verified_ballot: self.zk_verified_ballot.clone(),
            zk_verified_tally: self.zk_verified_tally.clone(),
            zk_last_env_hash_transfer: self.zk_last_env_hash_transfer.clone(),
            zk_last_env_hash_unshield: self.zk_last_env_hash_unshield.clone(),
            zk_last_env_hash_ballot: self.zk_last_env_hash_ballot.clone(),
            zk_last_env_hash_tally: self.zk_last_env_hash_tally.clone(),
            axt_replay_ledger: self.axt_replay_ledger.clone(),
            axt_proof_cache_slot: self.axt_proof_cache_slot,
            axt_proof_cache: self.axt_proof_cache.clone(),
            last_axt_reject: self.last_axt_reject.clone(),
            amx_budget_violation: self.amx_budget_violation,
            output_count_before,
            output_bytes_before,
            output_violation_before,
        }
    }

    fn finish_nested_contract_call(
        &mut self,
        snapshot: NestedContractCallHostSnapshot,
        outcome: NestedContractCallOutcome,
    ) -> Result<(), ivm::VMError> {
        let NestedContractCallHostSnapshot {
            authority,
            execution_class,
            local_debug_artifacts,
            current_contract_runtime_context,
            current_entrypoint_authorization,
            args,
            entrypoint_argument_record,
            prepared_argument_record_pointer,
            fastpq_batch_entries,
            default,
            nft_seq,
            queued_len,
            journal_depth,
            durable_read_paths_complete,
            axt_state,
            completed_axt_len,
            zk_verified_transfer,
            zk_verified_unshield,
            zk_verified_ballot,
            zk_verified_tally,
            zk_last_env_hash_transfer,
            zk_last_env_hash_unshield,
            zk_last_env_hash_ballot,
            zk_last_env_hash_tally,
            axt_replay_ledger,
            axt_proof_cache_slot,
            axt_proof_cache,
            last_axt_reject,
            amx_budget_violation,
            output_count_before,
            output_bytes_before,
            output_violation_before,
        } = snapshot;
        if self.nested_contract_call_journals.len() != journal_depth.saturating_add(1) {
            return Err(ivm::VMError::DecodeError);
        }
        let journal = self
            .nested_contract_call_journals
            .pop()
            .ok_or(ivm::VMError::DecodeError)?;

        self.authority = authority;
        self.execution_class = execution_class;
        self.local_debug_artifacts |= local_debug_artifacts;
        self.current_contract_runtime_context = current_contract_runtime_context;
        self.current_entrypoint_authorization = current_entrypoint_authorization;
        self.args = args;
        self.entrypoint_argument_record = entrypoint_argument_record;
        self.prepared_argument_record_pointer = prepared_argument_record_pointer;
        self.fastpq_batch_entries = fastpq_batch_entries;

        if matches!(outcome, NestedContractCallOutcome::Commit) {
            if !self.default.commit_forwarded_call(default) {
                return Err(ivm::VMError::DecodeError);
            }
            return Ok(());
        }

        if !self.default.rollback_forwarded_call(default) {
            return Err(ivm::VMError::DecodeError);
        }
        let preserve_reads = matches!(
            outcome,
            NestedContractCallOutcome::RollbackViewPreservingReads
        );
        let preserved_read_items = if preserve_reads {
            journal
                .new_read_keys
                .len()
                .saturating_add(journal.new_durable_read_paths.len())
        } else {
            0
        };
        let preserved_read_bytes = if preserve_reads {
            journal
                .new_read_keys
                .iter()
                .chain(journal.new_durable_read_paths.iter())
                .fold(0_usize, |total, key| {
                    total.saturating_add(key.len().saturating_add(64))
                })
        } else {
            0
        };
        let child_output_violation = self.instruction_queue_violation;
        let preserve_child_read_violation = preserve_reads
            && !self.state_access_log.durable_read_paths_complete
            && child_output_violation.is_some();
        let NestedContractCallJournal {
            durable_state_originals,
            new_read_keys,
            new_write_keys,
            new_durable_read_paths,
            state_writes_len,
        } = journal;
        self.nft_seq = nft_seq;
        self.queued.truncate(queued_len);
        for (key, original) in durable_state_originals {
            match original.overlay {
                Some(value) => {
                    self.durable_state_overlay.insert(key.clone(), value);
                }
                None => {
                    self.durable_state_overlay.remove(&key);
                }
            }
            match original.authorization {
                Some(authorization) => {
                    self.durable_state_authorizations.insert(key, authorization);
                }
                None => {
                    self.durable_state_authorizations.remove(&key);
                }
            }
        }
        for key in new_write_keys {
            self.state_access_log.write_keys.remove(&key);
        }
        self.state_access_log
            .state_writes
            .truncate(state_writes_len);
        if !preserve_reads {
            for key in new_read_keys {
                self.state_access_log.read_keys.remove(&key);
            }
            for path in new_durable_read_paths {
                self.state_access_log.durable_read_paths.remove(&path);
            }
            self.state_access_log.durable_read_paths_complete = durable_read_paths_complete;
        }
        self.axt_state = axt_state;
        self.completed_axt.truncate(completed_axt_len);
        self.zk_verified_transfer = zk_verified_transfer;
        self.zk_verified_unshield = zk_verified_unshield;
        self.zk_verified_ballot = zk_verified_ballot;
        self.zk_verified_tally = zk_verified_tally;
        self.zk_last_env_hash_transfer = zk_last_env_hash_transfer;
        self.zk_last_env_hash_unshield = zk_last_env_hash_unshield;
        self.zk_last_env_hash_ballot = zk_last_env_hash_ballot;
        self.zk_last_env_hash_tally = zk_last_env_hash_tally;
        self.axt_replay_ledger = axt_replay_ledger;
        self.axt_proof_cache_slot = axt_proof_cache_slot;
        self.axt_proof_cache = axt_proof_cache;
        self.last_axt_reject = last_axt_reject;
        self.amx_budget_violation = amx_budget_violation;
        self.instruction_queue_count = output_count_before;
        self.instruction_queue_encoded_bytes = output_bytes_before;
        self.instruction_queue_violation = output_violation_before;
        if preserve_reads
            && output_violation_before.is_none()
            && !self.try_reserve_output(preserved_read_items, preserved_read_bytes)
        {
            self.state_access_log.durable_read_paths_complete = false;
        }
        if preserve_child_read_violation && self.instruction_queue_violation.is_none() {
            self.instruction_queue_violation = child_output_violation;
        }
        Ok(())
    }

    fn encode_nested_contract_return(
        vm: &IVM,
        schema: Option<&iroha_data_model::smart_contract::entrypoint::EntrypointValueTypeV1>,
        max_record_bytes: usize,
    ) -> Result<Option<Vec<u8>>, ivm::VMError> {
        let Some(schema) = schema else {
            return Ok(None);
        };
        let record = crate::smartcontracts::ivm::return_value::encode_entrypoint_return_record_bytes_bounded(
            vm,
            schema,
            max_record_bytes,
        )
        .map_err(|error| {
                match error {
                    crate::smartcontracts::ivm::return_value::EntrypointReturnDecodeError::Privacy {
                        reason,
                        ..
                    } => reason,
                    crate::smartcontracts::ivm::return_value::EntrypointReturnDecodeError::RecordTooLarge {
                        max_bytes,
                        ..
                    } if max_bytes
                        < iroha_data_model::smart_contract::entrypoint::MAX_ENTRYPOINT_RETURN_RECORD_BYTES =>
                    {
                        ivm::VMError::OutOfGas
                    }
                    _ => ivm::VMError::DecodeError,
                }
            })?;
        let complete_boundary_bytes = record
            .len()
            .checked_add(
                iroha_data_model::smart_contract::entrypoint::ENTRYPOINT_RETURN_TLV_ENVELOPE_BYTES_V1,
            )
            .ok_or(ivm::VMError::DecodeError)?;
        if complete_boundary_bytes
            > iroha_data_model::smart_contract::entrypoint::MAX_ENTRYPOINT_BOUNDARY_BYTES
        {
            return Err(ivm::VMError::DecodeError);
        }
        Ok(Some(record))
    }

    fn affordable_nested_return_record_bytes(
        vm: &IVM,
        reserved_gas: u64,
        child_gas_consumed: u64,
        request_gas: u64,
    ) -> usize {
        let available_host_gas = if reserved_gas == 0 {
            vm.remaining_gas()
        } else {
            reserved_gas.saturating_sub(child_gas_consumed)
        };
        let response_gas = available_host_gas.saturating_sub(request_gas);
        let envelope_gas = ivm::gas::SYSCALL_GAS_PER_BYTE.saturating_mul(
            u64::try_from(
                iroha_data_model::smart_contract::entrypoint::ENTRYPOINT_RETURN_TLV_ENVELOPE_BYTES_V1,
            )
            .unwrap_or(u64::MAX),
        );
        let record_gas = response_gas.saturating_sub(envelope_gas);
        let per_byte = ivm::gas::SYSCALL_GAS_PER_BYTE.max(1);
        usize::try_from(record_gas / per_byte)
            .unwrap_or(usize::MAX)
            .min(iroha_data_model::smart_contract::entrypoint::MAX_ENTRYPOINT_RETURN_RECORD_BYTES)
    }

    fn resolve_bound_contract_dispatch_identity_by_address(
        &self,
        contract_address: &iroha_data_model::smart_contract::ContractAddress,
    ) -> Option<(
        crate::smartcontracts::code::BoundContractIdentity,
        AccountId,
        usize,
    )> {
        if let Some(state_ref) = self.query_state.get() {
            // A live query view is authoritative. Never fall back to a stale
            // construction-time snapshot when an instance has been removed.
            return state_ref.bound_contract_dispatch_identity_by_address(contract_address);
        }
        let record = self
            .bound_contract_records_by_subject
            .values()
            .find(|record| record.contract_address == *contract_address)?;
        Some((
            crate::smartcontracts::code::BoundContractIdentity {
                contract_address: record.contract_address.clone(),
                contract_alias: record.contract_alias.clone(),
                contract_alias_binding: record.contract_alias_binding.clone(),
                code_hash: record.code_hash,
            },
            record.contract_subject.clone(),
            record.code_bytes.len(),
        ))
    }

    fn prepare_nested_contract(
        &self,
        identity: &crate::smartcontracts::code::BoundContractIdentity,
    ) -> Result<Arc<ivm::PreparedContract>, ivm::VMError> {
        if let Some(prepared) = self.prepared_contract_cache.get(identity.code_hash) {
            return Ok(prepared);
        }
        if let Some(state_ref) = self.query_state.get() {
            return state_ref
                .prepare_contract_cache_miss(&self.prepared_contract_cache, identity.code_hash);
        }
        let record = self
            .bound_contract_records_by_subject
            .values()
            .find(|record| {
                record.contract_address == identity.contract_address
                    && record.code_hash == identity.code_hash
            })
            .ok_or(ivm::VMError::PermissionDenied)?;
        self.prepared_contract_cache
            .get_or_prepare(identity.code_hash, &record.code_bytes)
    }

    fn nested_contract_host_gas(
        request_bytes: usize,
        artifact_bytes: usize,
        return_bytes: usize,
    ) -> u64 {
        ivm::gas::syscall_byte_gas(ivm::gas::G_CALL_CONTRACT, request_bytes, return_bytes)
            .saturating_add(
                ivm::gas::CONSERVATIVE_SYSCALL_INPUT_MULTIPLIER
                    .saturating_mul(u64::try_from(artifact_bytes).unwrap_or(u64::MAX)),
            )
    }

    fn quantity_entrypoint_type() -> EntrypointValueTypeV1 {
        EntrypointValueTypeV1 {
            nodes: vec![EntrypointValueTypeNodeV1::Leaf(
                EntrypointValueKindV1::Quantity,
            )],
        }
    }

    fn quantity2_argument_schema() -> EntrypointArgumentSchemaV1 {
        EntrypointArgumentSchemaV1 {
            fields: vec![
                EntrypointArgumentFieldV1 {
                    name: "amount_in".to_owned(),
                    ty: Self::quantity_entrypoint_type(),
                },
                EntrypointArgumentFieldV1 {
                    name: "min_out".to_owned(),
                    ty: Self::quantity_entrypoint_type(),
                },
            ],
        }
    }

    fn rollback_typed_contract_call(
        &mut self,
        vm: &mut IVM,
        snapshot: NestedContractCallHostSnapshot,
        original_contract_pointer: u64,
        gas: u64,
        error: ivm::VMError,
    ) -> Result<u64, ivm::VMError> {
        // The typed syscall owns r10 until the exact return has been decoded.
        // Restore the caller-visible register before any fallible host cleanup
        // so no child output can survive even if rollback itself reports an
        // invariant violation.
        vm.set_register(10, original_contract_pointer);
        self.finish_nested_contract_call(snapshot, NestedContractCallOutcome::Rollback)
            .map_err(|rollback| ivm::VMError::metered(gas, rollback))?;
        Err(ivm::VMError::metered(gas, error))
    }

    fn decode_quantity_return_envelope(payload: &[u8]) -> Result<Vec<u8>, ivm::VMError> {
        let return_record =
            crate::smartcontracts::ivm::return_value::decode_entrypoint_return_record(
                &Self::quantity_entrypoint_type(),
                payload,
            )
            .map_err(|_| ivm::VMError::DecodeError)?;
        let [EntrypointValueAtomV1::Pointer(quantity_envelope)] = return_record.atoms.as_slice()
        else {
            return Err(ivm::VMError::DecodeError);
        };
        ivm::numeric_tlv::decode_quantity_bytes(quantity_envelope)?;
        Ok(quantity_envelope.clone())
    }

    /// Execute the first production compiler-owned nested-call profile.
    ///
    /// The syscall accepts only two canonical `Quantity` pointers and builds
    /// the exact declaration-ordered argument record itself. The callee's
    /// signed manifest then authenticates that record against the selected
    /// literal entrypoint, while the exact `Quantity` return schema is checked
    /// before the result is published to the caller.
    fn handle_call_contract_quantity2(&mut self, vm: &mut IVM) -> Result<u64, ivm::VMError> {
        let amount_in = Self::decode_quantity(vm, vm.register(12))?;
        let min_out = Self::decode_quantity(vm, vm.register(13))?;
        let amount_in_envelope = ivm::numeric_tlv::encode_quantity(&amount_in)?;
        let min_out_envelope = ivm::numeric_tlv::encode_quantity(&min_out)?;

        let schema = Self::quantity2_argument_schema();
        let schema_bytes = Self::encode_norito_payload(&schema)?;
        let record = EntrypointArgumentRecordV1 {
            schema_hash: entrypoint_argument_schema_hash_v1(&schema_bytes),
            atoms: vec![
                EntrypointValueAtomV1::Pointer(amount_in_envelope),
                EntrypointValueAtomV1::Pointer(min_out_envelope),
            ],
        };
        let record_bytes = Self::encode_norito_payload(&record)?;
        let record_pointer = Self::alloc_norito_bytes(vm, &record_bytes)?;
        vm.set_register(12, record_pointer);

        let original_contract_pointer = vm.register(10);
        let typed_call_snapshot = self.snapshot_nested_contract_call();
        let call_gas = match self.handle_call_contract(vm) {
            Ok(gas) => gas,
            Err(error) => {
                vm.set_register(10, original_contract_pointer);
                self.finish_nested_contract_call(
                    typed_call_snapshot,
                    NestedContractCallOutcome::Rollback,
                )?;
                return Err(error);
            }
        };
        let return_pointer = vm.register(10);
        if return_pointer == 0 {
            return self.rollback_typed_contract_call(
                vm,
                typed_call_snapshot,
                original_contract_pointer,
                call_gas,
                ivm::VMError::DecodeError,
            );
        }
        let return_payload =
            match Self::decode_pointer_tlv(vm, return_pointer, PointerType::NoritoBytes) {
                Ok(tlv) => tlv.payload.to_vec(),
                Err(error) => {
                    return self.rollback_typed_contract_call(
                        vm,
                        typed_call_snapshot,
                        original_contract_pointer,
                        call_gas,
                        error,
                    );
                }
            };
        let quantity_envelope = match Self::decode_quantity_return_envelope(&return_payload) {
            Ok(envelope) => envelope,
            Err(error) => {
                return self.rollback_typed_contract_call(
                    vm,
                    typed_call_snapshot,
                    original_contract_pointer,
                    call_gas,
                    error,
                );
            }
        };
        let quantity_pointer = match vm.alloc_host_tlv(&quantity_envelope) {
            Ok(pointer) => pointer,
            Err(error) => {
                return self.rollback_typed_contract_call(
                    vm,
                    typed_call_snapshot,
                    original_contract_pointer,
                    call_gas,
                    error,
                );
            }
        };
        self.finish_nested_contract_call(typed_call_snapshot, NestedContractCallOutcome::Commit)
            .map_err(|error| ivm::VMError::metered(call_gas, error))?;
        vm.set_register(10, quantity_pointer);
        Ok(call_gas)
    }

    fn handle_call_contract(&mut self, vm: &mut IVM) -> Result<u64, ivm::VMError> {
        if self.nested_contract_call_depth >= MAX_NESTED_CONTRACT_CALL_DEPTH {
            return Err(ivm::VMError::metered(
                ivm::gas::G_CALL_CONTRACT,
                ivm::VMError::PermissionDenied,
            ));
        }
        if self.current_contract_runtime_context.is_none()
            || self.current_entrypoint_authorization.is_none()
        {
            return Err(ivm::VMError::metered(
                ivm::gas::G_CALL_CONTRACT,
                ivm::VMError::PermissionDenied,
            ));
        }

        // Quote from typed envelope shapes and bounded declared lengths before copying, decoding,
        // querying, or allocating. Digest authentication remains in post-debit execution. All
        // three request registers are public-boundary inputs in ZK mode: even a private zero in
        // r12 must not select the no-argument call shape.
        vm.ensure_public_register(10)
            .map_err(|error| ivm::VMError::metered(ivm::gas::G_CALL_CONTRACT, error))?;
        let contract_bytes = quote_tlv_payload_len_at(vm, vm.register(10), PointerType::Blob)
            .map_err(|error| ivm::VMError::metered(ivm::gas::G_CALL_CONTRACT, error))?;
        let after_contract =
            ivm::gas::syscall_byte_gas(ivm::gas::G_CALL_CONTRACT, contract_bytes, 0);
        vm.ensure_public_register(11)
            .map_err(|error| ivm::VMError::metered(after_contract, error))?;
        let entrypoint_bytes = quote_tlv_payload_len_at(vm, vm.register(11), PointerType::Blob)
            .map_err(|error| ivm::VMError::metered(after_contract, error))?;
        let argument_pointer = vm.register(12);
        vm.ensure_public_register(12).map_err(|error| {
            ivm::VMError::metered(
                ivm::gas::syscall_byte_gas(
                    ivm::gas::G_CALL_CONTRACT,
                    contract_bytes.saturating_add(entrypoint_bytes),
                    0,
                ),
                error,
            )
        })?;
        let argument_bytes = if argument_pointer == 0 {
            0
        } else {
            let bytes = quote_tlv_payload_len_at(vm, argument_pointer, PointerType::NoritoBytes)
                .map_err(|error| {
                    ivm::VMError::metered(
                        ivm::gas::syscall_byte_gas(
                            ivm::gas::G_CALL_CONTRACT,
                            contract_bytes.saturating_add(entrypoint_bytes),
                            0,
                        ),
                        error,
                    )
                })?;
            if bytes
                > iroha_data_model::smart_contract::entrypoint::MAX_ENTRYPOINT_ARGUMENT_RECORD_BYTES
            {
                return Err(ivm::VMError::metered(
                    ivm::gas::syscall_byte_gas(
                        ivm::gas::G_CALL_CONTRACT,
                        contract_bytes.saturating_add(entrypoint_bytes),
                        0,
                    ),
                    ivm::VMError::DecodeError,
                ));
            }
            bytes
        };
        let request_bytes = contract_bytes
            .saturating_add(entrypoint_bytes)
            .saturating_add(argument_bytes);
        let request_gas = ivm::gas::syscall_byte_gas(ivm::gas::G_CALL_CONTRACT, request_bytes, 0);
        ivm::host::preflight_reserved_syscall_gas(vm, request_gas)?;
        if vm.remaining_gas() < request_gas {
            return Err(ivm::VMError::OutOfGas);
        }

        let caller_context = self
            .current_contract_runtime_context
            .clone()
            .ok_or_else(|| ivm::VMError::metered(request_gas, ivm::VMError::PermissionDenied))?;
        let contract_literal_blob = Self::decode_tlv_blob(vm, vm.register(10))
            .map_err(|error| ivm::VMError::metered(request_gas, error))?;
        let contract_literal = String::from_utf8(contract_literal_blob)
            .map_err(|_| ivm::VMError::metered(request_gas, ivm::VMError::DecodeError))?;
        let contract_address = contract_literal
            .parse::<iroha_data_model::smart_contract::ContractAddress>()
            .map_err(|_| ivm::VMError::metered(request_gas, ivm::VMError::PermissionDenied))?;
        let entrypoint_blob = Self::decode_tlv_blob(vm, vm.register(11))
            .map_err(|error| ivm::VMError::metered(request_gas, error))?;
        let entrypoint = String::from_utf8(entrypoint_blob)
            .map_err(|_| ivm::VMError::metered(request_gas, ivm::VMError::DecodeError))?;
        if entrypoint.trim().is_empty() {
            return Err(ivm::VMError::metered(
                request_gas,
                ivm::VMError::PermissionDenied,
            ));
        }
        let reserved_gas = vm.syscall_reserved_gas();
        let (identity, contract_subject, artifact_bytes) = self
            .resolve_bound_contract_dispatch_identity_by_address(&contract_address)
            .ok_or_else(|| ivm::VMError::metered(request_gas, ivm::VMError::PermissionDenied))?;
        let request_gas = Self::nested_contract_host_gas(request_bytes, artifact_bytes, 0);
        // Cache warmth is local process state and cannot affect consensus gas.
        // Charge the same content-sized preparation work before either a hit
        // or a miss can load/prepare the artifact or build a runtime template.
        ivm::host::preflight_reserved_syscall_gas(vm, request_gas)?;
        if vm.remaining_gas() < request_gas {
            return Err(ivm::VMError::OutOfGas);
        }
        // The dispatcher escrows this state-dependent syscall's entire budget.
        // Nested preparation and execution both spend from that same escrow.
        let child_gas_limit = if reserved_gas == 0 {
            vm.remaining_gas().saturating_sub(request_gas)
        } else {
            reserved_gas.saturating_sub(request_gas)
        };
        let prepared_contract = self
            .prepare_nested_contract(&identity)
            .map_err(|error| ivm::VMError::metered(request_gas, error))?;
        if prepared_contract.artifact().len() != artifact_bytes {
            return Err(ivm::VMError::metered(
                request_gas,
                ivm::VMError::InvalidMetadata,
            ));
        }
        let descriptor = prepared_contract
            .entrypoint_descriptor(&entrypoint)
            .ok_or_else(|| ivm::VMError::metered(request_gas, ivm::VMError::PermissionDenied))?;
        let permission =
            crate::executor::nested_contract_entrypoint_permission(descriptor, &entrypoint)
                .map_err(|error| ivm::VMError::metered(request_gas, map_validation_fail(&error)))?;
        let child_heap_limit = {
            let state_ref = self.query_state.get().ok_or_else(|| {
                ivm::VMError::metered(request_gas, ivm::VMError::PermissionDenied)
            })?;
            state_ref
                .ensure_contract_entrypoint_lifecycle(
                    &identity.contract_address,
                    identity.code_hash,
                    descriptor.kind,
                )
                .map_err(|error| ivm::VMError::metered(request_gas, map_validation_fail(&error)))?;
            if permission.is_some() {
                state_ref
                    .enforce_named_contract_entrypoint_permission(
                        &caller_context.contract_subject,
                        &identity.contract_address,
                        &entrypoint,
                        permission.as_deref(),
                    )
                    .map_err(|error| {
                        ivm::VMError::metered(request_gas, map_validation_fail(&error))
                    })?;
            }
            state_ref.smart_contract_heap_limit()
        };
        // The target identity, lifecycle state, and selected permission are authoritative before
        // the potentially attacker-sized argument record is copied or canonically decoded.
        let argument_record = if argument_pointer == 0 {
            None
        } else {
            let tlv = Self::decode_pointer_tlv(vm, argument_pointer, PointerType::NoritoBytes)
                .map_err(|error| ivm::VMError::metered(request_gas, error))?;
            Some(tlv.payload.to_vec())
        };
        let arguments = match (descriptor.argument_schema.as_ref(), argument_record) {
            (None, None) => None,
            (Some(_), Some(record)) => Some(
                iroha_data_model::transaction::executable::ContractArgumentRecord::try_new(record)
                    .map_err(|_| ivm::VMError::metered(request_gas, ivm::VMError::NoritoInvalid))?,
            ),
            (Some(_), None) | (None, Some(_)) => {
                return Err(ivm::VMError::metered(
                    request_gas,
                    ivm::VMError::DecodeError,
                ));
            }
        };
        let invocation = iroha_data_model::transaction::executable::ContractInvocation {
            contract_address: identity.contract_address.clone(),
            expected_code_hash: identity.code_hash,
            entrypoint,
            arguments,
        };
        let entrypoint_name = invocation.entrypoint.clone();
        let call_context =
            crate::executor::parse_prepared_nested_contract_invocation_execution_context(
                &invocation,
                prepared_contract.as_ref(),
                identity.contract_alias.clone(),
                contract_subject,
                child_gas_limit,
            )
            .map_err(|err| ivm::VMError::metered(request_gas, map_validation_fail(&err)))?;
        let callee_context = call_context
            .runtime_context()
            .ok_or_else(|| ivm::VMError::metered(request_gas, ivm::VMError::PermissionDenied))?;
        let callee_authorization = ContractEntrypointAuthorizationSnapshot::new(
            caller_context.contract_subject.clone(),
            entrypoint_name.clone(),
            permission,
            &identity,
        )
        .with_parent(self.current_entrypoint_authorization.clone());
        let entrypoint_is_view = matches!(
            descriptor.kind,
            iroha_data_model::smart_contract::manifest::EntryPointKind::View
        );
        let return_schema = prepared_contract
            .entrypoint_descriptor(&entrypoint_name)
            .and_then(|descriptor| descriptor.return_schema.clone());
        let mut child_vm = self
            .prepared_contract_cache
            .checkout_runtime(
                prepared_contract.as_ref(),
                child_gas_limit,
                child_heap_limit,
            )
            .map_err(|_| ivm::VMError::metered(request_gas, ivm::VMError::DecodeError))?;
        if let Some(entrypoint_pc) = call_context.entrypoint_pc() {
            let code_len = child_vm.memory.code_len();
            child_vm.set_register(1, code_len);
            child_vm
                .set_program_counter(entrypoint_pc)
                .map_err(|err| ivm::VMError::metered(request_gas, err))?;
        }
        child_vm.set_gas_limit(child_gas_limit);
        if let Some(argument_record) = call_context.prepared_argument_record() {
            argument_record
                .precharge_vm(&mut child_vm)
                .map_err(|error| ivm::VMError::metered(request_gas, error))?;
        }

        let mut snapshot = Some(self.snapshot_nested_contract_call());
        self.authority = caller_context.contract_subject.clone();
        self.execution_class = if entrypoint_is_view {
            HostExecutionClass::View
        } else {
            HostExecutionClass::Contract
        };
        self.current_contract_runtime_context = Some(callee_context);
        self.current_entrypoint_authorization = Some(callee_authorization);
        self.args = None;
        self.entrypoint_argument_record = call_context.prepared_argument_record().cloned();
        self.prepared_argument_record_pointer = None;
        self.fastpq_batch_entries = None;

        self.nested_contract_call_depth += 1;
        let run_result = child_vm.run_with_host(self);
        self.nested_contract_call_depth -= 1;
        let child_gas_consumed = child_gas_limit.saturating_sub(child_vm.remaining_gas());
        let actual_gas = |base: u64| {
            if reserved_gas == 0 {
                base
            } else {
                base.saturating_add(child_gas_consumed)
            }
        };
        if reserved_gas == 0 {
            vm.set_syscall_spendable_gas(child_vm.remaining_gas().saturating_add(request_gas));
        }
        match run_result {
            Ok(()) => {
                let max_return_record_bytes = Self::affordable_nested_return_record_bytes(
                    vm,
                    reserved_gas,
                    child_gas_consumed,
                    request_gas,
                );
                let encoded_return = match Self::encode_nested_contract_return(
                    &child_vm,
                    return_schema.as_ref(),
                    max_return_record_bytes,
                ) {
                    Ok(encoded_return) => encoded_return,
                    Err(err) => {
                        self.finish_nested_contract_call(
                            snapshot.take().ok_or(ivm::VMError::DecodeError)?,
                            NestedContractCallOutcome::Rollback,
                        )
                        .map_err(|error| ivm::VMError::metered(actual_gas(request_gas), error))?;
                        return Err(ivm::VMError::metered(actual_gas(request_gas), err));
                    }
                };
                match encoded_return {
                    Some(encoded_return) => {
                        let return_bytes = encoded_return.len();
                        let return_boundary_bytes = return_bytes.saturating_add(
                            iroha_data_model::smart_contract::entrypoint::ENTRYPOINT_RETURN_TLV_ENVELOPE_BYTES_V1,
                        );
                        let return_gas = Self::nested_contract_host_gas(
                            request_bytes,
                            artifact_bytes,
                            return_boundary_bytes,
                        );
                        let total_gas = actual_gas(return_gas);
                        if let Err(error) = ivm::host::preflight_reserved_syscall_gas(vm, total_gas)
                        {
                            self.finish_nested_contract_call(
                                snapshot.take().ok_or(ivm::VMError::DecodeError)?,
                                NestedContractCallOutcome::Rollback,
                            )
                            .map_err(|rollback_error| {
                                ivm::VMError::metered(total_gas, rollback_error)
                            })?;
                            return Err(error);
                        }
                        let ptr = match Self::alloc_norito_bytes(vm, &encoded_return) {
                            Ok(ptr) => ptr,
                            Err(err) => {
                                self.finish_nested_contract_call(
                                    snapshot.take().ok_or(ivm::VMError::DecodeError)?,
                                    NestedContractCallOutcome::Rollback,
                                )
                                .map_err(|rollback_error| {
                                    ivm::VMError::metered(total_gas, rollback_error)
                                })?;
                                return Err(ivm::VMError::metered(total_gas, err));
                            }
                        };
                        vm.set_register(10, ptr);
                        let outcome = if entrypoint_is_view {
                            NestedContractCallOutcome::RollbackViewPreservingReads
                        } else {
                            NestedContractCallOutcome::Commit
                        };
                        self.finish_nested_contract_call(
                            snapshot.take().ok_or(ivm::VMError::DecodeError)?,
                            outcome,
                        )
                        .map_err(|error| ivm::VMError::metered(total_gas, error))?;
                        Ok(total_gas)
                    }
                    None => {
                        let total_gas = actual_gas(request_gas);
                        if let Err(error) = ivm::host::preflight_reserved_syscall_gas(vm, total_gas)
                        {
                            self.finish_nested_contract_call(
                                snapshot.take().ok_or(ivm::VMError::DecodeError)?,
                                NestedContractCallOutcome::Rollback,
                            )
                            .map_err(|rollback_error| {
                                ivm::VMError::metered(total_gas, rollback_error)
                            })?;
                            return Err(error);
                        }
                        vm.set_register(10, 0);
                        let outcome = if entrypoint_is_view {
                            NestedContractCallOutcome::RollbackViewPreservingReads
                        } else {
                            NestedContractCallOutcome::Commit
                        };
                        self.finish_nested_contract_call(
                            snapshot.take().ok_or(ivm::VMError::DecodeError)?,
                            outcome,
                        )
                        .map_err(|error| ivm::VMError::metered(total_gas, error))?;
                        Ok(total_gas)
                    }
                }
            }
            Err(err) => {
                self.finish_nested_contract_call(
                    snapshot.take().ok_or(ivm::VMError::DecodeError)?,
                    NestedContractCallOutcome::Rollback,
                )
                .map_err(|error| ivm::VMError::metered(actual_gas(request_gas), error))?;
                Err(ivm::VMError::metered(actual_gas(request_gas), err))
            }
        }
    }

    const QUERY_GAS_BASE_SINGULAR: u64 = ivm::gas::LEDGER_QUERY_GAS_BASE_SINGULAR;
    const QUERY_GAS_BASE_ITERABLE: u64 = ivm::gas::LEDGER_QUERY_GAS_BASE_ITERABLE;
    const QUERY_GAS_PER_ITEM: u64 = ivm::gas::LEDGER_QUERY_GAS_PER_ITEM;
    const QUERY_GAS_SORT_MULTIPLIER: u64 = ivm::gas::LEDGER_QUERY_GAS_SORT_MULTIPLIER;
    const QUERY_GAS_PER_BYTE: u64 = ivm::gas::LEDGER_QUERY_GAS_PER_BYTE;
    const ACCOUNT_VIEW_WORDS: u64 = 2;
    const ASSET_VIEW_WORDS: u64 = 2;
    const ASSET_DEFINITION_VIEW_WORDS: u64 = 6;
    const DOMAIN_VIEW_WORDS: u64 = 3;
    const NFT_VIEW_WORDS: u64 = 3;

    fn query_sort_requested(request: &QueryRequest) -> bool {
        match request {
            QueryRequest::Start(start) => start.params.sorting.sort_by_metadata_key.is_some(),
            QueryRequest::Singular(_) | QueryRequest::Continue(_) => false,
        }
    }

    fn query_offset_items(request: &QueryRequest) -> u64 {
        match request {
            QueryRequest::Start(start) => start.params.pagination.offset_value(),
            QueryRequest::Singular(_) | QueryRequest::Continue(_) => 0,
        }
    }

    fn query_gas_cost(ctx: &QueryGasContext, processed_items: u64, processed_bytes: u64) -> u64 {
        ivm::gas::ledger_query_gas_v1(
            ctx.base,
            ctx.per_item,
            ctx.offset_items,
            processed_items,
            processed_bytes,
        )
    }

    #[allow(clippy::too_many_lines)]
    fn subscription_bill(&mut self) -> Result<u64, ivm::VMError> {
        struct BillingWindow {
            start_ms: u64,
            end_ms: u64,
        }

        let trigger_id = self
            .current_trigger_id
            .clone()
            .ok_or(ivm::VMError::NotImplemented {
                syscall: ivm::syscalls::SYSCALL_SUBSCRIPTION_BILL,
            })?;
        let context = {
            let Some(state_ref) = self.query_state.get() else {
                return Err(ivm::VMError::NotImplemented {
                    syscall: ivm::syscalls::SYSCALL_SUBSCRIPTION_BILL,
                });
            };
            state_ref.subscription_context_for_trigger(&trigger_id)?
        };

        let mut subscription_state = context.subscription_state.clone();
        if subscription_state.subscriber != context.nft_owner {
            return Err(ivm::VMError::NoritoInvalid);
        }
        let plan = context.plan.clone();
        if subscription_state.provider != plan.provider {
            return Err(ivm::VMError::NoritoInvalid);
        }
        subscription_state.billing_trigger_id = trigger_id.clone();

        #[cfg(feature = "telemetry")]
        let pricing_label = match &plan.pricing {
            SubscriptionPricing::Fixed(_) => "fixed",
            SubscriptionPricing::Usage(_) => "usage",
        };
        #[cfg(feature = "telemetry")]
        if let Some(telemetry) = self.telemetry.as_ref() {
            telemetry.record_subscription_billing_attempt(pricing_label);
        }

        if matches!(
            subscription_state.status,
            SubscriptionStatus::Paused
                | SubscriptionStatus::Canceled
                | SubscriptionStatus::Suspended
        ) {
            #[cfg(feature = "telemetry")]
            if let Some(telemetry) = self.telemetry.as_ref() {
                telemetry.record_subscription_billing_outcome(pricing_label, "skipped");
            }
            let instr =
                InstructionBox::from(UnregisterBox::from(Unregister::trigger(trigger_id.clone())));
            return Ok(self.queue_instruction(instr));
        }

        let charge_asset_def = context.charge_asset_def.clone();
        let billing = plan.billing;
        let scheduled_at_ms = subscription_state.next_charge_ms;
        let now_ms = self.current_block_time_ms.unwrap_or(scheduled_at_ms);
        let attempted_at_ms = now_ms.max(scheduled_at_ms);
        let bill_for = match billing.bill_for {
            SubscriptionBillFor::PreviousPeriod => calendar::BillingPeriod::Previous,
            SubscriptionBillFor::NextPeriod => calendar::BillingPeriod::Next,
        };

        let (charge_period, next_period, next_charge_ms) = match billing.cadence {
            SubscriptionCadence::MonthlyCalendar(cadence) => {
                let charge = calendar::monthly_billing_period(
                    scheduled_at_ms,
                    cadence.anchor_day,
                    cadence.anchor_time_ms,
                    bill_for,
                )
                .map_err(|_| ivm::VMError::NoritoInvalid)?;
                let next_charge = calendar::monthly_anchor_after(
                    scheduled_at_ms,
                    cadence.anchor_day,
                    cadence.anchor_time_ms,
                )
                .map_err(|_| ivm::VMError::NoritoInvalid)?;
                let next = calendar::monthly_billing_period(
                    scheduled_at_ms,
                    cadence.anchor_day,
                    cadence.anchor_time_ms,
                    calendar::BillingPeriod::Next,
                )
                .map_err(|_| ivm::VMError::NoritoInvalid)?;
                (
                    BillingWindow {
                        start_ms: charge.start_ms,
                        end_ms: charge.end_ms,
                    },
                    BillingWindow {
                        start_ms: next.start_ms,
                        end_ms: next.end_ms,
                    },
                    next_charge,
                )
            }
            SubscriptionCadence::FixedPeriod(cadence) => {
                if cadence.period_ms == 0 {
                    return Err(ivm::VMError::NoritoInvalid);
                }
                let (start, end) = match billing.bill_for {
                    SubscriptionBillFor::PreviousPeriod => (
                        scheduled_at_ms
                            .checked_sub(cadence.period_ms)
                            .ok_or(ivm::VMError::NoritoInvalid)?,
                        scheduled_at_ms,
                    ),
                    SubscriptionBillFor::NextPeriod => (
                        scheduled_at_ms,
                        scheduled_at_ms
                            .checked_add(cadence.period_ms)
                            .ok_or(ivm::VMError::NoritoInvalid)?,
                    ),
                };
                let next_charge = scheduled_at_ms
                    .checked_add(cadence.period_ms)
                    .ok_or(ivm::VMError::NoritoInvalid)?;
                (
                    BillingWindow {
                        start_ms: start,
                        end_ms: end,
                    },
                    BillingWindow {
                        start_ms: scheduled_at_ms,
                        end_ms: next_charge,
                    },
                    next_charge,
                )
            }
        };

        let mut gas = 0_u64;
        if subscription_state.cancel_at_period_end {
            let cancel_at_ms = subscription_state
                .cancel_at_ms
                .unwrap_or(subscription_state.current_period_end_ms);
            if charge_period.start_ms >= cancel_at_ms {
                subscription_state.status = SubscriptionStatus::Canceled;
                subscription_state.cancel_at_period_end = false;
                subscription_state.cancel_at_ms = None;
                #[cfg(feature = "telemetry")]
                if let Some(telemetry) = self.telemetry.as_ref() {
                    telemetry.record_subscription_billing_outcome(pricing_label, "skipped");
                }
                let subscription_key: Name = SUBSCRIPTION_METADATA_KEY
                    .parse()
                    .map_err(|_| ivm::VMError::NoritoInvalid)?;
                let subscription_json =
                    iroha_primitives::json::Json::new(subscription_state.clone());
                let isi = SetKeyValue::nft(
                    context.subscription_nft_id.clone(),
                    subscription_key,
                    subscription_json,
                );
                let instr = InstructionBox::from(SetKeyValueBox::from(isi));
                gas = gas.saturating_add(self.queue_instruction(instr));
                let unregister = InstructionBox::from(UnregisterBox::from(Unregister::trigger(
                    trigger_id.clone(),
                )));
                gas = gas.saturating_add(self.queue_instruction(unregister));
                return Ok(gas);
            }
        }

        let charge_spec = charge_asset_def.spec();
        let (amount, usage_key) = match &plan.pricing {
            SubscriptionPricing::Fixed(pricing) => {
                let fixed_amount = pricing.amount.clone();
                if charge_spec.check(fixed_amount.as_numeric()).is_err() {
                    return Err(ivm::VMError::NoritoInvalid);
                }
                (fixed_amount, None)
            }
            SubscriptionPricing::Usage(pricing) => {
                let usage = subscription_state
                    .usage_accumulated
                    .get(&pricing.unit_key)
                    .cloned()
                    .unwrap_or_else(Quantity::zero);
                let amount = usage
                    .try_mul_decimal(pricing.unit_price.as_numeric())
                    .map_err(|_| ivm::VMError::NoritoInvalid)?;
                if charge_spec.check(amount.as_numeric()).is_err() {
                    return Err(ivm::VMError::NoritoInvalid);
                }
                (amount, Some(pricing.unit_key.clone()))
            }
        };

        let can_pay = amount <= context.subscriber_balance;
        let invoice_status = if can_pay {
            SubscriptionInvoiceStatus::Paid
        } else {
            SubscriptionInvoiceStatus::Failed
        };
        let invoice = SubscriptionInvoice {
            subscription_nft_id: context.subscription_nft_id.clone(),
            period_start_ms: charge_period.start_ms,
            period_end_ms: charge_period.end_ms,
            attempted_at_ms,
            amount: amount.clone(),
            asset_definition: charge_asset_def.id.clone(),
            status: invoice_status,
            tx_hash: None,
        };
        if can_pay {
            if !amount.is_zero() {
                let asset_id = AssetId::of(
                    charge_asset_def.id.clone(),
                    subscription_state.subscriber.clone(),
                );
                let isi = Transfer::asset_quantity(asset_id, amount.clone(), plan.provider.clone());
                let instr = InstructionBox::from(TransferBox::from(isi));
                gas = gas.saturating_add(self.queue_instruction(instr));
            }
            subscription_state.failure_count = 0;
            subscription_state.status = SubscriptionStatus::Active;
            subscription_state.next_charge_ms = next_charge_ms;
            let (period_start, period_end) = match billing.bill_for {
                SubscriptionBillFor::PreviousPeriod => (next_period.start_ms, next_period.end_ms),
                SubscriptionBillFor::NextPeriod => (charge_period.start_ms, charge_period.end_ms),
            };
            subscription_state.current_period_start_ms = period_start;
            subscription_state.current_period_end_ms = period_end;
            if let Some(key) = usage_key {
                subscription_state.usage_accumulated.remove(&key);
            }
        } else {
            subscription_state.failure_count = subscription_state.failure_count.saturating_add(1);
            let grace_deadline = scheduled_at_ms.saturating_add(billing.grace_ms);
            let mut status = subscription_state.status;
            if subscription_state.failure_count >= billing.max_failures {
                status = SubscriptionStatus::Suspended;
            } else if attempted_at_ms >= grace_deadline {
                status = SubscriptionStatus::PastDue;
            }
            subscription_state.status = status;
            if status != SubscriptionStatus::Suspended {
                subscription_state.next_charge_ms =
                    attempted_at_ms.saturating_add(billing.retry_backoff_ms);
            }
        }

        if subscription_state.cancel_at_period_end {
            let cancel_at_ms = subscription_state
                .cancel_at_ms
                .unwrap_or(subscription_state.current_period_end_ms);
            if charge_period.end_ms >= cancel_at_ms {
                subscription_state.status = SubscriptionStatus::Canceled;
                subscription_state.cancel_at_period_end = false;
                subscription_state.cancel_at_ms = None;
            }
        }
        #[cfg(feature = "telemetry")]
        let outcome = if can_pay {
            "paid"
        } else if subscription_state.status == SubscriptionStatus::Suspended {
            "suspended"
        } else {
            "failed"
        };
        #[cfg(feature = "telemetry")]
        if let Some(telemetry) = self.telemetry.as_ref() {
            telemetry.record_subscription_billing_outcome(pricing_label, outcome);
        }

        let subscription_key: Name = SUBSCRIPTION_METADATA_KEY
            .parse()
            .map_err(|_| ivm::VMError::NoritoInvalid)?;
        let subscription_json = iroha_primitives::json::Json::new(subscription_state.clone());
        let isi = SetKeyValue::nft(
            context.subscription_nft_id.clone(),
            subscription_key,
            subscription_json,
        );
        let instr = InstructionBox::from(SetKeyValueBox::from(isi));
        gas = gas.saturating_add(self.queue_instruction(instr));

        let invoice_key: Name = SUBSCRIPTION_INVOICE_METADATA_KEY
            .parse()
            .map_err(|_| ivm::VMError::NoritoInvalid)?;
        let invoice_json = iroha_primitives::json::Json::new(invoice);
        let invoice_isi = SetKeyValue::nft(
            context.subscription_nft_id.clone(),
            invoice_key,
            invoice_json,
        );
        let invoice_instr = InstructionBox::from(SetKeyValueBox::from(invoice_isi));
        gas = gas.saturating_add(self.queue_instruction(invoice_instr));

        if matches!(
            subscription_state.status,
            SubscriptionStatus::Suspended | SubscriptionStatus::Canceled
        ) {
            let instr =
                InstructionBox::from(UnregisterBox::from(Unregister::trigger(trigger_id.clone())));
            gas = gas.saturating_add(self.queue_instruction(instr));
            return Ok(gas);
        }

        let schedule = Schedule {
            start_ms: subscription_state.next_charge_ms,
            period_ms: None,
        };
        let mut next_trigger_metadata = context.trigger_metadata.clone();
        for key in ["__registered_block_height", "__registered_at_ms"] {
            let key = key
                .parse::<Name>()
                .map_err(|_| ivm::VMError::NoritoInvalid)?;
            next_trigger_metadata.remove(&key);
        }
        let action = iroha_data_model::trigger::action::Action::new(
            context.executable.clone(),
            Repeats::Exactly(1),
            context.authority.clone(),
            TimeEventFilter(ExecutionTime::Schedule(schedule)),
        )
        .with_metadata(next_trigger_metadata);
        let trigger = Trigger::new(trigger_id.clone(), action);
        let unregister =
            InstructionBox::from(UnregisterBox::from(Unregister::trigger(trigger_id.clone())));
        gas = gas.saturating_add(self.queue_instruction(unregister));
        let register = InstructionBox::from(RegisterBox::from(Register::trigger(trigger)));
        gas = gas.saturating_add(self.queue_instruction(register));

        Ok(gas)
    }

    fn subscription_record_usage(&mut self) -> Result<u64, ivm::VMError> {
        let args = self.args.as_ref().ok_or(ivm::VMError::NoritoInvalid)?;
        let delta: SubscriptionUsageDelta = args
            .try_into_any_norito()
            .map_err(|_| ivm::VMError::NoritoInvalid)?;
        let (mut subscription_state, plan) = {
            let Some(state_ref) = self.query_state.get() else {
                return Err(ivm::VMError::NotImplemented {
                    syscall: ivm::syscalls::SYSCALL_SUBSCRIPTION_RECORD_USAGE,
                });
            };
            let subscription_state =
                state_ref.subscription_state_for_nft(&delta.subscription_nft_id)?;
            let plan = state_ref.subscription_plan(&subscription_state.plan_id)?;
            (subscription_state, plan)
        };

        if !matches!(
            subscription_state.status,
            SubscriptionStatus::Active | SubscriptionStatus::PastDue
        ) {
            return Err(ivm::VMError::PermissionDenied);
        }

        match &plan.pricing {
            SubscriptionPricing::Usage(pricing) => {
                if pricing.unit_key != delta.unit_key {
                    return Err(ivm::VMError::PermissionDenied);
                }
            }
            SubscriptionPricing::Fixed(_) => {
                return Err(ivm::VMError::PermissionDenied);
            }
        }

        let entry = subscription_state
            .usage_accumulated
            .entry(delta.unit_key.clone())
            .or_insert_with(Quantity::zero);
        let updated = entry
            .checked_add(&delta.delta)
            .map_err(|_| ivm::VMError::NoritoInvalid)?;
        *entry = updated;

        let subscription_key: Name = SUBSCRIPTION_METADATA_KEY
            .parse()
            .map_err(|_| ivm::VMError::NoritoInvalid)?;
        let subscription_json = iroha_primitives::json::Json::new(subscription_state);
        let isi = SetKeyValue::nft(
            delta.subscription_nft_id,
            subscription_key,
            subscription_json,
        );
        let instr = InstructionBox::from(SetKeyValueBox::from(isi));
        Ok(self.queue_instruction(instr))
    }

    fn subscription_context_for_trigger<S: StateReadOnly>(
        state: &S,
        trigger_id: &TriggerId,
    ) -> Result<SubscriptionContext, ivm::VMError> {
        let triggers = state.world().triggers();
        let action = triggers
            .time_triggers()
            .get(trigger_id)
            .cloned()
            .ok_or(ivm::VMError::NoritoInvalid)?;
        let action = triggers
            .get_original_action(action)
            .ok_or(ivm::VMError::NoritoInvalid)?;
        let trigger_metadata = action.metadata.clone();
        let trigger_ref_key: Name = SUBSCRIPTION_TRIGGER_REF_METADATA_KEY
            .parse()
            .map_err(|_| ivm::VMError::NoritoInvalid)?;
        let trigger_ref_json = trigger_metadata
            .get(&trigger_ref_key)
            .ok_or(ivm::VMError::NoritoInvalid)?;
        let trigger_ref: SubscriptionTriggerRef = trigger_ref_json
            .try_into_any_norito()
            .map_err(|_| ivm::VMError::NoritoInvalid)?;

        let subscription_nft_id = trigger_ref.subscription_nft_id;
        let (subscription_state, nft_owner) =
            Self::subscription_state_and_owner(state, &subscription_nft_id)?;
        let plan = Self::subscription_plan(state, &subscription_state.plan_id)?;
        let charge_asset_def = {
            let charge_asset_id = match &plan.pricing {
                SubscriptionPricing::Fixed(pricing) => &pricing.asset_definition,
                SubscriptionPricing::Usage(pricing) => &pricing.asset_definition,
            };
            state
                .world()
                .asset_definition(charge_asset_id)
                .map_err(|_| ivm::VMError::NoritoInvalid)?
        };

        let balance = {
            let asset_id = AssetId::of(
                charge_asset_def.id.clone(),
                subscription_state.subscriber.clone(),
            );
            state
                .world()
                .asset(&asset_id)
                .map_or_else(|_| Quantity::zero(), |entry| entry.value().as_ref().clone())
        };

        Ok(SubscriptionContext {
            executable: action.executable.clone(),
            authority: action.authority.clone(),
            trigger_metadata,
            subscription_nft_id,
            subscription_state,
            plan,
            charge_asset_def,
            subscriber_balance: balance,
            nft_owner,
        })
    }

    fn subscription_state_for_nft<S: StateReadOnly>(
        state: &S,
        nft_id: &NftId,
    ) -> Result<SubscriptionState, ivm::VMError> {
        let (state, _) = Self::subscription_state_and_owner(state, nft_id)?;
        Ok(state)
    }

    fn subscription_state_and_owner<S: StateReadOnly>(
        state: &S,
        nft_id: &NftId,
    ) -> Result<(SubscriptionState, AccountId), ivm::VMError> {
        let entry = state
            .world()
            .nft(nft_id)
            .map_err(|_| ivm::VMError::NoritoInvalid)?;
        let subscription_key: Name = SUBSCRIPTION_METADATA_KEY
            .parse()
            .map_err(|_| ivm::VMError::NoritoInvalid)?;
        let value = entry
            .value()
            .content
            .get(&subscription_key)
            .ok_or(ivm::VMError::NoritoInvalid)?;
        let subscription_state = value
            .try_into_any_norito::<SubscriptionState>()
            .map_err(|_| ivm::VMError::NoritoInvalid)?;
        let owner = entry.value().owned_by.clone();
        Ok((subscription_state, owner))
    }

    fn subscription_plan<S: StateReadOnly>(
        state: &S,
        plan_id: &AssetDefinitionId,
    ) -> Result<SubscriptionPlan, ivm::VMError> {
        let asset_def = state
            .world()
            .asset_definition(plan_id)
            .map_err(|_| ivm::VMError::NoritoInvalid)?;
        let plan_key: Name = SUBSCRIPTION_PLAN_METADATA_KEY
            .parse()
            .map_err(|_| ivm::VMError::NoritoInvalid)?;
        let value = asset_def
            .metadata()
            .get(&plan_key)
            .ok_or(ivm::VMError::NoritoInvalid)?;
        value
            .try_into_any_norito::<SubscriptionPlan>()
            .map_err(|_| ivm::VMError::NoritoInvalid)
    }

    fn parse_account_alias<S: StateReadOnly>(
        state: &S,
        alias_literal: &str,
    ) -> Result<AccountAlias, ivm::VMError> {
        AccountAlias::from_literal(alias_literal, &state.nexus().dataspace_catalog)
            .map_err(|_| ivm::VMError::NoritoInvalid)
    }

    fn parameter_by_name<S: StateReadOnly>(
        state: &S,
        name: &Name,
    ) -> Result<Parameter, ivm::VMError> {
        use iroha_data_model::parameter::{
            BlockParameter, CustomParameterId, SmartContractParameter, SumeragiParameter,
            TransactionParameter,
        };

        let params = state.world().parameters();
        if let Some(custom) = params
            .custom()
            .get(&CustomParameterId::new(name.clone()))
            .cloned()
        {
            return Ok(Parameter::Custom(custom));
        }

        let parameter = match name.as_ref() {
            "sumeragi.max_clock_drift_ms" => Parameter::Sumeragi(
                SumeragiParameter::MaxClockDriftMs(params.sumeragi().max_clock_drift_ms()),
            ),
            "block.max_transactions" => Parameter::Block(BlockParameter::MaxTransactions(
                params.block().max_transactions(),
            )),
            "transaction.max_signatures" => Parameter::Transaction(
                TransactionParameter::MaxSignatures(params.transaction().max_signatures()),
            ),
            "transaction.max_instructions" => Parameter::Transaction(
                TransactionParameter::MaxInstructions(params.transaction().max_instructions()),
            ),
            "transaction.ivm_bytecode_size" => Parameter::Transaction(
                TransactionParameter::IvmBytecodeSize(params.transaction().ivm_bytecode_size()),
            ),
            "transaction.max_tx_bytes" => Parameter::Transaction(TransactionParameter::MaxTxBytes(
                params.transaction().max_tx_bytes(),
            )),
            "transaction.max_decompressed_bytes" => {
                Parameter::Transaction(TransactionParameter::MaxDecompressedBytes(
                    params.transaction().max_decompressed_bytes(),
                ))
            }
            "transaction.max_metadata_depth" => Parameter::Transaction(
                TransactionParameter::MaxMetadataDepth(params.transaction().max_metadata_depth()),
            ),
            "transaction.max_time_to_live_ms" => Parameter::Transaction(
                TransactionParameter::MaxTimeToLiveMs(params.transaction().max_time_to_live_ms()),
            ),
            "transaction.require_height_ttl" => Parameter::Transaction(
                TransactionParameter::RequireHeightTtl(params.transaction().require_height_ttl()),
            ),
            "transaction.require_sequence" => Parameter::Transaction(
                TransactionParameter::RequireSequence(params.transaction().require_sequence()),
            ),
            "smart_contract.fuel" => Parameter::SmartContract(SmartContractParameter::Fuel(
                params.smart_contract().fuel(),
            )),
            "smart_contract.memory" => Parameter::SmartContract(SmartContractParameter::Memory(
                params.smart_contract().memory(),
            )),
            "smart_contract.execution_depth" => Parameter::SmartContract(
                SmartContractParameter::ExecutionDepth(params.smart_contract().execution_depth()),
            ),
            "smart_contract.max_output_items" => Parameter::SmartContract(
                SmartContractParameter::MaxOutputItems(params.smart_contract().max_output_items()),
            ),
            "smart_contract.max_output_bytes" => Parameter::SmartContract(
                SmartContractParameter::MaxOutputBytes(params.smart_contract().max_output_bytes()),
            ),
            "executor.fuel" => {
                Parameter::Executor(SmartContractParameter::Fuel(params.executor().fuel()))
            }
            "executor.memory" => {
                Parameter::Executor(SmartContractParameter::Memory(params.executor().memory()))
            }
            "executor.execution_depth" => Parameter::Executor(
                SmartContractParameter::ExecutionDepth(params.executor().execution_depth()),
            ),
            "executor.max_output_items" => Parameter::Executor(
                SmartContractParameter::MaxOutputItems(params.executor().max_output_items()),
            ),
            "executor.max_output_bytes" => Parameter::Executor(
                SmartContractParameter::MaxOutputBytes(params.executor().max_output_bytes()),
            ),
            _ => return Err(ivm::VMError::DecodeError),
        };
        Ok(parameter)
    }

    fn contract_instance_by_address<S: StateReadOnly>(
        state: &S,
        contract_address: &ContractAddress,
    ) -> Result<ContractInstance, ivm::VMError> {
        let code_hash = state
            .world()
            .contract_instances()
            .get(contract_address)
            .copied()
            .ok_or(ivm::VMError::DecodeError)?;
        let manifest = state
            .world()
            .contract_manifests()
            .get(&code_hash)
            .ok_or(ivm::VMError::DecodeError)?;
        if manifest.code_hash != Some(code_hash)
            || state.world().contract_code().get(&code_hash).is_none()
        {
            return Err(ivm::VMError::DecodeError);
        }
        let contract_alias = state
            .world()
            .contract_alias_bindings()
            .get(contract_address)
            .map(|binding| binding.alias.clone());
        if let Some(alias) = contract_alias.as_ref()
            && state.world().contract_aliases().get(alias) != Some(contract_address)
        {
            return Err(ivm::VMError::DecodeError);
        }
        if state
            .world()
            .contract_aliases()
            .iter()
            .any(|(alias, address)| {
                address == contract_address && Some(alias) != contract_alias.as_ref()
            })
        {
            return Err(ivm::VMError::DecodeError);
        }
        Ok(ContractInstance {
            contract_address: contract_address.clone(),
            contract_alias,
            code_hash,
        })
    }

    fn contract_instance_by_alias<S: StateReadOnly>(
        state: &S,
        alias: &ContractAlias,
    ) -> Result<ContractInstance, ivm::VMError> {
        let contract_address = state
            .world()
            .contract_aliases()
            .get(alias)
            .cloned()
            .ok_or(ivm::VMError::DecodeError)?;
        let mut instance = Self::contract_instance_by_address(state, &contract_address)?;
        if instance.contract_alias.is_none() {
            instance.contract_alias = Some(alias.clone());
        }
        Ok(instance)
    }

    fn norito_encoded_len_exact<T: NoritoSerialize>(value: &T) -> Option<u64> {
        let _canonical_flags =
            norito::core::DecodeFlagsGuard::enter(norito::core::default_encode_flags());
        let payload_len = NoritoSerialize::encoded_len_exact(value)?;
        let header_len = Header::SIZE;
        let align = norito::core::archived_payload_align::<T>();
        let padding = if align <= 1 {
            0
        } else {
            let rem = header_len % align;
            if rem == 0 { 0 } else { align - rem }
        };
        let total_len = header_len
            .saturating_add(padding)
            .saturating_add(payload_len);
        u64::try_from(total_len).ok()
    }

    fn query_execution_budget(
        ctx: &QueryGasContext,
        gas_remaining: u64,
    ) -> Result<QueryExecutionBudget, ivm::VMError> {
        let base_cost = ctx
            .base
            .saturating_add(ctx.per_item.saturating_mul(ctx.offset_items));
        if gas_remaining < base_cost {
            return Err(ivm::VMError::OutOfGas);
        }
        let remaining = gas_remaining.saturating_sub(base_cost);
        Ok(QueryExecutionBudget::from_weighted_limit(
            remaining,
            ctx.per_item,
            Self::QUERY_GAS_PER_BYTE,
        ))
    }

    fn encode_norito_payload<T: NoritoSerialize>(value: &T) -> Result<Vec<u8>, ivm::VMError> {
        encode_canonical_norito(value)
    }

    fn encode_amount_payload(value: &Quantity) -> Result<Vec<u8>, ivm::VMError> {
        QuantityValueV1::new(value.clone())
            .encode_frame()
            .map_err(|_| ivm::VMError::NoritoInvalid)
    }

    fn project_account(account: Account) -> AccountView {
        AccountView {
            id: account.id,
            metadata: Json::new(account.metadata),
        }
    }

    fn project_asset(asset: Asset) -> Result<AssetView, ivm::VMError> {
        Ok(AssetView {
            id: asset.id,
            amount: asset.value.into(),
        })
    }

    fn project_asset_definition(
        definition: AssetDefinition,
    ) -> Result<AssetDefinitionView, ivm::VMError> {
        Ok(AssetDefinitionView {
            id: definition.id,
            name: definition.name,
            description: definition.description,
            owned_by: definition.owned_by,
            total_quantity: definition.total_quantity.into(),
            metadata: Json::new(definition.metadata),
        })
    }

    fn project_domain(domain: Domain) -> DomainView {
        DomainView {
            id: domain.id,
            owned_by: domain.owned_by,
            metadata: Json::new(domain.metadata),
        }
    }

    fn project_nft(nft: Nft) -> NftView {
        NftView {
            id: nft.id,
            owned_by: nft.owned_by,
            content: Json::new(nft.content),
        }
    }

    fn prepare_typed_query_leaf<T: NoritoSerialize>(
        pointer_type: PointerType,
        value: &T,
    ) -> Result<PreparedCoreQueryWord, ivm::VMError> {
        let payload = Self::encode_norito_payload(value)?;
        Ok(PreparedCoreQueryWord::Tlv(Self::encode_tlv_payload(
            pointer_type,
            &payload,
        )?))
    }

    fn prepare_quantity_query_leaf(
        value: &QuantityV1,
    ) -> Result<PreparedCoreQueryWord, ivm::VMError> {
        let payload = QuantityValueV1::new(value.as_quantity().clone())
            .encode_frame()
            .map_err(|_| ivm::VMError::NoritoInvalid)?;
        Ok(PreparedCoreQueryWord::Tlv(Self::encode_tlv_payload(
            PointerType::Quantity,
            &payload,
        )?))
    }

    fn prepare_optional_int_query_leaf(
        value: Option<i64>,
    ) -> Result<PreparedCoreQueryWord, ivm::VMError> {
        let tlv = value
            .map(|value| {
                let frame = IntValueV1::try_new(BigInt::from(value))
                    .and_then(|value| value.encode_frame())
                    .map_err(|_| ivm::VMError::NoritoInvalid)?;
                Self::encode_tlv_payload(PointerType::Int, &frame)
            })
            .transpose()?;
        Ok(PreparedCoreQueryWord::OptionalTlv(tlv))
    }

    fn prepare_query_blob(value: &[u8]) -> Result<PreparedCoreQueryWord, ivm::VMError> {
        Ok(PreparedCoreQueryWord::Tlv(Self::encode_tlv_payload(
            PointerType::Blob,
            value,
        )?))
    }

    fn prepare_optional_query_blob(
        value: Option<String>,
    ) -> Result<PreparedCoreQueryWord, ivm::VMError> {
        let tlv = value
            .as_deref()
            .map(|value| Self::encode_tlv_payload(PointerType::Blob, value.as_bytes()))
            .transpose()?;
        Ok(PreparedCoreQueryWord::OptionalTlv(tlv))
    }

    fn prepare_account_view(view: AccountView) -> Result<Vec<PreparedCoreQueryWord>, ivm::VMError> {
        Ok(vec![
            Self::prepare_typed_query_leaf(PointerType::AccountId, &view.id)?,
            Self::prepare_typed_query_leaf(PointerType::Json, &view.metadata)?,
        ])
    }

    fn prepare_asset_view(view: AssetView) -> Result<Vec<PreparedCoreQueryWord>, ivm::VMError> {
        Ok(vec![
            Self::prepare_typed_query_leaf(PointerType::AssetId, &view.id)?,
            Self::prepare_quantity_query_leaf(&view.amount)?,
        ])
    }

    fn prepare_asset_definition_view(
        view: AssetDefinitionView,
    ) -> Result<Vec<PreparedCoreQueryWord>, ivm::VMError> {
        Ok(vec![
            Self::prepare_typed_query_leaf(PointerType::AssetDefinitionId, &view.id)?,
            Self::prepare_query_blob(view.name.as_bytes())?,
            Self::prepare_optional_query_blob(view.description)?,
            Self::prepare_typed_query_leaf(PointerType::AccountId, &view.owned_by)?,
            Self::prepare_quantity_query_leaf(&view.total_quantity)?,
            Self::prepare_typed_query_leaf(PointerType::Json, &view.metadata)?,
        ])
    }

    fn prepare_domain_view(view: DomainView) -> Result<Vec<PreparedCoreQueryWord>, ivm::VMError> {
        Ok(vec![
            Self::prepare_typed_query_leaf(PointerType::DomainId, &view.id)?,
            Self::prepare_typed_query_leaf(PointerType::AccountId, &view.owned_by)?,
            Self::prepare_typed_query_leaf(PointerType::Json, &view.metadata)?,
        ])
    }

    fn prepare_nft_view(view: NftView) -> Result<Vec<PreparedCoreQueryWord>, ivm::VMError> {
        Ok(vec![
            Self::prepare_typed_query_leaf(PointerType::NftId, &view.id)?,
            Self::prepare_typed_query_leaf(PointerType::AccountId, &view.owned_by)?,
            Self::prepare_typed_query_leaf(PointerType::Json, &view.content)?,
        ])
    }

    fn prepared_query_leaf_bytes(elements: &[Vec<PreparedCoreQueryWord>]) -> u64 {
        elements.iter().flatten().fold(0_u64, |total, word| {
            total.saturating_add(word.encoded_bytes())
        })
    }

    fn materialize_prepared_query_words(
        vm: &mut IVM,
        words: Vec<PreparedCoreQueryWord>,
    ) -> Result<Vec<u64>, ivm::VMError> {
        words.into_iter().map(|word| word.materialize(vm)).collect()
    }

    fn finish_and_materialize_core_query_option<T>(
        vm: &mut IVM,
        gas_remaining: u64,
        gas_ctx: &QueryGasContext,
        processed_items: u64,
        processed_bytes: u64,
        payload: &[u8],
        payload_words: u64,
        prepare: fn(T) -> Result<Vec<PreparedCoreQueryWord>, ivm::VMError>,
    ) -> Result<u64, ivm::VMError>
    where
        T: NoritoSerialize + for<'de> NoritoDeserialize<'de> + for<'de> DecodeFromSlice<'de>,
    {
        let decoded: Option<T> =
            decode_canonical_norito(payload).map_err(|_| ivm::VMError::DecodeError)?;
        let prepared = decoded.map(prepare).transpose()?;
        if prepared
            .as_ref()
            .is_some_and(|words| u64::try_from(words.len()).unwrap_or(u64::MAX) != payload_words)
        {
            return Err(ivm::VMError::DecodeError);
        }
        let leaf_tlv_bytes = prepared.as_ref().map_or(0, |words| {
            Self::prepared_query_leaf_bytes(std::slice::from_ref(words))
        });
        let encoded_bytes = u64::try_from(payload.len())
            .unwrap_or(u64::MAX)
            .saturating_add(leaf_tlv_bytes);
        let gas = Self::finish_core_query_encoded_bytes_gas(
            vm,
            gas_remaining,
            gas_ctx,
            processed_items,
            processed_bytes,
            encoded_bytes,
        )?;
        let layout =
            ivm::sum::SumLayoutV1::option(payload_words).map_err(|_| ivm::VMError::DecodeError)?;
        let handle = match prepared {
            Some(words) => {
                let words = Self::materialize_prepared_query_words(vm, words)?;
                ivm::sum::allocate_words(vm, layout, 1, &words)?
            }
            None => ivm::sum::allocate_words(vm, layout, 0, &[])?,
        };
        vm.set_register(10, handle);
        Ok(gas)
    }

    fn finish_and_materialize_core_query_page<T>(
        &mut self,
        vm: &mut IVM,
        gas_remaining: u64,
        gas_ctx: &QueryGasContext,
        processed_items: u64,
        processed_bytes: u64,
        payload: &[u8],
        element_words: u64,
        prepare: fn(T) -> Result<Vec<PreparedCoreQueryWord>, ivm::VMError>,
    ) -> Result<u64, ivm::VMError>
    where
        T: NoritoSerialize + for<'de> NoritoDeserialize<'de> + for<'de> DecodeFromSlice<'de>,
    {
        if let Some(metrics) = &mut self.core_query_page_metrics {
            metrics.projection_decodes = metrics.projection_decodes.saturating_add(1);
            metrics.projection_payload_bytes = u64::try_from(payload.len()).unwrap_or(u64::MAX);
        }
        let decoded: QueryPageV1<T> =
            decode_canonical_norito(payload).map_err(|_| ivm::VMError::DecodeError)?;
        let (items, next_offset) = decoded.into_parts();
        let elements = items
            .into_iter()
            .map(prepare)
            .collect::<Result<Vec<_>, _>>()?;
        let next_offset = Self::prepare_optional_int_query_leaf(next_offset)?;
        if elements
            .iter()
            .any(|words| u64::try_from(words.len()).unwrap_or(u64::MAX) != element_words)
        {
            return Err(ivm::VMError::DecodeError);
        }
        let leaf_tlv_bytes =
            Self::prepared_query_leaf_bytes(&elements).saturating_add(next_offset.encoded_bytes());
        let encoded_bytes = u64::try_from(payload.len())
            .unwrap_or(u64::MAX)
            .saturating_add(leaf_tlv_bytes);
        let gas = Self::finish_core_query_encoded_bytes_gas(
            vm,
            gas_remaining,
            gas_ctx,
            processed_items,
            processed_bytes,
            encoded_bytes,
        )?;
        if let Some(metrics) = &mut self.core_query_page_metrics {
            metrics.leaf_tlv_bytes = leaf_tlv_bytes;
        }
        let elements = elements
            .into_iter()
            .map(|words| Self::materialize_prepared_query_words(vm, words))
            .collect::<Result<Vec<_>, _>>()?;
        let list_layout =
            ivm::list::ListLayoutV1::try_new(QUERY_PAGE_CAPACITY_V1 as u64, element_words)
                .map_err(|_| ivm::VMError::DecodeError)?;
        let list_handle = ivm::list::allocate_words(vm, list_layout, &elements)?;
        let offset_handle = next_offset.materialize(vm)?;
        vm.set_register(10, list_handle);
        vm.set_register(11, offset_handle);
        Ok(gas)
    }

    fn core_query_page_request(
        tag: CoreQueryEntityTagV1,
        offset: u64,
        limit: u64,
    ) -> Result<QueryRequest, ivm::VMError> {
        let fetch_size = NonZeroU64::new(limit).ok_or(ivm::VMError::DecodeError)?;
        let window_size = NonZeroU64::new(limit.checked_add(1).ok_or(ivm::VMError::DecodeError)?)
            .ok_or(ivm::VMError::DecodeError)?;
        let params = QueryParams {
            pagination: Pagination::new(Some(window_size), offset),
            sorting: Sorting::default(),
            fetch_size: FetchSize::new(Some(fetch_size)),
        };

        macro_rules! request_for {
            ($item:ty, $query:expr) => {{
                let query_box = {
                    #[cfg(not(feature = "fast_dsl"))]
                    {
                        let query = QueryWithFilter::<$item>::new_with_query(
                            Box::new($query),
                            CompoundPredicate::PASS,
                            SelectorTuple::default(),
                        );
                        QueryBox::from(query)
                    }
                    #[cfg(feature = "fast_dsl")]
                    {
                        let query = QueryWithFilter::<$item>::new_with_query(
                            (),
                            CompoundPredicate::PASS,
                            SelectorTuple::default(),
                        );
                        QueryBox::from(query)
                    }
                };
                QueryRequest::Start({
                    #[cfg(feature = "fast_dsl")]
                    {
                        QueryWithParams::new(&query_box, params)
                    }
                    #[cfg(not(feature = "fast_dsl"))]
                    {
                        QueryWithParams::new(query_box, params)
                    }
                })
            }};
        }

        Ok(match tag {
            CoreQueryEntityTagV1::Account => request_for!(Account, FindAccounts),
            CoreQueryEntityTagV1::Asset => request_for!(Asset, FindAssets),
            CoreQueryEntityTagV1::AssetDefinition => {
                request_for!(AssetDefinition, FindAssetsDefinitions)
            }
            CoreQueryEntityTagV1::Domain => request_for!(Domain, FindDomains),
            CoreQueryEntityTagV1::Nft => request_for!(Nft, FindNfts),
        })
    }

    fn finish_core_query_encoded_bytes_gas(
        vm: &mut IVM,
        gas_remaining: u64,
        gas_ctx: &QueryGasContext,
        processed_items: u64,
        processed_bytes: u64,
        encoded_bytes: u64,
    ) -> Result<u64, ivm::VMError> {
        // `processed_bytes` covers source traversal and the generic query
        // response. `encoded_bytes` is the separate typed core-query projection
        // (including leaf TLVs), so adding them is intentional rather than
        // charging one serialization twice.
        let gas = Self::query_gas_cost(
            gas_ctx,
            processed_items,
            processed_bytes.saturating_add(encoded_bytes),
        );
        ivm::host::preflight_reserved_syscall_gas(vm, gas)?;
        if gas > gas_remaining {
            return Err(ivm::VMError::OutOfGas);
        }
        Ok(gas)
    }

    fn execute_optional_core_query<T>(
        &mut self,
        vm: &mut IVM,
        syscall: u32,
        request: QueryRequest,
        project: impl FnOnce(SingularQueryOutputBox) -> Result<T, ivm::VMError>,
        payload_words: u64,
        prepare: fn(T) -> Result<Vec<PreparedCoreQueryWord>, ivm::VMError>,
    ) -> Result<u64, ivm::VMError>
    where
        T: NoritoSerialize + for<'de> NoritoDeserialize<'de> + for<'de> DecodeFromSlice<'de>,
    {
        let gas_remaining = vm.remaining_gas();
        let gas_ctx = QueryGasContext::singular();
        let budget = Self::query_execution_budget(&gas_ctx, gas_remaining)?;
        if budget.max_items() == 0 {
            return Err(ivm::VMError::OutOfGas);
        }
        let Some(state_ref) = self.query_state.get() else {
            return Err(ivm::VMError::NotImplemented { syscall });
        };
        let (output, stats) =
            state_ref.execute_optional_singular_query(&self.authority, request, Some(budget))?;
        let projected = output.map(project).transpose()?;
        let payload = Self::encode_norito_payload(&projected)?;
        Self::finish_and_materialize_core_query_option(
            vm,
            gas_remaining,
            &gas_ctx,
            stats.processed_items(),
            stats.processed_bytes(),
            &payload,
            payload_words,
            prepare,
        )
    }

    fn execute_core_query_get(
        &mut self,
        vm: &mut IVM,
        syscall: u32,
        tag: CoreQueryEntityTagV1,
    ) -> Result<u64, ivm::VMError> {
        let id_pointer = vm.register(11);
        match tag {
            CoreQueryEntityTagV1::Account => {
                let id: AccountId = Self::decode_tlv_typed(vm, id_pointer, PointerType::AccountId)?;
                let request =
                    QueryRequest::Singular(SingularQueryBox::FindAccountById(FindAccountById {
                        id,
                    }));
                self.execute_optional_core_query(
                    vm,
                    syscall,
                    request,
                    |output| match output {
                        SingularQueryOutputBox::Account(account) => {
                            Ok(Self::project_account(account))
                        }
                        _ => Err(ivm::VMError::DecodeError),
                    },
                    Self::ACCOUNT_VIEW_WORDS,
                    Self::prepare_account_view,
                )
            }
            CoreQueryEntityTagV1::Asset => {
                let id: AssetId = Self::decode_tlv_typed(vm, id_pointer, PointerType::AssetId)?;
                let request =
                    QueryRequest::Singular(SingularQueryBox::FindAssetById(FindAssetById { id }));
                self.execute_optional_core_query(
                    vm,
                    syscall,
                    request,
                    |output| match output {
                        SingularQueryOutputBox::Asset(asset) => Self::project_asset(asset),
                        _ => Err(ivm::VMError::DecodeError),
                    },
                    Self::ASSET_VIEW_WORDS,
                    Self::prepare_asset_view,
                )
            }
            CoreQueryEntityTagV1::AssetDefinition => {
                let id: AssetDefinitionId =
                    Self::decode_tlv_typed(vm, id_pointer, PointerType::AssetDefinitionId)?;
                let request = QueryRequest::Singular(SingularQueryBox::FindAssetDefinitionById(
                    FindAssetDefinitionById { id },
                ));
                self.execute_optional_core_query(
                    vm,
                    syscall,
                    request,
                    |output| match output {
                        SingularQueryOutputBox::AssetDefinition(definition) => {
                            Self::project_asset_definition(definition)
                        }
                        _ => Err(ivm::VMError::DecodeError),
                    },
                    Self::ASSET_DEFINITION_VIEW_WORDS,
                    Self::prepare_asset_definition_view,
                )
            }
            CoreQueryEntityTagV1::Domain => {
                let id: DomainId = Self::decode_tlv_typed(vm, id_pointer, PointerType::DomainId)?;
                let request =
                    QueryRequest::Singular(SingularQueryBox::FindDomainById(FindDomainById { id }));
                self.execute_optional_core_query(
                    vm,
                    syscall,
                    request,
                    |output| match output {
                        SingularQueryOutputBox::Domain(domain) => Ok(Self::project_domain(domain)),
                        _ => Err(ivm::VMError::DecodeError),
                    },
                    Self::DOMAIN_VIEW_WORDS,
                    Self::prepare_domain_view,
                )
            }
            CoreQueryEntityTagV1::Nft => {
                let id: NftId = Self::decode_tlv_typed(vm, id_pointer, PointerType::NftId)?;
                let request =
                    QueryRequest::Singular(SingularQueryBox::FindNftById(FindNftById::new(id)));
                self.execute_optional_core_query(
                    vm,
                    syscall,
                    request,
                    |output| match output {
                        SingularQueryOutputBox::Nft(nft) => Ok(Self::project_nft(nft)),
                        _ => Err(ivm::VMError::DecodeError),
                    },
                    Self::NFT_VIEW_WORDS,
                    Self::prepare_nft_view,
                )
            }
        }
    }

    fn execute_core_query_page(
        &mut self,
        vm: &mut IVM,
        syscall: u32,
        tag: CoreQueryEntityTagV1,
        offset: i64,
        limit: u64,
    ) -> Result<u64, ivm::VMError> {
        if offset < 0 || !(1..=QUERY_PAGE_CAPACITY_V1 as u64).contains(&limit) {
            return Err(ivm::VMError::DecodeError);
        }
        let limit_i64 = i64::try_from(limit).map_err(|_| ivm::VMError::DecodeError)?;
        offset
            .checked_add(limit_i64)
            .ok_or(ivm::VMError::DecodeError)?;
        let offset_u64 = u64::try_from(offset).map_err(|_| ivm::VMError::DecodeError)?;
        let request = Self::core_query_page_request(tag, offset_u64, limit)?;
        let gas_remaining = vm.remaining_gas();
        let gas_ctx = QueryGasContext::from_request(&request);
        let budget = Self::query_execution_budget(&gas_ctx, gas_remaining)?;
        if budget.max_items() == 0 {
            return Err(ivm::VMError::OutOfGas);
        }
        let Some(state_ref) = self.query_state.get() else {
            return Err(ivm::VMError::NotImplemented { syscall });
        };
        if let Some(metrics) = &mut self.core_query_page_metrics {
            metrics.host_queries = metrics.host_queries.saturating_add(1);
        }
        let query_result =
            state_ref.execute_bounded_query_with_budget(&self.authority, request, Some(budget))?;
        let QueryResponse::Iterable(output) = query_result.response else {
            return Err(ivm::VMError::DecodeError);
        };
        let has_more = output.has_more;
        let mut columns = output.batch.into_columns();
        if columns.len() != 1 {
            return Err(ivm::VMError::DecodeError);
        }
        let batch = columns.pop().ok_or(ivm::VMError::DecodeError)?;
        match (tag, batch) {
            (CoreQueryEntityTagV1::Account, QueryOutputBatchBox::Account(accounts)) => {
                let items = accounts.into_iter().map(Self::project_account).collect();
                let page = QueryPageV1::from_window(offset, items, has_more)
                    .map_err(|_| ivm::VMError::DecodeError)?;
                let payload = Self::encode_norito_payload(&page)?;
                self.finish_and_materialize_core_query_page::<AccountView>(
                    vm,
                    gas_remaining,
                    &gas_ctx,
                    query_result.processed_items,
                    query_result.processed_bytes,
                    &payload,
                    Self::ACCOUNT_VIEW_WORDS,
                    Self::prepare_account_view,
                )
            }
            (CoreQueryEntityTagV1::Asset, QueryOutputBatchBox::Asset(assets)) => {
                let items = assets
                    .into_iter()
                    .map(Self::project_asset)
                    .collect::<Result<Vec<_>, _>>()?;
                let page = QueryPageV1::from_window(offset, items, has_more)
                    .map_err(|_| ivm::VMError::DecodeError)?;
                let payload = Self::encode_norito_payload(&page)?;
                self.finish_and_materialize_core_query_page::<AssetView>(
                    vm,
                    gas_remaining,
                    &gas_ctx,
                    query_result.processed_items,
                    query_result.processed_bytes,
                    &payload,
                    Self::ASSET_VIEW_WORDS,
                    Self::prepare_asset_view,
                )
            }
            (
                CoreQueryEntityTagV1::AssetDefinition,
                QueryOutputBatchBox::AssetDefinition(definitions),
            ) => {
                let items = definitions
                    .into_iter()
                    .map(Self::project_asset_definition)
                    .collect::<Result<Vec<_>, _>>()?;
                let page = QueryPageV1::from_window(offset, items, has_more)
                    .map_err(|_| ivm::VMError::DecodeError)?;
                let payload = Self::encode_norito_payload(&page)?;
                self.finish_and_materialize_core_query_page::<AssetDefinitionView>(
                    vm,
                    gas_remaining,
                    &gas_ctx,
                    query_result.processed_items,
                    query_result.processed_bytes,
                    &payload,
                    Self::ASSET_DEFINITION_VIEW_WORDS,
                    Self::prepare_asset_definition_view,
                )
            }
            (CoreQueryEntityTagV1::Domain, QueryOutputBatchBox::Domain(domains)) => {
                let items = domains.into_iter().map(Self::project_domain).collect();
                let page = QueryPageV1::from_window(offset, items, has_more)
                    .map_err(|_| ivm::VMError::DecodeError)?;
                let payload = Self::encode_norito_payload(&page)?;
                self.finish_and_materialize_core_query_page::<DomainView>(
                    vm,
                    gas_remaining,
                    &gas_ctx,
                    query_result.processed_items,
                    query_result.processed_bytes,
                    &payload,
                    Self::DOMAIN_VIEW_WORDS,
                    Self::prepare_domain_view,
                )
            }
            (CoreQueryEntityTagV1::Nft, QueryOutputBatchBox::Nft(nfts)) => {
                let items = nfts.into_iter().map(Self::project_nft).collect();
                let page = QueryPageV1::from_window(offset, items, has_more)
                    .map_err(|_| ivm::VMError::DecodeError)?;
                let payload = Self::encode_norito_payload(&page)?;
                self.finish_and_materialize_core_query_page::<NftView>(
                    vm,
                    gas_remaining,
                    &gas_ctx,
                    query_result.processed_items,
                    query_result.processed_bytes,
                    &payload,
                    Self::NFT_VIEW_WORDS,
                    Self::prepare_nft_view,
                )
            }
            _ => Err(ivm::VMError::DecodeError),
        }
    }

    fn execute_singular_query_payload(
        &mut self,
        vm: &mut IVM,
        syscall: u32,
        request: QueryRequest,
        payload_from_output: impl FnOnce(SingularQueryOutputBox) -> Result<Vec<u8>, ivm::VMError>,
    ) -> Result<u64, ivm::VMError> {
        self.execute_singular_query_payload_as(
            vm,
            syscall,
            PointerType::NoritoBytes,
            request,
            payload_from_output,
        )
    }

    fn execute_singular_query_payload_as(
        &mut self,
        vm: &mut IVM,
        syscall: u32,
        output_type: PointerType,
        request: QueryRequest,
        payload_from_output: impl FnOnce(SingularQueryOutputBox) -> Result<Vec<u8>, ivm::VMError>,
    ) -> Result<u64, ivm::VMError> {
        let gas_remaining = vm.remaining_gas();
        let gas_ctx = QueryGasContext::from_request(&request);
        let Some(state_ref) = self.query_state.get() else {
            return Err(ivm::VMError::NotImplemented { syscall });
        };
        let budget = Self::query_execution_budget(&gas_ctx, gas_remaining)?;
        if budget.max_items() == 0 {
            return Err(ivm::VMError::OutOfGas);
        }
        let query_result =
            state_ref.execute_query_with_budget(&self.authority, request, Some(budget))?;
        let output = match query_result.response {
            QueryResponse::Singular(output) => output,
            QueryResponse::Iterable(_) => return Err(ivm::VMError::DecodeError),
        };
        let payload = payload_from_output(output)?;
        let payload_len_u64 = u64::try_from(payload.len()).unwrap_or(u64::MAX);
        let gas = Self::query_gas_cost(
            &gas_ctx,
            query_result.processed_items,
            query_result.processed_bytes.saturating_add(payload_len_u64),
        );
        ivm::host::preflight_reserved_syscall_gas(vm, gas)?;
        if gas > gas_remaining {
            return Err(ivm::VMError::OutOfGas);
        }
        let ptr = Self::alloc_tlv_payload(vm, output_type, &payload)?;
        vm.set_register(10, ptr);
        Ok(gas)
    }

    fn finish_direct_singular_query_payload(
        vm: &mut IVM,
        gas_remaining: u64,
        payload: Vec<u8>,
    ) -> Result<u64, ivm::VMError> {
        let gas_ctx = QueryGasContext::singular();
        let payload_len_u64 = u64::try_from(payload.len()).unwrap_or(u64::MAX);
        let gas = Self::query_gas_cost(&gas_ctx, 1, payload_len_u64);
        ivm::host::preflight_reserved_syscall_gas(vm, gas)?;
        if gas > gas_remaining {
            return Err(ivm::VMError::OutOfGas);
        }
        let ptr = Self::alloc_norito_bytes(vm, &payload)?;
        vm.set_register(10, ptr);
        Ok(gas)
    }

    fn gas_for_zk_verify_payload(&self, payload: &[u8]) -> u64 {
        self.zk_gas_schedule.conservative_single_gas(payload.len())
    }

    fn preflight_zk_verify_payload(&self, vm: &IVM, payload: &[u8]) -> Result<u64, ivm::VMError> {
        if u64::try_from(payload.len()).unwrap_or(u64::MAX) > self.zk_gas_schedule.max_payload_bytes
        {
            return Err(ivm::VMError::NoritoInvalid);
        }
        let gas = self.gas_for_zk_verify_payload(payload);
        ivm::host::preflight_reserved_syscall_gas(vm, gas)?;
        Ok(gas)
    }

    fn decode_metered_zk_envelope(
        &self,
        vm: &IVM,
        payload: &[u8],
    ) -> Result<(Result<iroha_data_model::zk::OpenVerifyEnvelope, u64>, u64), ivm::VMError> {
        let conservative = self.preflight_zk_verify_payload(vm, payload)?;
        let envelope = match ivm::host::decode_canonical_zk_envelope(payload) {
            Ok(envelope) => envelope,
            Err(status) => return Ok((Err(status), conservative)),
        };
        let actual = self
            .zk_gas_schedule
            .actual_single_gas(payload.len(), envelope.public_inputs.len());
        ivm::host::preflight_reserved_syscall_gas(vm, actual)?;
        Ok((Ok(envelope), actual))
    }

    fn lifecycle_hook_is_running(&self) -> bool {
        self.current_contract_runtime_context
            .as_ref()
            .is_some_and(|context| {
                matches!(
                    context.entrypoint.as_str(),
                    "hajimari" | "始まり" | "kaizen" | "改善"
                )
            })
    }

    fn has_root_contract_execution_context(&self) -> bool {
        let (Some(context), Some(authorization)) = (
            self.current_contract_runtime_context.as_ref(),
            self.current_entrypoint_authorization.as_ref(),
        ) else {
            return false;
        };
        authorization.is_root()
            && context.contract_address == authorization.contract_address
            && context.contract_subject == context.contract_address.subject_id()
            && context.contract_alias == authorization.contract_alias
            && context.entrypoint == authorization.entrypoint
    }

    fn can_record_sccp_message(&self) -> bool {
        matches!(self.execution_class, HostExecutionClass::IvmProvedContract)
            && self.has_root_contract_execution_context()
    }

    fn ensure_instruction_queue_allowed(
        &self,
        instruction: &InstructionBox,
    ) -> Result<(), ivm::VMError> {
        crate::executor::ensure_lifecycle_hook_cannot_mutate_contract_binding(
            self.current_contract_runtime_context.as_ref(),
            instruction,
        )
        .map_err(|_| ivm::VMError::PermissionDenied)
    }

    fn decode_opaque_instruction(vm: &IVM) -> Result<InstructionBox, ivm::VMError> {
        let pointer = vm.register(10);
        let tlv = Self::decode_pointer_tlv(vm, pointer, PointerType::NoritoBytes)?;
        decode_canonical_norito(tlv.payload).map_err(|_| ivm::VMError::NoritoInvalid)
    }

    /// Return the authority recorded on ledger effects emitted by the active frame.
    ///
    /// A contract or proved-contract frame must always retain
    /// `current_contract_runtime_context`; falling back to the transaction authority
    /// inside such a frame would silently re-author contract effects. Generic/view
    /// setup therefore clears the frame and its execution class together, while every
    /// admitted contract binder installs both together.
    fn effect_authority(&self) -> AccountId {
        self.current_contract_runtime_context.as_ref().map_or_else(
            || self.authority.clone(),
            |context| context.contract_subject.clone(),
        )
    }

    fn queue_instruction(&mut self, instr: InstructionBox) -> u64 {
        let gas = crate::gas::meter_instruction(&instr);
        let queued = QueuedInstruction {
            instruction: instr,
            authority: self.effect_authority(),
            contract_runtime_context: self.current_contract_runtime_context.clone(),
            entrypoint_authorization: self.current_entrypoint_authorization.clone(),
        };
        if self.try_reserve_serialized_output(&queued.instruction, 1) {
            self.queued.push(queued);
        }
        gas
    }

    fn queue_instruction_after_preflight(
        &mut self,
        vm: &IVM,
        instruction: InstructionBox,
    ) -> Result<u64, ivm::VMError> {
        self.ensure_instruction_queue_allowed(&instruction)?;
        let gas = crate::gas::meter_instruction(&instruction);
        ivm::host::preflight_reserved_syscall_gas(vm, gas)?;
        let queued_gas = self.queue_instruction(instruction);
        debug_assert_eq!(queued_gas, gas);
        Ok(gas)
    }

    fn stage_queued_syscall(
        &mut self,
        vm: &IVM,
        action: impl FnOnce(&mut Self) -> Result<u64, ivm::VMError>,
    ) -> Result<u64, ivm::VMError> {
        let prior = std::mem::take(&mut self.queued);
        let outcome = action(self);
        let staged = std::mem::replace(&mut self.queued, prior);
        let gas = outcome?;
        ivm::host::preflight_reserved_syscall_gas(vm, gas)?;
        self.queued.extend(staged);
        Ok(gas)
    }

    fn asset_definition_name_for_syscall(id: &AssetDefinitionId) -> String {
        id.try_name()
            .map(ToString::to_string)
            .unwrap_or_else(|| id.canonical_address())
    }

    #[cfg(test)]
    fn queue_instructions<I>(&mut self, instrs: I) -> u64
    where
        I: IntoIterator<Item = InstructionBox>,
    {
        let mut gas = 0_u64;
        for instr in instrs {
            gas = gas.saturating_add(self.queue_instruction(instr));
        }
        gas
    }

    fn enqueue_fastpq_batch(&mut self, entries: Vec<TransferAssetBatchEntry>) {
        // Entries are accounted incrementally by `push_fastpq_batch_entry` so
        // a long unfinished batch cannot grow without bound.
        self.queued.push(QueuedInstruction {
            instruction: InstructionBox::from(TransferAssetBatch::new(entries)),
            authority: self.effect_authority(),
            contract_runtime_context: self.current_contract_runtime_context.clone(),
            entrypoint_authorization: self.current_entrypoint_authorization.clone(),
        });
    }

    fn flush_pending_fastpq_batch(&mut self) {
        if let Some(entries) = self.fastpq_batch_entries.take() {
            if entries.is_empty() {
                return;
            }
            self.enqueue_fastpq_batch(entries);
        }
    }

    fn begin_fastpq_batch(&mut self) -> Result<u64, ivm::VMError> {
        if self.fastpq_batch_entries.is_some() {
            return Err(ivm::VMError::metered(
                ivm::gas::G_FASTPQ_BATCH,
                ivm::VMError::PermissionDenied,
            ));
        }
        self.fastpq_batch_entries = Some(Vec::new());
        Ok(ivm::gas::G_FASTPQ_BATCH)
    }

    fn decode_transfer_v1_args(
        vm: &IVM,
    ) -> Result<(AccountId, AccountId, AssetDefinitionId, Quantity), ivm::VMError> {
        let from_ptr = vm.register(10);
        let to_ptr = vm.register(11);
        let asset_def_ptr = vm.register(12);
        let amount_ptr = vm.register(13);
        let from: AccountId = Self::decode_tlv_typed(vm, from_ptr, PointerType::AccountId)?;
        let to: AccountId = Self::decode_tlv_typed(vm, to_ptr, PointerType::AccountId)?;
        let asset_def: AssetDefinitionId =
            Self::decode_tlv_typed(vm, asset_def_ptr, PointerType::AssetDefinitionId)?;
        let amount = Self::decode_quantity(vm, amount_ptr)?;
        Ok((from, to, asset_def, amount))
    }

    fn push_fastpq_batch_entry(&mut self, vm: &mut IVM) -> Result<u64, ivm::VMError> {
        if self.fastpq_batch_entries.is_none() {
            return Err(ivm::VMError::PermissionDenied);
        }
        let (from, to, asset_def, amount) = Self::decode_transfer_v1_args(vm)?;
        let asset_id = AssetId::of(asset_def.clone(), from.clone());
        let isi = Transfer::asset_quantity(asset_id, amount.clone(), to.clone());
        let instruction = InstructionBox::from(TransferBox::from(isi));
        let gas = crate::gas::meter_instruction(&instruction);
        if self.try_reserve_serialized_output(&instruction, 1) {
            self.fastpq_batch_entries
                .as_mut()
                .expect("batch checked above")
                .push(TransferAssetBatchEntry::new(from, to, asset_def, amount));
        }
        Ok(gas)
    }

    fn queue_legacy_transfer_v1(&mut self, vm: &mut IVM) -> Result<u64, ivm::VMError> {
        let (from, to, asset_def, amount) = Self::decode_transfer_v1_args(vm)?;
        let source_scope = {
            let state_ref = self
                .query_state
                .get()
                .ok_or(ivm::VMError::PermissionDenied)?;
            state_ref.legacy_transfer_v1_source_scope(&asset_def)?
        };
        let asset_id = AssetId::with_scope(asset_def, from, source_scope);
        let isi = Transfer::asset_quantity(asset_id, amount, to);
        Ok(self.queue_instruction(InstructionBox::from(TransferBox::from(isi))))
    }

    fn finish_fastpq_batch(&mut self) -> Result<u64, ivm::VMError> {
        let Some(entries) = self.fastpq_batch_entries.take() else {
            return Err(ivm::VMError::metered(
                ivm::gas::G_FASTPQ_BATCH,
                ivm::VMError::PermissionDenied,
            ));
        };
        if entries.is_empty() {
            return Err(ivm::VMError::metered(
                ivm::gas::G_FASTPQ_BATCH,
                ivm::VMError::DecodeError,
            ));
        }
        self.enqueue_fastpq_batch(entries);
        Ok(ivm::gas::G_FASTPQ_BATCH)
    }

    fn apply_fastpq_batch_from_tlv(&mut self, vm: &mut IVM) -> Result<u64, ivm::VMError> {
        if self.fastpq_batch_entries.is_some() {
            return Err(ivm::VMError::PermissionDenied);
        }
        let tlv = Self::expect_tlv(vm, vm.register(10), PointerType::NoritoBytes)?;
        let batch: TransferAssetBatch =
            decode_canonical_norito(tlv.payload).map_err(|_| ivm::VMError::DecodeError)?;
        if batch.entries().is_empty() {
            return Err(ivm::VMError::DecodeError);
        }
        let instr = InstructionBox::from(batch);
        Ok(self.queue_instruction(instr))
    }

    fn handle_axt_begin(&mut self, vm: &mut IVM) -> Result<u64, ivm::VMError> {
        self.clear_axt_reject();
        let ptr = vm.register(10);
        let descriptor_tlv = Self::expect_tlv(vm, ptr, PointerType::AxtDescriptor)?;
        let gas = Self::axt_gas(descriptor_tlv.payload.len());
        let descriptor: axt::AxtDescriptor = Self::decode_header(descriptor_tlv.payload)?;
        if let Err(err) = axt::validate_descriptor(&descriptor) {
            self.record_axt_reject_detail(
                AxtRejectReason::Descriptor,
                None,
                None,
                format!("descriptor failed validation: {err}"),
                None,
                None,
            );
            return Err(ivm::VMError::PermissionDenied);
        }
        let binding = axt::compute_binding(&descriptor).map_err(|_| {
            self.record_axt_reject_detail(
                AxtRejectReason::Descriptor,
                None,
                None,
                "descriptor binding computation failed",
                None,
                None,
            );
            ivm::VMError::NoritoInvalid
        })?;
        let policy_slot = self
            .axt_policy_snapshot
            .as_ref()
            .and_then(Self::policy_current_slot);
        self.reset_axt_proof_cache_for_slot(policy_slot);
        if !self.try_reserve_output(
            1,
            descriptor_tlv
                .payload
                .len()
                .saturating_mul(3)
                .saturating_add(256),
        ) {
            return Err(ivm::VMError::PermissionDenied);
        }
        self.axt_state = Some(Arc::new(axt::HostAxtState::new(descriptor, binding)));
        Ok(gas)
    }

    fn handle_axt_touch(&mut self, vm: &mut IVM) -> Result<u64, ivm::VMError> {
        self.clear_axt_reject();
        if self.axt_state.is_none() {
            self.record_axt_reject_detail(
                AxtRejectReason::Descriptor,
                None,
                None,
                "AXT_TOUCH invoked before AXT_BEGIN",
                None,
                None,
            );
            return Err(ivm::VMError::PermissionDenied);
        }
        let ds_ptr = vm.register(10);
        let ds_tlv = Self::expect_tlv(vm, ds_ptr, PointerType::DataSpaceId)?;
        let mut gas_len = ds_tlv.payload.len();
        let dsid: DataSpaceId = Self::decode_header(ds_tlv.payload)?;
        let manifest_ptr = vm.register(11);
        let manifest = if manifest_ptr == 0 {
            TouchManifest {
                read: Vec::new(),
                write: Vec::new(),
            }
        } else {
            let manifest_tlv = Self::expect_tlv(vm, manifest_ptr, PointerType::NoritoBytes)?;
            gas_len = gas_len.saturating_add(manifest_tlv.payload.len());
            Self::decode_header(manifest_tlv.payload)?
        };
        axt::validate_touch_manifest(&manifest)?;
        let gas = Self::axt_gas(gas_len);
        ivm::host::preflight_reserved_syscall_gas(vm, gas)?;
        if let Err(err) = self.axt_policy.allow_touch(dsid, &manifest) {
            let lane = self.policy_entry_for(dsid).map(|policy| policy.target_lane);
            self.record_axt_reject_detail(
                AxtRejectReason::PolicyDenied,
                Some(dsid),
                lane,
                "touch manifest denied by policy",
                None,
                None,
            );
            return Err(err);
        }
        if !self.try_reserve_output(1, gas_len.saturating_mul(2).saturating_add(128)) {
            return Err(ivm::VMError::PermissionDenied);
        }
        let record_result = {
            let state = Arc::make_mut(self.axt_state.as_mut().expect("axt_state checked above"));
            state.record_touch(dsid, manifest)
        };
        if let Err(err) = record_result {
            let lane = self.policy_entry_for(dsid).map(|policy| policy.target_lane);
            self.record_axt_reject_detail(
                AxtRejectReason::Descriptor,
                Some(dsid),
                lane,
                "touch manifest rejected by descriptor",
                None,
                None,
            );
            return Err(err);
        }
        Ok(gas)
    }

    fn handle_axt_verify_ds_proof(&mut self, vm: &mut IVM) -> Result<u64, ivm::VMError> {
        self.clear_axt_reject();
        if self.axt_state.is_none() {
            self.record_axt_reject_detail(
                AxtRejectReason::Descriptor,
                None,
                None,
                "AXT_VERIFY_DS_PROOF invoked before AXT_BEGIN",
                None,
                None,
            );
            return Err(ivm::VMError::PermissionDenied);
        }
        let ds_ptr = vm.register(10);
        let dsid: DataSpaceId = Self::decode_tlv_typed(vm, ds_ptr, PointerType::DataSpaceId)?;
        let expected = {
            let state_view = self.axt_state.as_ref().expect("axt_state checked above");
            state_view.expected_dsids().contains(&dsid)
        };
        if !expected {
            self.record_axt_reject_detail(
                AxtRejectReason::Descriptor,
                Some(dsid),
                None,
                "proof references undeclared dataspace",
                None,
                None,
            );
            return Err(ivm::VMError::PermissionDenied);
        }
        let policy = self.policy_entry_for(dsid).ok_or_else(|| {
            self.record_axt_reject_detail(
                AxtRejectReason::MissingPolicy,
                Some(dsid),
                None,
                "no policy entry for dataspace",
                None,
                None,
            );
            ivm::VMError::PermissionDenied
        })?;
        self.reset_axt_proof_cache_for_slot(Some(policy.current_slot));
        let proof_ptr = vm.register(11);
        if proof_ptr == 0 {
            let gas = Self::axt_verify_gas(0);
            ivm::host::preflight_reserved_syscall_gas(vm, gas)?;
            let state = Arc::make_mut(self.axt_state.as_mut().expect("axt_state checked above"));
            state.record_proof(dsid, None, Some(policy.current_slot))?;
            if let Some(entry) = Arc::make_mut(&mut self.axt_proof_cache).remove(&dsid) {
                self.clear_axt_proof_cache_state(dsid, &entry);
            }
            self.note_axt_proof_cache_event(AXT_PROOF_CACHE_CLEARED);
            return Ok(gas);
        }
        let proof_tlv = Self::expect_tlv(vm, proof_ptr, PointerType::ProofBlob)?;
        let gas = Self::axt_verify_gas(proof_tlv.payload.len());
        ivm::host::preflight_reserved_syscall_gas(vm, gas)?;
        let proof: ProofBlob = decode_canonical_norito(proof_tlv.payload).map_err(|_err| {
            self.record_axt_reject_detail(
                AxtRejectReason::Proof,
                Some(dsid),
                Some(policy.target_lane),
                "proof payload failed to decode",
                None,
                None,
            );
            ivm::VMError::NoritoInvalid
        })?;
        axt::validate_proof_blob(&proof)?;
        self.validate_axt_proof(dsid, &proof, policy)?;
        Ok(gas)
    }

    #[allow(clippy::too_many_lines)]
    fn enforce_axt_policy(&mut self, usage: &axt::HandleUsage) -> Result<(), ivm::VMError> {
        let dsid = usage.intent.asset_dsid;
        let model_usage = AxtHandleFragment::try_from(usage)?;
        let key = AxtHandleReplayKey::from_handle(&model_usage.handle);
        let mut policy_bounds: Option<(u64, u64)> = None;
        let mut policy_lane: Option<LaneId> = None;
        let mut record_slot: u64 = 0;
        if let Some(snapshot) = &self.axt_policy_snapshot {
            let binding = snapshot.entries.iter().find(|entry| entry.dsid == dsid);
            let Some(binding) = binding else {
                self.record_axt_reject_detail(
                    AxtRejectReason::MissingPolicy,
                    Some(dsid),
                    Some(usage.handle.target_lane),
                    "no policy entry for dataspace",
                    None,
                    None,
                );
                return Err(ivm::VMError::PermissionDenied);
            };
            let policy = &binding.policy;
            policy_bounds = Some((policy.min_handle_era, policy.min_sub_nonce));
            policy_lane = Some(policy.target_lane);
            record_slot = policy.current_slot;
            let policy_root_zeroed = policy.manifest_root.iter().all(|byte| *byte == 0);
            let handle_root_zeroed = usage
                .handle
                .manifest_view_root
                .iter()
                .all(|byte| *byte == 0);

            let mut rejection: Option<(AxtRejectReason, String, Option<u64>, Option<u64>)> = None;
            if policy_root_zeroed || handle_root_zeroed {
                rejection = Some((
                    AxtRejectReason::Manifest,
                    "policy or handle manifest root is zeroed".to_owned(),
                    Some(policy.min_handle_era),
                    Some(policy.min_sub_nonce),
                ));
            } else if policy.target_lane != usage.handle.target_lane {
                rejection = Some((
                    AxtRejectReason::Lane,
                    format!(
                        "handle lane {} does not match policy lane {}",
                        usage.handle.target_lane.as_u32(),
                        policy.target_lane.as_u32()
                    ),
                    Some(policy.min_handle_era),
                    Some(policy.min_sub_nonce),
                ));
            } else if policy.manifest_root.as_slice() != usage.handle.manifest_view_root.as_slice()
            {
                rejection = Some((
                    AxtRejectReason::Manifest,
                    format!(
                        "handle manifest root {} does not match policy {}",
                        hex::encode(&usage.handle.manifest_view_root),
                        hex::encode(policy.manifest_root)
                    ),
                    Some(policy.min_handle_era),
                    Some(policy.min_sub_nonce),
                ));
            } else if usage.handle.handle_era < policy.min_handle_era {
                rejection = Some((
                    AxtRejectReason::HandleEra,
                    format!(
                        "handle era {} below policy minimum {}",
                        usage.handle.handle_era, policy.min_handle_era
                    ),
                    Some(policy.min_handle_era),
                    Some(policy.min_sub_nonce),
                ));
            } else if usage.handle.sub_nonce < policy.min_sub_nonce {
                rejection = Some((
                    AxtRejectReason::SubNonce,
                    format!(
                        "handle sub-nonce {} below policy minimum {}",
                        usage.handle.sub_nonce, policy.min_sub_nonce
                    ),
                    Some(policy.min_handle_era),
                    Some(policy.min_sub_nonce),
                ));
            } else {
                let requested_skew_ms = usage
                    .handle
                    .max_clock_skew_ms
                    .map_or(self.axt_timing.max_clock_skew_ms, u64::from);
                if requested_skew_ms > self.axt_timing.max_clock_skew_ms {
                    rejection = Some((
                        AxtRejectReason::Expiry,
                        format!(
                            "handle requested max_clock_skew_ms={} exceeding configured bound {}",
                            requested_skew_ms, self.axt_timing.max_clock_skew_ms
                        ),
                        Some(policy.min_handle_era),
                        Some(policy.min_sub_nonce),
                    ));
                } else {
                    let expiry_slot = self.axt_expiry_slot_with_skew(
                        usage.handle.expiry_slot,
                        usage.handle.max_clock_skew_ms,
                    );
                    if policy.current_slot > 0 && policy.current_slot > expiry_slot {
                        rejection = Some((
                            AxtRejectReason::Expiry,
                            format!(
                                "handle expired for current policy slot={} (expiry_slot={expiry_slot})",
                                policy.current_slot
                            ),
                            Some(policy.min_handle_era),
                            Some(policy.min_sub_nonce),
                        ));
                    }
                }
            }

            if let Some((reason, detail, next_handle_era, next_sub_nonce)) = rejection {
                self.record_axt_reject_detail(
                    reason,
                    Some(dsid),
                    Some(policy.target_lane),
                    detail,
                    next_handle_era,
                    next_sub_nonce,
                );
                return Err(ivm::VMError::PermissionDenied);
            }
        }

        if record_slot == 0 {
            record_slot = self
                .axt_policy_snapshot
                .as_ref()
                .and_then(Self::policy_current_slot)
                .unwrap_or(0);
        }
        let retention_slots = self.axt_timing.replay_retention_slots.get();
        self.prune_axt_replay_ledger(record_slot);
        if let Some(entry) = self.axt_replay_ledger.get(&key)
            && !entry.is_expired(record_slot, retention_slots)
        {
            let (next_handle_era, next_sub_nonce) =
                policy_bounds.map_or((None, None), |(era, sub)| (Some(era), Some(sub)));
            let lane = policy_lane.or(Some(usage.handle.target_lane));
            self.record_axt_reject_detail(
                AxtRejectReason::ReplayCache,
                Some(dsid),
                lane,
                format!(
                    "handle replay detected (used_slot={}, retain_until_slot={})",
                    entry.used_slot, entry.retain_until_slot
                ),
                next_handle_era,
                next_sub_nonce,
            );
            return Err(ivm::VMError::PermissionDenied);
        }

        let result = self.axt_policy.allow_handle(usage);
        if result.is_err() {
            let (next_handle_era, next_sub_nonce) =
                policy_bounds.map_or((None, None), |(era, sub)| (Some(era), Some(sub)));
            let lane = policy_lane.or(Some(usage.handle.target_lane));
            self.record_axt_reject_detail(
                AxtRejectReason::PolicyDenied,
                Some(dsid),
                lane,
                "policy hook denied handle usage",
                next_handle_era,
                next_sub_nonce,
            );
        }
        if result.is_ok() {
            let retain_until_slot = self.replay_retain_until_slot(&usage.handle, record_slot);
            Arc::make_mut(&mut self.axt_replay_ledger).insert(
                key,
                AxtReplayRecord {
                    dataspace: dsid,
                    used_slot: record_slot,
                    retain_until_slot,
                },
            );
        }
        result
    }

    #[allow(clippy::too_many_lines)]
    fn handle_axt_use_asset_handle(&mut self, vm: &mut IVM) -> Result<u64, ivm::VMError> {
        self.clear_axt_reject();
        if self.axt_state.is_none() {
            self.record_axt_reject(
                AxtRejectReason::Descriptor,
                None,
                None,
                "AXT_USE_ASSET_HANDLE invoked before AXT_BEGIN",
            );
            return Err(ivm::VMError::PermissionDenied);
        }
        let handle_ptr = vm.register(10);
        let handle_tlv = Self::expect_tlv(vm, handle_ptr, PointerType::AssetHandle)?;
        let mut gas_len = handle_tlv.payload.len();
        let handle: AssetHandle = Self::decode_header(handle_tlv.payload)?;
        let binding = handle.binding_array().ok_or_else(|| {
            self.record_axt_reject(
                AxtRejectReason::Descriptor,
                None,
                Some(handle.target_lane),
                "handle binding is not 32 bytes",
            );
            ivm::VMError::NoritoInvalid
        })?;
        if handle.manifest_view_root.len() != 32 {
            self.record_axt_reject(
                AxtRejectReason::Manifest,
                None,
                Some(handle.target_lane),
                "handle manifest root must be 32 bytes",
            );
            return Err(ivm::VMError::PermissionDenied);
        }
        let intent_ptr = vm.register(11);
        let intent_tlv = Self::expect_tlv(vm, intent_ptr, PointerType::NoritoBytes)?;
        gas_len = gas_len.saturating_add(intent_tlv.payload.len());
        let intent: RemoteSpendIntent = Self::decode_header(intent_tlv.payload)?;
        let (state_binding, dsid_expected, has_touch) = {
            let state_ref = self.axt_state.as_ref().expect("axt_state checked above");
            (
                state_ref.binding(),
                state_ref.expected_dsids().contains(&intent.asset_dsid),
                state_ref.has_touch(&intent.asset_dsid),
            )
        };
        if binding != state_binding {
            self.record_axt_reject(
                AxtRejectReason::Descriptor,
                None,
                Some(handle.target_lane),
                "handle binding does not match descriptor",
            );
            return Err(ivm::VMError::PermissionDenied);
        }

        if !dsid_expected {
            self.record_axt_reject(
                AxtRejectReason::Descriptor,
                Some(intent.asset_dsid),
                Some(handle.target_lane),
                "intent references undeclared dataspace",
            );
            return Err(ivm::VMError::PermissionDenied);
        }
        if !has_touch {
            self.record_axt_reject(
                AxtRejectReason::Descriptor,
                Some(intent.asset_dsid),
                Some(handle.target_lane),
                "missing AXT_TOUCH for dataspace",
            );
            return Err(ivm::VMError::PermissionDenied);
        }

        if handle.handle_era == 0 {
            self.record_axt_reject(
                AxtRejectReason::HandleEra,
                Some(intent.asset_dsid),
                Some(handle.target_lane),
                "handle era is zero",
            );
            return Err(ivm::VMError::PermissionDenied);
        }
        if handle.sub_nonce == 0 {
            self.record_axt_reject(
                AxtRejectReason::SubNonce,
                Some(intent.asset_dsid),
                Some(handle.target_lane),
                "handle sub-nonce is zero",
            );
            return Err(ivm::VMError::PermissionDenied);
        }
        if handle.expiry_slot == 0 {
            self.record_axt_reject(
                AxtRejectReason::Expiry,
                Some(intent.asset_dsid),
                Some(handle.target_lane),
                "handle expiry slot is zero",
            );
            return Err(ivm::VMError::PermissionDenied);
        }
        if handle.scope.is_empty() {
            self.record_axt_reject(
                AxtRejectReason::PolicyDenied,
                Some(intent.asset_dsid),
                Some(handle.target_lane),
                "handle scope is empty",
            );
            return Err(ivm::VMError::PermissionDenied);
        }
        if handle.scope.iter().all(|scope| scope != &intent.op.kind) {
            self.record_axt_reject(
                AxtRejectReason::PolicyDenied,
                Some(intent.asset_dsid),
                Some(handle.target_lane),
                "handle scope does not permit intent kind",
            );
            return Err(ivm::VMError::PermissionDenied);
        }
        if handle.subject.account != intent.op.from {
            self.record_axt_reject(
                AxtRejectReason::PolicyDenied,
                Some(intent.asset_dsid),
                Some(handle.target_lane),
                "handle subject does not match intent sender",
            );
            return Err(ivm::VMError::PermissionDenied);
        }
        if handle.group_binding.composability_group_id.is_empty() {
            self.record_axt_reject(
                AxtRejectReason::PolicyDenied,
                Some(intent.asset_dsid),
                Some(handle.target_lane),
                "handle composability group id is empty",
            );
            return Err(ivm::VMError::PermissionDenied);
        }

        let proof_ptr = vm.register(12);
        let proof = if proof_ptr == 0 {
            None
        } else {
            let proof_tlv = Self::expect_tlv(vm, proof_ptr, PointerType::ProofBlob)?;
            gas_len = gas_len.saturating_add(proof_tlv.payload.len());
            let blob: ProofBlob = Self::decode_header(proof_tlv.payload).inspect_err(|_| {
                self.record_axt_reject(
                    AxtRejectReason::Proof,
                    Some(intent.asset_dsid),
                    Some(handle.target_lane),
                    "proof payload failed to decode",
                );
            })?;
            axt::validate_proof_blob(&blob)?;
            Some(blob)
        };
        let gas = Self::axt_gas(gas_len);
        ivm::host::preflight_reserved_syscall_gas(vm, gas)?;
        let resolved_amount =
            axt::resolve_handle_amount(&intent, proof.as_ref()).map_err(|err| {
                let (reason, detail) = match err {
                    axt::HandleAmountResolutionError::MissingAmount => (
                        AxtRejectReason::Budget,
                        "intent amount is hidden and proof has no committed amount",
                    ),
                    axt::HandleAmountResolutionError::InvalidProofEnvelope => (
                        AxtRejectReason::Proof,
                        "proof payload is not a canonical AXT proof envelope",
                    ),
                    axt::HandleAmountResolutionError::Mismatch => (
                        AxtRejectReason::Budget,
                        "intent amount does not match proof committed amount",
                    ),
                    axt::HandleAmountResolutionError::ZeroAmount => {
                        (AxtRejectReason::Budget, "handle amount must be non-zero")
                    }
                    axt::HandleAmountResolutionError::InvalidProofScalar => (
                        AxtRejectReason::Proof,
                        "proof committed amount is not a canonical V1 u128 scalar",
                    ),
                    axt::HandleAmountResolutionError::CommitmentMismatch => (
                        AxtRejectReason::Proof,
                        "proof amount commitment does not bind its canonical statement",
                    ),
                };
                self.record_axt_reject(
                    reason,
                    Some(intent.asset_dsid),
                    Some(handle.target_lane),
                    detail,
                );
                err.to_vm_error()
            })?;
        let amount = resolved_amount.amount;

        if &amount > &handle.budget.remaining {
            self.record_axt_reject(
                AxtRejectReason::Budget,
                Some(intent.asset_dsid),
                Some(handle.target_lane),
                format!(
                    "handle budget exceeded (requested={}, remaining={})",
                    amount, handle.budget.remaining
                ),
            );
            return Err(ivm::VMError::PermissionDenied);
        }
        if let Some(per_use) = handle.budget.per_use.as_ref()
            && &amount > per_use
        {
            self.record_axt_reject(
                AxtRejectReason::Budget,
                Some(intent.asset_dsid),
                Some(handle.target_lane),
                format!("per-use budget exceeded (requested={amount}, per_use={per_use})"),
            );
            return Err(ivm::VMError::PermissionDenied);
        }
        if let Some(blob) = proof.as_ref() {
            let policy = self.policy_entry_for(intent.asset_dsid).ok_or_else(|| {
                self.record_axt_reject(
                    AxtRejectReason::MissingPolicy,
                    Some(intent.asset_dsid),
                    Some(handle.target_lane),
                    "no policy entry for dataspace",
                );
                ivm::VMError::PermissionDenied
            })?;
            self.validate_axt_proof(intent.asset_dsid, blob, policy)?;
        }

        if let Err(error) = axt::validate_asset_handle(&handle) {
            self.record_axt_reject(
                AxtRejectReason::PolicyDenied,
                Some(intent.asset_dsid),
                Some(handle.target_lane),
                "handle fields are not canonical or usable",
            );
            return Err(error);
        }
        if let Err(error) = axt::validate_remote_spend_intent(&intent) {
            self.record_axt_reject(
                AxtRejectReason::PolicyDenied,
                Some(intent.asset_dsid),
                Some(handle.target_lane),
                "remote spend intent fields are not canonical or usable",
            );
            return Err(error);
        }
        let usage = axt::HandleUsage {
            handle,
            intent,
            proof,
            amount,
            amount_commitment: resolved_amount.amount_commitment,
        };
        self.enforce_axt_policy(&usage)?;
        let output_count_before = self.instruction_queue_count;
        let output_bytes_before = self.instruction_queue_encoded_bytes;
        let output_violation_before = self.instruction_queue_violation;
        if !self.try_reserve_output(1, gas_len.saturating_mul(2).saturating_add(256)) {
            return Err(ivm::VMError::PermissionDenied);
        }
        let usage_for_logging = usage.clone();
        let record_result = {
            let state = Arc::make_mut(self.axt_state.as_mut().expect("axt_state checked above"));
            state.record_handle(usage)
        };
        if let Err(err) = record_result {
            self.instruction_queue_count = output_count_before;
            self.instruction_queue_encoded_bytes = output_bytes_before;
            self.instruction_queue_violation = output_violation_before;
            self.record_axt_reject(
                AxtRejectReason::Budget,
                Some(usage_for_logging.intent.asset_dsid),
                Some(usage_for_logging.handle.target_lane),
                format!("handle recording failed: {err:?}"),
            );
            return Err(err);
        }
        Ok(gas)
    }

    fn handle_axt_commit(&mut self, vm: &IVM) -> Result<u64, ivm::VMError> {
        let Some(state) = self.axt_state.as_ref() else {
            self.clear_axt_reject();
            self.record_axt_reject(
                AxtRejectReason::Descriptor,
                None,
                None,
                "AXT_COMMIT invoked before AXT_BEGIN",
            );
            return Err(ivm::VMError::PermissionDenied);
        };
        let gas = Self::axt_commit_gas(state);
        ivm::host::preflight_reserved_syscall_gas(vm, gas)?;
        self.clear_axt_reject();
        let state = self
            .axt_state
            .take()
            .expect("axt_state checked before gas preflight");
        if let Some(analysis) = &self.amx_analysis {
            if let Some(ds_count) = NonZeroUsize::new(state.expected_dsids().len()) {
                if let Err(err) = analysis::enforce_amx_budget(analysis, ds_count, &self.amx_limits)
                {
                    let dataspace = state
                        .expected_dsids()
                        .first()
                        .copied()
                        .unwrap_or(DataSpaceId::UNIVERSAL);
                    let (elapsed_ns, budget_ns) = match err {
                        analysis::AmxBudgetError::PerDataspaceBudgetExceeded {
                            estimated_ns,
                            limit_ns,
                        }
                        | analysis::AmxBudgetError::GroupBudgetExceeded {
                            estimated_ns,
                            limit_ns,
                        } => (estimated_ns, limit_ns),
                    };
                    self.amx_budget_violation = Some(AmxBudgetViolation {
                        dataspace,
                        stage: AmxStage::Prepare,
                        elapsed_ms: nanoseconds_to_millis(elapsed_ns),
                        budget_ms: nanoseconds_to_millis(budget_ns),
                    });
                    #[cfg(feature = "telemetry")]
                    if let Some(telemetry) = self.telemetry.as_ref() {
                        let lane = state
                            .handles()
                            .first()
                            .map_or_else(|| LaneId::new(0), |h| h.handle.target_lane);
                        telemetry.inc_amx_abort(lane, "budget");
                    }
                    let dataspace = state
                        .expected_dsids()
                        .iter()
                        .copied()
                        .next()
                        .unwrap_or(DataSpaceId::UNIVERSAL);
                    let (elapsed_ms_ceil, budget_ms_ceil) = match err {
                        analysis::AmxBudgetError::PerDataspaceBudgetExceeded {
                            estimated_ns,
                            limit_ns,
                        }
                        | analysis::AmxBudgetError::GroupBudgetExceeded {
                            estimated_ns,
                            limit_ns,
                        } => {
                            let ms = |ns: u64| ns.saturating_add(999_999) / 1_000_000;
                            (ms(estimated_ns), ms(limit_ns))
                        }
                    };
                    self.axt_state = Some(state);
                    return Err(ivm::VMError::AmxBudgetExceeded {
                        dataspace,
                        stage: iroha_data_model::errors::AmxStage::Commit,
                        elapsed_ms: elapsed_ms_ceil,
                        budget_ms: budget_ms_ceil,
                    });
                }
            }
        }
        match state.validate_commit() {
            Ok(()) => {
                // The individual AXT components were admitted before retention.
                // Convert the COW state into the owned terminal artifact without
                // reserving the same contents a second time.
                let state = Arc::try_unwrap(state).unwrap_or_else(|state| (*state).clone());
                self.completed_axt.push(state);
                Ok(gas)
            }
            Err(err) => {
                self.axt_state = Some(state);
                Err(err)
            }
        }
    }

    fn materialize_axt_record(
        state: &axt::HostAxtState,
        lane: LaneId,
        commit_height: u64,
    ) -> AxtEnvelopeRecord {
        let descriptor = ModelAxtDescriptor {
            dsids: state.descriptor().dsids.clone(),
            touches: state
                .descriptor()
                .touches
                .iter()
                .map(|touch| ModelAxtTouchSpec {
                    dsid: touch.dsid,
                    read: touch.read.clone(),
                    write: touch.write.clone(),
                })
                .collect(),
        };
        let binding = AxtBinding::new(state.binding());

        let mut touches: Vec<AxtTouchFragment> = state
            .touches()
            .iter()
            .map(|(dsid, manifest)| AxtTouchFragment {
                dsid: *dsid,
                manifest: ModelTouchManifest {
                    read: manifest.read.clone(),
                    write: manifest.write.clone(),
                },
            })
            .collect();
        touches.sort_by_key(|fragment| fragment.dsid);

        let mut proofs: Vec<AxtProofFragment> = state
            .proofs()
            .iter()
            .map(|(dsid, proof)| AxtProofFragment {
                dsid: *dsid,
                proof: ModelProofBlob {
                    payload: proof.payload.clone(),
                    expiry_slot: proof.expiry_slot,
                },
            })
            .collect();
        proofs.sort_by_key(|fragment| fragment.dsid);

        let mut handles: Vec<AxtHandleFragment> = state.handle_fragments().to_vec();
        handles.sort_by_key(|fragment| {
            (
                fragment.handle.axt_binding.as_bytes().to_owned(),
                fragment.handle.handle_era,
                fragment.handle.sub_nonce,
                fragment.intent.asset_dsid,
                fragment.amount.clone(),
            )
        });

        AxtEnvelopeRecord {
            binding,
            lane,
            descriptor,
            touches,
            proofs,
            handles,
            commit_height,
        }
    }

    fn flush_durable_state(
        &mut self,
        tx: &mut StateTransaction<'_, '_>,
    ) -> Result<(), ValidationFail> {
        if self.durable_state_overlay.is_empty() {
            return Ok(());
        }
        for (path, value) in &self.durable_state_overlay {
            if let Some(authorization) = self
                .durable_state_authorizations
                .get(path)
                .and_then(Option::as_ref)
            {
                authorization.validate(&tx.world)?;
            }
            if let Some(stored) = value {
                tx.world
                    .smart_contract_state
                    .insert(path.clone(), stored.clone());
                self.durable_state_base.insert(path.clone(), stored.clone());
            } else {
                tx.world.smart_contract_state.remove(path.clone());
                self.durable_state_base.remove(path);
            }
        }
        self.durable_state_overlay.clear();
        self.durable_state_authorizations.clear();
        Ok(())
    }

    fn flush_completed_axt(&mut self, tx: &mut StateTransaction<'_, '_>) {
        self.amx_budget_violation = None;
        if self.completed_axt.is_empty() {
            return;
        }
        let lane = tx.current_lane_id.unwrap_or_else(|| LaneId::new(0));
        let commit_height = tx.block_height();

        // Materialize and persist each completed envelope into the block-level accumulator.
        let envelopes: Vec<_> = self
            .completed_axt
            .drain(..)
            .map(|state| Self::materialize_axt_record(&state, lane, commit_height))
            .collect();
        for envelope in envelopes {
            tx.record_axt_envelope(envelope);
        }
    }

    /// Execute a closure with a mutable reference to the [`CoreHost`] attached to `vm`.
    ///
    /// Used in tests to access the host state without juggling raw pointers.
    pub fn with_host<R>(vm: &mut IVM, f: impl FnOnce(&mut Self) -> R) -> R
    where
        Self: 'static,
    {
        let host_any = vm.host_mut_any().expect("CoreHost not attached to VM");
        let host = host_any
            .downcast_mut::<Self>()
            .expect("host type mismatch: expected CoreHostImpl variant");
        f(host)
    }
}

impl<QRef> CoreHostImpl<QueryStateSlot<QRef>>
where
    QRef: Copy + QueryStateExecute,
{
    /// Attach a read-only state view for query execution during this VM run.
    pub fn set_query_state<'block, S>(&mut self, state: &'block S)
    where
        S: QueryStateSource<Ref<'block> = QRef>,
    {
        self.query_state.state = Some(state.as_query_state_ref());
        if let Some(block_height) = state.block_height_hint() {
            self.current_block_height = Some(block_height);
        }
    }
}

impl<QS> CoreHostImpl<QS> {
    fn bound_contract_dispatch_identity<R: StateReadOnly>(
        state: &R,
        contract_address: &ContractAddress,
    ) -> Option<(
        crate::smartcontracts::code::BoundContractIdentity,
        AccountId,
        usize,
    )> {
        let identity =
            crate::smartcontracts::code::fetch_bound_contract_identity(state, contract_address)?;
        let subject =
            crate::smartcontracts::code::fetch_bound_contract_subject(state, contract_address)?;
        let artifact_len = state
            .world()
            .contract_code()
            .get(&identity.code_hash)?
            .len();
        Some((identity, subject, artifact_len))
    }

    fn resolve_account_alias<R: StateReadOnly>(
        state: &R,
        authority: &AccountId,
        alias: &str,
    ) -> Result<AccountId, ivm::VMError> {
        let alias_label = AccountAlias::from_literal(alias, &state.nexus().dataspace_catalog)
            .map_err(|_| ivm::VMError::DecodeError)?;
        if !crate::alias::authority_can_resolve_account_alias(
            state.world(),
            authority,
            &alias_label,
        ) {
            return Err(ivm::VMError::PermissionDenied);
        }
        let now_ms = state.latest_block().map_or(0, |block| {
            u64::try_from(block.header().creation_time().as_millis()).unwrap_or(u64::MAX)
        });
        if let Some(account_id) = crate::sns::resolve_active_account_alias(
            state.world(),
            &state.nexus().dataspace_catalog,
            &alias_label,
            now_ms,
        ) {
            return Ok(account_id);
        }
        Err(ivm::VMError::DecodeError)
    }

    /// Set the trigger identifier for the current execution.
    pub(crate) fn set_trigger_id(&mut self, id: TriggerId) {
        self.current_trigger_id = Some(id);
    }

    /// Set the current block creation timestamp (UTC ms).
    pub(crate) fn set_block_time_ms(&mut self, time_ms: u64) {
        self.current_block_time_ms = Some(time_ms);
    }

    /// Set the current block height for sysvar exposure.
    pub(crate) fn set_block_height(&mut self, block_height: u64) {
        self.current_block_height = Some(block_height);
    }

    fn take_json_field<T: json::JsonDeserialize>(
        map: &mut BTreeMap<String, json::Value>,
        key: &str,
    ) -> Result<T, ivm::VMError> {
        let value = map.remove(key).ok_or(ivm::VMError::DecodeError)?;
        json::from_value(value).map_err(|_| ivm::VMError::DecodeError)
    }

    fn decode_trigger_filter(value: json::Value) -> Result<EventFilterBox, ivm::VMError> {
        use iroha_data_model::events::{
            data::DataEventFilter, execute_trigger::ExecuteTriggerEventFilter,
            pipeline::PipelineEventFilterBox, time::TimeEventFilter,
            trigger_completed::TriggerCompletedEventFilter,
        };

        if let Ok(filter) = json::from_value::<EventFilterBox>(value.clone()) {
            return Ok(filter);
        }
        if let Ok(filter) = json::from_value::<DataEventFilter>(value.clone()) {
            return Ok(EventFilterBox::Data(filter));
        }
        if let Ok(filter) = json::from_value::<PipelineEventFilterBox>(value.clone()) {
            return Ok(EventFilterBox::Pipeline(filter));
        }
        if let Ok(filter) = json::from_value::<TimeEventFilter>(value.clone()) {
            return Ok(EventFilterBox::Time(filter));
        }
        if let Ok(filter) = json::from_value::<ExecuteTriggerEventFilter>(value.clone()) {
            return Ok(EventFilterBox::ExecuteTrigger(filter));
        }
        if let Ok(filter) = json::from_value::<TriggerCompletedEventFilter>(value) {
            return Ok(EventFilterBox::TriggerCompleted(filter));
        }
        Err(ivm::VMError::DecodeError)
    }

    fn decode_trigger_action_spec(value: json::Value) -> Result<Action, ivm::VMError> {
        if let Ok(action) = json::from_value::<Action>(value.clone()) {
            return Ok(action);
        }

        let mut map = match value {
            json::Value::Object(map) => map,
            _ => return Err(ivm::VMError::DecodeError),
        };

        let executable: Executable = Self::take_json_field(&mut map, "executable")?;
        let repeats: Repeats = Self::take_json_field(&mut map, "repeats")?;
        let authority: AccountId = Self::take_json_field(&mut map, "authority")?;
        let filter_value = map.remove("filter").ok_or(ivm::VMError::DecodeError)?;
        let metadata = match map.remove("metadata") {
            Some(value) => json::from_value(value).map_err(|_| ivm::VMError::DecodeError)?,
            None => Metadata::default(),
        };

        let filter = Self::decode_trigger_filter(filter_value)?;
        Action::try_new(executable, repeats, authority, filter)
            .map(|action| action.with_metadata(metadata))
            .map_err(|_| ivm::VMError::DecodeError)
    }

    fn escrow_id_from_name(name: &Name) -> EscrowId {
        EscrowId::from_kotodama_name(name)
    }

    fn is_codec_forwarded_syscall(number: u32) -> bool {
        if ivm::syscalls::is_numeric_v1_syscall(number) {
            return true;
        }
        matches!(
            number,
            ivm::syscalls::SYSCALL_BUILD_PATH_KEY_NORITO
                | ivm::syscalls::SYSCALL_BUILD_PATH_KEY_NORITO_DIRECT
                | ivm::syscalls::SYSCALL_STATE_PATH_FROM_NAME
                | ivm::syscalls::SYSCALL_STATE_MAP_KEY_AT
                | ivm::syscalls::SYSCALL_STATE_VALUE_ENCODE
                | ivm::syscalls::SYSCALL_STATE_VALUE_DECODE
                | ivm::syscalls::SYSCALL_NORMALIZE_NORITO_BYTES
                | ivm::syscalls::SYSCALL_ENCODE_INT
                | ivm::syscalls::SYSCALL_DECODE_INT
                | ivm::syscalls::SYSCALL_JSON_ENCODE
                | ivm::syscalls::SYSCALL_JSON_DECODE
                | ivm::syscalls::SYSCALL_JSON_OBJECT
                | ivm::syscalls::SYSCALL_JSON_BUILD
                | ivm::syscalls::SYSCALL_JSON_SET_I64
                | ivm::syscalls::SYSCALL_JSON_SET_I64_DIRECT
                | ivm::syscalls::SYSCALL_JSON_SET_ACCOUNT_ID
                | ivm::syscalls::SYSCALL_JSON_SET_ACCOUNT_ID_DIRECT
                | ivm::syscalls::SYSCALL_TLV_LEN
                | ivm::syscalls::SYSCALL_DECODE_ARGUMENT_RECORD
                | ivm::syscalls::SYSCALL_JSON_GET_JSON
                | ivm::syscalls::SYSCALL_JSON_GET_JSON_DIRECT
                | ivm::syscalls::SYSCALL_JSON_GET_NAME
                | ivm::syscalls::SYSCALL_JSON_GET_NAME_DIRECT
                | ivm::syscalls::SYSCALL_JSON_GET_ACCOUNT_ID
                | ivm::syscalls::SYSCALL_JSON_GET_ACCOUNT_ID_DIRECT
                | ivm::syscalls::SYSCALL_JSON_GET_NFT_ID
                | ivm::syscalls::SYSCALL_JSON_GET_NFT_ID_DIRECT
                | ivm::syscalls::SYSCALL_JSON_GET_BLOB_HEX
                | ivm::syscalls::SYSCALL_JSON_GET_BLOB_HEX_DIRECT
                | ivm::syscalls::SYSCALL_JSON_GET_ASSET_DEFINITION_ID
                | ivm::syscalls::SYSCALL_JSON_GET_ASSET_DEFINITION_ID_DIRECT
                | ivm::syscalls::SYSCALL_JSON_GET_INT
                | ivm::syscalls::SYSCALL_JSON_GET_INT_DIRECT
                | ivm::syscalls::SYSCALL_JSON_GET_DECIMAL
                | ivm::syscalls::SYSCALL_JSON_GET_DECIMAL_DIRECT
                | ivm::syscalls::SYSCALL_JSON_GET_QUANTITY
                | ivm::syscalls::SYSCALL_JSON_GET_QUANTITY_DIRECT
                | ivm::syscalls::SYSCALL_SCHEMA_ENCODE
                | ivm::syscalls::SYSCALL_SCHEMA_ENCODE_DIRECT
                | ivm::syscalls::SYSCALL_SCHEMA_DECODE
                | ivm::syscalls::SYSCALL_SCHEMA_DECODE_DIRECT
                | ivm::syscalls::SYSCALL_POINTER_TO_NORITO
                | ivm::syscalls::SYSCALL_POINTER_FROM_NORITO
                | ivm::syscalls::SYSCALL_TLV_EQ
                | ivm::syscalls::SYSCALL_SCHEMA_INFO
                | ivm::syscalls::SYSCALL_SCHEMA_INFO_DIRECT
                | ivm::syscalls::SYSCALL_NAME_DECODE
        )
    }

    fn is_default_forwarded_syscall(number: u32) -> bool {
        matches!(
            number,
            ivm::syscalls::SYSCALL_DEBUG_PRINT
                | ivm::syscalls::SYSCALL_EXIT
                | ivm::syscalls::SYSCALL_ABORT
                | ivm::syscalls::SYSCALL_CONTRACT_ABORT
                | ivm::syscalls::SYSCALL_DEBUG_LOG
                | ivm::syscalls::SYSCALL_ALLOC
                | ivm::syscalls::SYSCALL_GROW_HEAP
                | ivm::syscalls::SYSCALL_PRIVATE_NUMERIC_VALCOM
                | ivm::syscalls::SYSCALL_INPUT_PUBLISH_TLV
                | ivm::syscalls::SYSCALL_COMMIT_OUTPUT
                | ivm::syscalls::SYSCALL_PROVE_EXECUTION
                | ivm::syscalls::SYSCALL_VERIFY_SIGNATURE
                | ivm::syscalls::SYSCALL_SHA256_HASH
                | ivm::syscalls::SYSCALL_SHA3_HASH
                | ivm::syscalls::SYSCALL_BLAKE2B256_HASH
                | ivm::syscalls::SYSCALL_KECCAK256_HASH
                | ivm::syscalls::SYSCALL_IROHA_HASH
                | ivm::syscalls::SYSCALL_GET_MERKLE_PATH
                | ivm::syscalls::SYSCALL_GET_MERKLE_COMPACT
                | ivm::syscalls::SYSCALL_GET_REGISTER_MERKLE_COMPACT
                | ivm::syscalls::SYSCALL_VRF_VERIFY
                | ivm::syscalls::SYSCALL_VRF_VERIFY_BATCH
        )
    }
}

impl<QS: QueryStateAccess + Default> IVMHost for CoreHostImpl<QS> {
    fn prepare_syscall(&self, number: u32, vm: &IVM) -> Result<u64, ivm::VMError> {
        let metering = ivm::host::require_host_syscall_metering_spec(vm.syscall_policy(), number)?;
        self.execution_class.ensure_syscall_allowed(number)?;
        // Consensus hosts never receive raw private witnesses. Keep this
        // defense-in-depth boundary independent of entrypoint admission so a
        // future resolver regression cannot turn DefaultHost's prover/test
        // transport into a production witness oracle.
        if number == ivm::syscalls::SYSCALL_GET_PRIVATE_INPUT {
            return Err(ivm::VMError::PermissionDenied);
        }
        if self.lifecycle_hook_is_running()
            && matches!(
                number,
                ivm::syscalls::SYSCALL_ACTIVATE_CONTRACT_INSTANCE
                    | ivm::syscalls::SYSCALL_DEACTIVATE_CONTRACT_INSTANCE
            )
        {
            return Err(ivm::VMError::PermissionDenied);
        }
        let state_quote = match number {
            ivm::syscalls::SYSCALL_STATE_GET => {
                let path_len = ivm::host::quote_state_path_payload_len_at(vm, vm.register(10))?;
                Some(ivm::host::state_get_gas_quote(path_len))
            }
            ivm::syscalls::SYSCALL_STATE_LEN => {
                let path_len = ivm::host::quote_state_path_payload_len_at(vm, vm.register(10))?;
                Some(ivm::host::state_path_gas(path_len))
            }
            ivm::syscalls::SYSCALL_STATE_COUNT => {
                let path_len = ivm::host::quote_state_path_payload_len_at(vm, vm.register(10))?;
                Some(ivm::host::reserve_available_syscall_gas_at_least(
                    vm,
                    ivm::host::state_path_gas(path_len),
                )?)
            }
            ivm::syscalls::SYSCALL_STATE_KEYS => {
                let path_len = ivm::host::quote_state_path_payload_len_at(vm, vm.register(10))?;
                let minimum = ivm::host::state_keys_prepare_minimum(path_len, vm.register(12))?;
                Some(ivm::host::reserve_available_syscall_gas_at_least(
                    vm, minimum,
                )?)
            }
            ivm::syscalls::SYSCALL_STATE_SET => {
                let path_len = ivm::host::quote_state_path_payload_len_at(vm, vm.register(10))?;
                let value_len =
                    quote_tlv_payload_len_at(vm, vm.register(11), PointerType::NoritoBytes)?;
                ivm::host::validate_state_value_payload_len(value_len)?;
                Some(ivm::host::state_value_gas(path_len, value_len))
            }
            ivm::syscalls::SYSCALL_STATE_DEL | ivm::syscalls::SYSCALL_STATE_HAS => {
                let path_len = ivm::host::quote_state_path_payload_len_at(vm, vm.register(10))?;
                Some(ivm::host::state_path_gas(path_len))
            }
            _ => None,
        };
        if let Some(quote) = state_quote {
            return Ok(quote);
        }

        if number == ivm::syscalls::SYSCALL_DECODE_ARGUMENT_RECORD
            && let Some(prepared) = self.entrypoint_argument_record.as_ref()
        {
            let record_pointer = self
                .prepared_argument_record_pointer
                .ok_or(ivm::VMError::DecodeError)?;
            return prepared.decode_gas_quote(vm, record_pointer);
        }

        if Self::is_codec_forwarded_syscall(number) {
            return self.codec_host.prepare_syscall(number, vm);
        }
        if Self::is_default_forwarded_syscall(number) {
            return self.default.prepare_syscall(number, vm);
        }
        if matches!(
            number,
            ivm::syscalls::SYSCALL_SM3_HASH
                | ivm::syscalls::SYSCALL_SM2_VERIFY
                | ivm::syscalls::SYSCALL_SM4_GCM_SEAL
                | ivm::syscalls::SYSCALL_SM4_GCM_OPEN
                | ivm::syscalls::SYSCALL_SM4_CCM_SEAL
                | ivm::syscalls::SYSCALL_SM4_CCM_OPEN
        ) {
            return if self.crypto.sm_helpers_enabled() {
                self.default.prepare_syscall(number, vm)
            } else {
                Ok(0)
            };
        }

        let response_quote = match number {
            ivm::syscalls::SYSCALL_GET_AUTHORITY | ivm::syscalls::SYSCALL_SYSVAR_AUTHORITY => {
                if let Some(payload_len) = Self::norito_encoded_len_exact(&self.authority)
                    .and_then(|len| usize::try_from(len).ok())
                {
                    Some(Self::sysvar_gas(payload_len))
                } else {
                    Some(ivm::host::reserve_available_syscall_gas(vm)?)
                }
            }
            ivm::syscalls::SYSCALL_SYSVAR_CONTRACT_SUBJECT => {
                if let Some(context) = self.current_contract_runtime_context.as_ref() {
                    if let Some(payload_len) =
                        Self::norito_encoded_len_exact(&context.contract_subject)
                            .and_then(|len| usize::try_from(len).ok())
                    {
                        Some(Self::sysvar_gas(payload_len))
                    } else {
                        Some(ivm::host::reserve_available_syscall_gas(vm)?)
                    }
                } else {
                    return Err(ivm::VMError::PermissionDenied);
                }
            }
            ivm::syscalls::SYSCALL_CURRENT_TIME_MS
            | ivm::syscalls::SYSCALL_SYSVAR_BLOCK_TIME_MS
            | ivm::syscalls::SYSCALL_SYSVAR_BLOCK_HEIGHT => Some(Self::sysvar_gas(0)),
            ivm::syscalls::SYSCALL_SYSVAR_CHAIN_ID => {
                Some(Self::sysvar_gas(self.chain_id_bytes.len()))
            }
            ivm::syscalls::SYSCALL_SYSVAR_CONTRACT_ADDRESS => {
                if let Some(context) = self.current_contract_runtime_context.as_ref() {
                    if let Some(payload_len) =
                        Self::norito_encoded_len_exact(&context.contract_address)
                            .and_then(|len| usize::try_from(len).ok())
                    {
                        Some(Self::sysvar_gas(payload_len))
                    } else {
                        Some(ivm::host::reserve_available_syscall_gas(vm)?)
                    }
                } else {
                    Some(Self::sysvar_gas(0))
                }
            }
            ivm::syscalls::SYSCALL_SYSVAR_ENTRYPOINT => Some(Self::sysvar_gas(
                self.current_contract_runtime_context
                    .as_ref()
                    .map_or(0, |context| context.entrypoint.len()),
            )),
            ivm::syscalls::SYSCALL_GET_PUBLIC_INPUT => {
                Some(ivm::host::reserve_available_syscall_gas(vm)?)
            }
            ivm::syscalls::SYSCALL_CALL_CONTRACT => {
                vm.ensure_public_register(10)?;
                quote_tlv_payload_len_at(vm, vm.register(10), PointerType::Blob)?;
                vm.ensure_public_register(11)?;
                quote_tlv_payload_len_at(vm, vm.register(11), PointerType::Blob)?;
                vm.ensure_public_register(12)?;
                if vm.register(12) != 0 {
                    let bytes =
                        quote_tlv_payload_len_at(vm, vm.register(12), PointerType::NoritoBytes)?;
                    if bytes
                        > iroha_data_model::smart_contract::entrypoint::MAX_ENTRYPOINT_ARGUMENT_RECORD_BYTES
                    {
                        return Err(ivm::VMError::DecodeError);
                    }
                }
                Some(ivm::host::reserve_available_syscall_gas(vm)?)
            }
            ivm::syscalls::SYSCALL_CALL_CONTRACT_QUANTITY2 => {
                for (register, pointer_type) in [
                    (10, PointerType::Blob),
                    (11, PointerType::Blob),
                    (12, PointerType::Quantity),
                    (13, PointerType::Quantity),
                ] {
                    vm.ensure_public_register(register)?;
                    quote_tlv_payload_len_at(vm, vm.register(register), pointer_type)?;
                }
                Some(ivm::host::reserve_available_syscall_gas(vm)?)
            }
            ivm::syscalls::SYSCALL_ZK_VERIFY_TRANSFER
            | ivm::syscalls::SYSCALL_ZK_VERIFY_UNSHIELD
            | ivm::syscalls::SYSCALL_ZK_VOTE_VERIFY_BALLOT
            | ivm::syscalls::SYSCALL_ZK_VOTE_VERIFY_TALLY
            | ivm::syscalls::SYSCALL_VERIFY_PROOF => {
                Some(ivm::host::quote_zk_single_at(vm, vm.register(10), self.zk_gas_schedule)?.1)
            }
            ivm::syscalls::SYSCALL_ZK_VERIFY_BATCH => {
                Some(ivm::host::quote_zk_batch_at(vm, vm.register(10), self.zk_gas_schedule)?.gas)
            }
            ivm::syscalls::SYSCALL_ZK_ROOTS_GET
            | ivm::syscalls::SYSCALL_ZK_VOTE_GET_TALLY
            | ivm::syscalls::SYSCALL_VRF_EPOCH_SEED
            | ivm::syscalls::SYSCALL_CREATE_NFTS_FOR_ALL_USERS => {
                Some(ivm::host::reserve_available_syscall_gas(vm)?)
            }
            ivm::syscalls::SYSCALL_SMARTCONTRACT_EXECUTE_INSTRUCTION
            | ivm::syscalls::SYSCALL_SET_ASSET_TRANSFER_AVAILABILITY
            | ivm::syscalls::SYSCALL_SET_ASSET_TRANSFER_DAILY_LIMIT
            | ivm::syscalls::SYSCALL_SET_ASSET_HOLDING_LIMIT
            | ivm::syscalls::SYSCALL_ACCOUNT_RECOVERY_PROPOSE
            | ivm::syscalls::SYSCALL_ACCOUNT_RECOVERY_APPROVE
            | ivm::syscalls::SYSCALL_ACCOUNT_RECOVERY_CANCEL
            | ivm::syscalls::SYSCALL_ACCOUNT_RECOVERY_FINALIZE
            | ivm::syscalls::SYSCALL_ANONYMOUS_ESCROW_OPEN_OFFER
            | ivm::syscalls::SYSCALL_ANONYMOUS_ESCROW_ACCEPT
            | ivm::syscalls::SYSCALL_ANONYMOUS_ESCROW_MARK_PAYMENT_SENT
            | ivm::syscalls::SYSCALL_ANONYMOUS_ESCROW_RELEASE
            | ivm::syscalls::SYSCALL_ANONYMOUS_ESCROW_CANCEL
            | ivm::syscalls::SYSCALL_ANONYMOUS_ESCROW_OPEN_DISPUTE
            | ivm::syscalls::SYSCALL_ANONYMOUS_ESCROW_RESOLVE_DISPUTE => {
                Some(ivm::host::reserve_available_syscall_gas(vm)?)
            }
            ivm::syscalls::SYSCALL_SET_SMARTCONTRACT_EXECUTION_DEPTH => {
                Some(ivm::host::reserve_available_syscall_gas(vm)?)
            }
            ivm::syscalls::SYSCALL_TRANSFER_V1_BATCH_BEGIN
            | ivm::syscalls::SYSCALL_TRANSFER_V1_BATCH_END => Some(ivm::gas::G_FASTPQ_BATCH),
            ivm::syscalls::SYSCALL_AXT_BEGIN => {
                let payload_len =
                    quote_tlv_payload_len_at(vm, vm.register(10), PointerType::AxtDescriptor)?;
                Some(Self::axt_gas(payload_len))
            }
            ivm::syscalls::SYSCALL_AXT_TOUCH
            | ivm::syscalls::SYSCALL_VERIFY_DS_PROOF
            | ivm::syscalls::SYSCALL_USE_ASSET_HANDLE
            | ivm::syscalls::SYSCALL_AXT_COMMIT => {
                Some(ivm::host::reserve_available_syscall_gas(vm)?)
            }
            ivm::syscalls::SYSCALL_SORACLOUD_READ_COMMITTED_STATE
            | ivm::syscalls::SYSCALL_SORACLOUD_EMIT_STATE_MUTATION
            | ivm::syscalls::SYSCALL_SORACLOUD_EMIT_MAILBOX_MESSAGE
            | ivm::syscalls::SYSCALL_SORACLOUD_APPEND_JOURNAL
            | ivm::syscalls::SYSCALL_SORACLOUD_PUBLISH_CHECKPOINT
            | ivm::syscalls::SYSCALL_SORACLOUD_READ_SECRET
            | ivm::syscalls::SYSCALL_SORACLOUD_READ_CREDENTIAL
            | ivm::syscalls::SYSCALL_SORACLOUD_EGRESS_FETCH
            | ivm::syscalls::SYSCALL_SORACLOUD_READ_CONFIG
            | ivm::syscalls::SYSCALL_SORACLOUD_READ_SECRET_ENVELOPE => {
                let request_len =
                    quote_tlv_payload_len_at(vm, vm.register(10), PointerType::SoracloudRequest)?;
                Some(ivm::gas::syscall_byte_gas(
                    ivm::gas::G_SORACLOUD,
                    request_len,
                    0,
                ))
            }
            _ => None,
        };
        if let Some(quote) = response_quote {
            return Ok(quote);
        }

        if matches!(
            number,
            ivm::syscalls::SYSCALL_SMARTCONTRACT_EXECUTE_QUERY
                | ivm::syscalls::SYSCALL_QUERY_EXECUTE_NORITO
                | ivm::syscalls::SYSCALL_CORE_QUERY_GET
                | ivm::syscalls::SYSCALL_CORE_QUERY_PAGE
                | ivm::syscalls::SYSCALL_QUERY_GET_PARAMETER
                | ivm::syscalls::SYSCALL_QUERY_GET_CONTRACT_MANIFEST
                | ivm::syscalls::SYSCALL_QUERY_GET_CONTRACT_INSTANCE
                | ivm::syscalls::SYSCALL_RESOLVE_ACCOUNT_ALIAS
                | ivm::syscalls::SYSCALL_GET_ACCOUNT_BALANCE
                | ivm::syscalls::SYSCALL_SUBSCRIPTION_BILL
                | ivm::syscalls::SYSCALL_SUBSCRIPTION_RECORD_USAGE
        ) {
            // Query execution derives its item budget from the caller's gas and
            // checks the encoded response cost before returning. Reserving that
            // entire budget is therefore a tight upper bound even when the
            // world-state cardinality is not available without running a query.
            return ivm::host::reserve_available_syscall_gas_at_least(vm, metering.minimum_gas);
        }

        match metering.quote_strategy {
            ivm::host::HostSyscallQuoteStrategy::ReserveAvailable => {
                ivm::host::reserve_available_syscall_gas_at_least(vm, metering.minimum_gas)
            }
            ivm::host::HostSyscallQuoteStrategy::InputOutputBounded
            | ivm::host::HostSyscallQuoteStrategy::AllocationExtent => {
                // Forwarded exact/allocation paths returned above. Remaining
                // instruction-producing calls use the deterministic envelope
                // bound and cannot silently inherit a reserve strategy.
                Ok(ivm::host::conservative_syscall_gas_quote(number, vm))
            }
        }
    }

    #[allow(clippy::too_many_lines)]
    fn syscall(&mut self, number: u32, vm: &mut IVM) -> Result<u64, ivm::VMError> {
        self.ensure_output_budget()?;
        let result = (|| {
            // Enforce both ABI policy and exhaustive metering classification for
            // direct host calls as well as VM-dispatched execution.
            ivm::host::require_host_syscall_metering_spec(vm.syscall_policy(), number)?;
            self.execution_class.ensure_syscall_allowed(number)?;
            // See `prepare_syscall`: production consensus execution has no raw
            // witness transport, even if a caller bypasses the staged VM path and
            // invokes the host method directly.
            if number == ivm::syscalls::SYSCALL_GET_PRIVATE_INPUT {
                return Err(ivm::VMError::PermissionDenied);
            }
            if self.lifecycle_hook_is_running()
                && matches!(
                    number,
                    ivm::syscalls::SYSCALL_ACTIVATE_CONTRACT_INSTANCE
                        | ivm::syscalls::SYSCALL_DEACTIVATE_CONTRACT_INSTANCE
                )
            {
                return Err(ivm::VMError::PermissionDenied);
            }
            match number {
                // ----------------- Domain ISIs via pointer-ABI -----------------
                ivm::syscalls::SYSCALL_REGISTER_DOMAIN => {
                    let ptr = vm.register(10);
                    let id: DomainId = Self::decode_tlv_typed(vm, ptr, PointerType::DomainId)?;
                    let isi = Register::domain(Domain::new(id));
                    let instr = InstructionBox::from(RegisterBox::from(isi));
                    Ok(self.queue_instruction(instr))
                }
                ivm::syscalls::SYSCALL_UNREGISTER_DOMAIN => {
                    let ptr = vm.register(10);
                    let id: DomainId = Self::decode_tlv_typed(vm, ptr, PointerType::DomainId)?;
                    let isi = Unregister::domain(id);
                    let instr = InstructionBox::from(UnregisterBox::from(isi));
                    Ok(self.queue_instruction(instr))
                }
                ivm::syscalls::SYSCALL_TRANSFER_DOMAIN => {
                    // r10=&DomainId, r11=&AccountId(to)
                    let dptr = vm.register(10);
                    let tptr = vm.register(11);
                    let id: DomainId = Self::decode_tlv_typed(vm, dptr, PointerType::DomainId)?;
                    let to: AccountId = Self::decode_tlv_typed(vm, tptr, PointerType::AccountId)?;
                    let from = self.authority.clone();
                    let isi = Transfer::domain(from, id, to);
                    let instr = InstructionBox::from(TransferBox::from(isi));
                    Ok(self.queue_instruction(instr))
                }
                // ----------------- Peer ISIs via pointer-ABI -----------------
                ivm::syscalls::SYSCALL_REGISTER_PEER => {
                    let ptr = vm.register(10);
                    let payload: Json = Self::decode_tlv_json(vm, ptr)?;
                    let request = Self::register_peer_from_json(&payload)?;
                    let instr = InstructionBox::from(request);
                    Ok(self.queue_instruction(instr))
                }
                ivm::syscalls::SYSCALL_UNREGISTER_PEER => {
                    let ptr = vm.register(10);
                    let payload: Json = Self::decode_tlv_json(vm, ptr)?;
                    let value: json::Value = payload
                        .try_into_any_norito::<json::Value>()
                        .map_err(|_| ivm::VMError::DecodeError)?;
                    let peer_id = Self::peer_id_from_value(&value)?;
                    let isi = Unregister::peer(peer_id);
                    let instr = InstructionBox::from(UnregisterBox::from(isi));
                    Ok(self.queue_instruction(instr))
                }
                // ----------------- Account ISIs via pointer-ABI -----------------
                ivm::syscalls::SYSCALL_REGISTER_ACCOUNT => {
                    let ptr = vm.register(10);
                    let id: AccountId = Self::decode_tlv_typed(vm, ptr, PointerType::AccountId)?;
                    let isi = Register::account(Account::new(id));
                    let instr = InstructionBox::from(RegisterBox::from(isi));
                    Ok(self.queue_instruction(instr))
                }
                ivm::syscalls::SYSCALL_UNREGISTER_ACCOUNT => {
                    let ptr = vm.register(10);
                    let id: AccountId = Self::decode_tlv_typed(vm, ptr, PointerType::AccountId)?;
                    let isi = Unregister::account(id);
                    let instr = InstructionBox::from(UnregisterBox::from(isi));
                    Ok(self.queue_instruction(instr))
                }
                ivm::syscalls::SYSCALL_ADD_SIGNATORY => {
                    let account_ptr = vm.register(10);
                    let signatory_ptr = vm.register(11);
                    let account: AccountId =
                        Self::decode_tlv_typed(vm, account_ptr, PointerType::AccountId)?;
                    let payload: Json = Self::decode_tlv_json(vm, signatory_ptr)?;
                    let signatory = Self::public_key_from_json(&payload)?;
                    let isi = AddSignatory::new(account, signatory);
                    let instr = InstructionBox::from(isi);
                    Ok(self.queue_instruction(instr))
                }
                ivm::syscalls::SYSCALL_REMOVE_SIGNATORY => {
                    let account_ptr = vm.register(10);
                    let signatory_ptr = vm.register(11);
                    let account: AccountId =
                        Self::decode_tlv_typed(vm, account_ptr, PointerType::AccountId)?;
                    let payload: Json = Self::decode_tlv_json(vm, signatory_ptr)?;
                    let signatory = Self::public_key_from_json(&payload)?;
                    let isi = RemoveSignatory::new(account, signatory);
                    let instr = InstructionBox::from(isi);
                    Ok(self.queue_instruction(instr))
                }
                ivm::syscalls::SYSCALL_SET_ACCOUNT_QUORUM => {
                    let account_ptr = vm.register(10);
                    let quorum_raw = vm.register(11);
                    let account: AccountId =
                        Self::decode_tlv_typed(vm, account_ptr, PointerType::AccountId)?;
                    let quorum_u16 =
                        u16::try_from(quorum_raw).map_err(|_| ivm::VMError::DecodeError)?;
                    let quorum = NonZeroU16::new(quorum_u16).ok_or(ivm::VMError::DecodeError)?;
                    let isi = SetAccountQuorum::new(account, quorum);
                    let instr = InstructionBox::from(isi);
                    Ok(self.queue_instruction(instr))
                }
                // ----------------- Asset quantity ISIs via pointer-ABI -----------------
                ivm::syscalls::SYSCALL_REGISTER_ASSET => {
                    let ptr = vm.register(10);
                    let id: AssetDefinitionId =
                        Self::decode_tlv_typed(vm, ptr, PointerType::AssetDefinitionId)?;
                    let name = Self::asset_definition_name_for_syscall(&id);
                    let isi = Register::asset_definition({
                        let __asset_definition_id = id;
                        AssetDefinition::numeric(__asset_definition_id.clone()).with_name(name)
                    });
                    let instr = InstructionBox::from(RegisterBox::from(isi));
                    Ok(self.queue_instruction(instr))
                }
                ivm::syscalls::SYSCALL_UNREGISTER_ASSET => {
                    let ptr = vm.register(10);
                    let id: AssetDefinitionId =
                        Self::decode_tlv_typed(vm, ptr, PointerType::AssetDefinitionId)?;
                    let isi = Unregister::asset_definition(id);
                    let instr = InstructionBox::from(UnregisterBox::from(isi));
                    Ok(self.queue_instruction(instr))
                }
                ivm::syscalls::SYSCALL_MINT_ASSET => {
                    let account_ptr = vm.register(10);
                    let asset_def_ptr = vm.register(11);
                    let amount_ptr = vm.register(12);

                    let account: AccountId =
                        Self::decode_tlv_typed(vm, account_ptr, PointerType::AccountId)?;
                    let asset_def: AssetDefinitionId =
                        Self::decode_tlv_typed(vm, asset_def_ptr, PointerType::AssetDefinitionId)?;
                    let amount = Self::decode_quantity(vm, amount_ptr)?;
                    let asset_id = AssetId::of(asset_def, account);
                    let isi = Mint::asset_quantity(amount, asset_id);
                    let instr = InstructionBox::from(MintBox::from(isi));
                    Ok(self.queue_instruction(instr))
                }
                ivm::syscalls::SYSCALL_BURN_ASSET => {
                    let account_ptr = vm.register(10);
                    let asset_def_ptr = vm.register(11);
                    let amount_ptr = vm.register(12);
                    let account: AccountId =
                        Self::decode_tlv_typed(vm, account_ptr, PointerType::AccountId)?;
                    let asset_def: AssetDefinitionId =
                        Self::decode_tlv_typed(vm, asset_def_ptr, PointerType::AssetDefinitionId)?;
                    let amount = Self::decode_quantity(vm, amount_ptr)?;
                    let asset_id = AssetId::of(asset_def, account);
                    let isi = Burn::asset_quantity(amount, asset_id);
                    let instr = InstructionBox::from(BurnBox::from(isi));
                    Ok(self.queue_instruction(instr))
                }
                ivm::syscalls::SYSCALL_TRANSFER_V1 => {
                    if self.fastpq_batch_entries.is_some() {
                        return self.push_fastpq_batch_entry(vm);
                    }
                    self.queue_legacy_transfer_v1(vm)
                }
                ivm::syscalls::SYSCALL_TRANSFER_ASSET_SCOPED => {
                    if self.fastpq_batch_entries.is_some() {
                        return Err(ivm::VMError::PermissionDenied);
                    }
                    let from_ptr = vm.register(10);
                    let to_ptr = vm.register(11);
                    let asset_def_ptr = vm.register(12);
                    let amount_ptr = vm.register(13);
                    let dataspace_ptr = vm.register(14);
                    let from: AccountId =
                        Self::decode_tlv_typed(vm, from_ptr, PointerType::AccountId)?;
                    let to: AccountId = Self::decode_tlv_typed(vm, to_ptr, PointerType::AccountId)?;
                    let asset_def: AssetDefinitionId =
                        Self::decode_tlv_typed(vm, asset_def_ptr, PointerType::AssetDefinitionId)?;
                    let amount = Self::decode_quantity(vm, amount_ptr)?;
                    let dataspace: DataSpaceId =
                        Self::decode_tlv_typed(vm, dataspace_ptr, PointerType::DataSpaceId)?;
                    let scope = {
                        let state_ref = self
                            .query_state
                            .get()
                            .ok_or(ivm::VMError::PermissionDenied)?;
                        match state_ref.asset_balance_policy(&asset_def)? {
                            AssetBalancePolicy::Global => AssetBalanceScope::Global,
                            AssetBalancePolicy::DataspaceRestricted => {
                                AssetBalanceScope::Dataspace(dataspace)
                            }
                        }
                    };
                    let asset_id = AssetId::with_scope(asset_def, from, scope);
                    let isi = Transfer::asset_quantity(asset_id, amount, to);
                    let instr = InstructionBox::from(TransferBox::from(isi));
                    Ok(self.queue_instruction(instr))
                }
                ivm::syscalls::SYSCALL_SET_ASSET_TRANSFER_AVAILABILITY => {
                    let account: AccountId =
                        Self::decode_tlv_typed(vm, vm.register(10), PointerType::AccountId)?;
                    let asset_definition: AssetDefinitionId = Self::decode_tlv_typed(
                        vm,
                        vm.register(11),
                        PointerType::AssetDefinitionId,
                    )?;
                    let expected_revision = vm.register(12);
                    let availability_flags = vm.register(13);
                    if availability_flags & !0b11 != 0 {
                        return Err(ivm::VMError::DecodeError);
                    }
                    let availability = |mask| {
                        if availability_flags & mask == 0 {
                            iroha_data_model::asset::AssetTransferAvailability::Disabled
                        } else {
                            iroha_data_model::asset::AssetTransferAvailability::Enabled
                        }
                    };
                    let incoming = availability(0b01);
                    let outgoing = availability(0b10);
                    let reason = Self::decode_optional_string(vm, vm.register(14))?;
                    let instruction = iroha_data_model::isi::SetAssetTransferAvailability::new(
                        account,
                        asset_definition,
                        expected_revision,
                        incoming,
                        outgoing,
                        reason,
                    );
                    self.queue_instruction_after_preflight(vm, InstructionBox::from(instruction))
                }
                ivm::syscalls::SYSCALL_SET_ASSET_TRANSFER_DAILY_LIMIT => {
                    let account: AccountId =
                        Self::decode_tlv_typed(vm, vm.register(10), PointerType::AccountId)?;
                    let asset_definition: AssetDefinitionId = Self::decode_tlv_typed(
                        vm,
                        vm.register(11),
                        PointerType::AssetDefinitionId,
                    )?;
                    let cap = Self::decode_optional_amount(vm, vm.register(12))?;
                    let instruction = iroha_data_model::isi::SetAssetTransferControl::new(
                        account,
                        asset_definition,
                        vec![iroha_data_model::asset::AssetTransferLimit {
                            window: iroha_data_model::asset::AssetTransferControlWindow::Day,
                            cap_amount: cap,
                        }],
                    );
                    self.queue_instruction_after_preflight(vm, InstructionBox::from(instruction))
                }
                ivm::syscalls::SYSCALL_SET_ASSET_HOLDING_LIMIT => {
                    let account: AccountId =
                        Self::decode_tlv_typed(vm, vm.register(10), PointerType::AccountId)?;
                    let asset_definition: AssetDefinitionId = Self::decode_tlv_typed(
                        vm,
                        vm.register(11),
                        PointerType::AssetDefinitionId,
                    )?;
                    let limit = Self::decode_optional_amount(vm, vm.register(12))?;
                    let instruction = iroha_data_model::isi::SetAssetHoldingLimit::new(
                        account,
                        asset_definition,
                        limit,
                    );
                    self.queue_instruction_after_preflight(vm, InstructionBox::from(instruction))
                }
                ivm::syscalls::SYSCALL_ACCOUNT_RECOVERY_PROPOSE => {
                    let alias_bytes = Self::decode_tlv_blob(vm, vm.register(10))?;
                    let alias_literal =
                        std::str::from_utf8(&alias_bytes).map_err(|_| ivm::VMError::DecodeError)?;
                    let alias = self
                        .query_state
                        .get()
                        .ok_or(ivm::VMError::PermissionDenied)?
                        .parse_account_alias(alias_literal)?;
                    let replacement: AccountId =
                        Self::decode_tlv_typed(vm, vm.register(11), PointerType::AccountId)?;
                    let instruction =
                        iroha_data_model::isi::account_recovery::ProposeAccountRecovery {
                            alias,
                            new_controller: replacement.controller().clone(),
                        };
                    self.queue_instruction_after_preflight(vm, InstructionBox::from(instruction))
                }
                ivm::syscalls::SYSCALL_ACCOUNT_RECOVERY_APPROVE
                | ivm::syscalls::SYSCALL_ACCOUNT_RECOVERY_CANCEL
                | ivm::syscalls::SYSCALL_ACCOUNT_RECOVERY_FINALIZE => {
                    let alias_bytes = Self::decode_tlv_blob(vm, vm.register(10))?;
                    let alias_literal =
                        std::str::from_utf8(&alias_bytes).map_err(|_| ivm::VMError::DecodeError)?;
                    let alias = self
                        .query_state
                        .get()
                        .ok_or(ivm::VMError::PermissionDenied)?
                        .parse_account_alias(alias_literal)?;
                    let instruction = match number {
                        ivm::syscalls::SYSCALL_ACCOUNT_RECOVERY_APPROVE => InstructionBox::from(
                            iroha_data_model::isi::account_recovery::ApproveAccountRecovery {
                                alias,
                            },
                        ),
                        ivm::syscalls::SYSCALL_ACCOUNT_RECOVERY_CANCEL => InstructionBox::from(
                            iroha_data_model::isi::account_recovery::CancelAccountRecovery {
                                alias,
                            },
                        ),
                        ivm::syscalls::SYSCALL_ACCOUNT_RECOVERY_FINALIZE => InstructionBox::from(
                            iroha_data_model::isi::account_recovery::FinalizeAccountRecovery {
                                alias,
                            },
                        ),
                        _ => unreachable!("matched account-recovery syscall"),
                    };
                    self.queue_instruction_after_preflight(vm, instruction)
                }
                ivm::syscalls::SYSCALL_TRANSFER_V1_BATCH_BEGIN => self.begin_fastpq_batch(),
                ivm::syscalls::SYSCALL_TRANSFER_V1_BATCH_END => self.finish_fastpq_batch(),
                ivm::syscalls::SYSCALL_TRANSFER_V1_BATCH_APPLY => {
                    self.apply_fastpq_batch_from_tlv(vm)
                }
                // ----------------- Native anonymous asset escrow ISIs via pointer-ABI -----------------
                ivm::syscalls::SYSCALL_ANONYMOUS_ESCROW_OPEN_OFFER => {
                    let request: OpenAnonymousAssetEscrow =
                        Self::decode_tlv_typed(vm, vm.register(10), PointerType::NoritoBytes)?;
                    self.queue_instruction_after_preflight(vm, InstructionBox::from(request))
                }
                ivm::syscalls::SYSCALL_ANONYMOUS_ESCROW_ACCEPT => {
                    let escrow_id = Self::decode_escrow_id(vm, vm.register(10))?;
                    self.queue_instruction_after_preflight(
                        vm,
                        InstructionBox::from(AcceptAnonymousAssetEscrow { escrow_id }),
                    )
                }
                ivm::syscalls::SYSCALL_ANONYMOUS_ESCROW_MARK_PAYMENT_SENT => {
                    let escrow_id = Self::decode_escrow_id(vm, vm.register(10))?;
                    self.queue_instruction_after_preflight(
                        vm,
                        InstructionBox::from(MarkAnonymousEscrowPaymentSent { escrow_id }),
                    )
                }
                ivm::syscalls::SYSCALL_ANONYMOUS_ESCROW_RELEASE => {
                    let request: ReleaseAnonymousAssetEscrow =
                        Self::decode_tlv_typed(vm, vm.register(10), PointerType::NoritoBytes)?;
                    self.queue_instruction_after_preflight(vm, InstructionBox::from(request))
                }
                ivm::syscalls::SYSCALL_ANONYMOUS_ESCROW_CANCEL => {
                    let request: CancelAnonymousAssetEscrow =
                        Self::decode_tlv_typed(vm, vm.register(10), PointerType::NoritoBytes)?;
                    self.queue_instruction_after_preflight(vm, InstructionBox::from(request))
                }
                ivm::syscalls::SYSCALL_ANONYMOUS_ESCROW_OPEN_DISPUTE => {
                    let escrow_id = Self::decode_escrow_id(vm, vm.register(10))?;
                    let evidence_hashes =
                        Self::decode_optional_evidence_hashes(vm, vm.register(11))?;
                    self.queue_instruction_after_preflight(
                        vm,
                        InstructionBox::from(OpenAnonymousEscrowDispute {
                            escrow_id,
                            evidence_hashes,
                        }),
                    )
                }
                ivm::syscalls::SYSCALL_ANONYMOUS_ESCROW_RESOLVE_DISPUTE => {
                    let request: ResolveAnonymousEscrowDispute =
                        Self::decode_tlv_typed(vm, vm.register(10), PointerType::NoritoBytes)?;
                    self.queue_instruction_after_preflight(vm, InstructionBox::from(request))
                }
                // ----------------- Native asset escrow ISIs via pointer-ABI -----------------
                ivm::syscalls::SYSCALL_ESCROW_OPEN_OFFER => {
                    let escrow_ptr = vm.register(10);
                    let asset_def_ptr = vm.register(11);
                    let amount_ptr = vm.register(12);
                    let evidence_ptr = vm.register(13);
                    let escrow_id = Self::decode_escrow_id(vm, escrow_ptr)?;
                    let asset_definition: AssetDefinitionId =
                        Self::decode_tlv_typed(vm, asset_def_ptr, PointerType::AssetDefinitionId)?;
                    let amount = Self::decode_quantity(vm, amount_ptr)?;
                    let evidence_hashes = Self::decode_optional_evidence_hashes(vm, evidence_ptr)?;
                    let instr = InstructionBox::from(OpenAssetEscrow {
                        escrow_id,
                        asset_definition,
                        amount,
                        evidence_hashes,
                    });
                    Ok(self.queue_instruction(instr))
                }
                ivm::syscalls::SYSCALL_ESCROW_ACCEPT => {
                    let escrow_id = Self::decode_escrow_id(vm, vm.register(10))?;
                    Ok(self
                        .queue_instruction(InstructionBox::from(AcceptAssetEscrow { escrow_id })))
                }
                ivm::syscalls::SYSCALL_ESCROW_MARK_PAYMENT_SENT => {
                    let escrow_id = Self::decode_escrow_id(vm, vm.register(10))?;
                    Ok(
                        self.queue_instruction(InstructionBox::from(MarkEscrowPaymentSent {
                            escrow_id,
                        })),
                    )
                }
                ivm::syscalls::SYSCALL_ESCROW_RELEASE => {
                    let escrow_id = Self::decode_escrow_id(vm, vm.register(10))?;
                    Ok(self
                        .queue_instruction(InstructionBox::from(ReleaseAssetEscrow { escrow_id })))
                }
                ivm::syscalls::SYSCALL_ESCROW_CANCEL => {
                    let escrow_id = Self::decode_escrow_id(vm, vm.register(10))?;
                    Ok(self
                        .queue_instruction(InstructionBox::from(CancelAssetEscrow { escrow_id })))
                }
                ivm::syscalls::SYSCALL_ESCROW_OPEN_DISPUTE => {
                    let escrow_id = Self::decode_escrow_id(vm, vm.register(10))?;
                    let evidence_hashes =
                        Self::decode_optional_evidence_hashes(vm, vm.register(11))?;
                    Ok(
                        self.queue_instruction(InstructionBox::from(OpenEscrowDispute {
                            escrow_id,
                            evidence_hashes,
                        })),
                    )
                }
                ivm::syscalls::SYSCALL_ESCROW_RESOLVE_DISPUTE => {
                    let escrow_ptr = vm.register(10);
                    let buyer_amount_ptr = vm.register(11);
                    let seller_amount_ptr = vm.register(12);
                    let evidence_ptr = vm.register(13);
                    let escrow_id = Self::decode_escrow_id(vm, escrow_ptr)?;
                    let buyer_amount = Self::decode_quantity(vm, buyer_amount_ptr)?;
                    let seller_amount = Self::decode_quantity(vm, seller_amount_ptr)?;
                    let evidence_hashes = Self::decode_optional_evidence_hashes(vm, evidence_ptr)?;
                    Ok(
                        self.queue_instruction(InstructionBox::from(ResolveEscrowDispute {
                            escrow_id,
                            buyer_amount,
                            seller_amount,
                            evidence_hashes,
                        })),
                    )
                }
                // Account metadata (SetKeyValue<Account>)
                ivm::syscalls::SYSCALL_SET_ACCOUNT_DETAIL => {
                    let account_ptr = vm.register(10);
                    let key_ptr = vm.register(11);
                    let value_ptr = vm.register(12);

                    let account: AccountId =
                        Self::decode_tlv_typed(vm, account_ptr, PointerType::AccountId)?;
                    let key: Name = Self::decode_tlv_typed(vm, key_ptr, PointerType::Name)?;
                    let value: Json = Self::decode_tlv_json(vm, value_ptr)?;

                    let isi = SetKeyValue::account(account, key, value);
                    let instr = InstructionBox::from(SetKeyValueBox::from(isi));
                    Ok(self.queue_instruction(instr))
                }
                // ----------------- Role and permission ISIs via pointer-ABI -----------------
                ivm::syscalls::SYSCALL_CREATE_ROLE => {
                    let name_ptr = vm.register(10);
                    let perms_ptr = vm.register(11);
                    let name: Name = Self::decode_tlv_typed(vm, name_ptr, PointerType::Name)?;
                    let perms_json: Json = Self::decode_tlv_json(vm, perms_ptr)?;
                    let permissions = Self::permissions_from_json(&perms_json)?;
                    let role_id = RoleId::new(name);
                    let mut role = Role::new(role_id, self.authority.clone());
                    for perm in permissions {
                        role = role.add_permission(perm);
                    }
                    let isi = Register::role(role);
                    let instr = InstructionBox::from(RegisterBox::from(isi));
                    Ok(self.queue_instruction(instr))
                }
                ivm::syscalls::SYSCALL_DELETE_ROLE => {
                    let name_ptr = vm.register(10);
                    let name: Name = Self::decode_tlv_typed(vm, name_ptr, PointerType::Name)?;
                    let isi = Unregister::role(RoleId::new(name));
                    let instr = InstructionBox::from(UnregisterBox::from(isi));
                    Ok(self.queue_instruction(instr))
                }
                ivm::syscalls::SYSCALL_GRANT_ROLE => {
                    let account_ptr = vm.register(10);
                    let name_ptr = vm.register(11);
                    let account: AccountId =
                        Self::decode_tlv_typed(vm, account_ptr, PointerType::AccountId)?;
                    let name: Name = Self::decode_tlv_typed(vm, name_ptr, PointerType::Name)?;
                    let isi = Grant::account_role(RoleId::new(name), account);
                    let instr = InstructionBox::from(isi);
                    Ok(self.queue_instruction(instr))
                }
                ivm::syscalls::SYSCALL_REVOKE_ROLE => {
                    let account_ptr = vm.register(10);
                    let name_ptr = vm.register(11);
                    let account: AccountId =
                        Self::decode_tlv_typed(vm, account_ptr, PointerType::AccountId)?;
                    let name: Name = Self::decode_tlv_typed(vm, name_ptr, PointerType::Name)?;
                    let isi = Revoke::account_role(RoleId::new(name), account);
                    let instr = InstructionBox::from(isi);
                    Ok(self.queue_instruction(instr))
                }
                ivm::syscalls::SYSCALL_GRANT_PERMISSION => {
                    let account_ptr = vm.register(10);
                    let perm_ptr = vm.register(11);
                    let account: AccountId =
                        Self::decode_tlv_typed(vm, account_ptr, PointerType::AccountId)?;
                    let permission = Self::decode_permission(vm, perm_ptr)?;
                    let isi = Grant::account_permission(permission, account);
                    let instr = InstructionBox::from(isi);
                    Ok(self.queue_instruction(instr))
                }
                ivm::syscalls::SYSCALL_REVOKE_PERMISSION => {
                    let account_ptr = vm.register(10);
                    let perm_ptr = vm.register(11);
                    let account: AccountId =
                        Self::decode_tlv_typed(vm, account_ptr, PointerType::AccountId)?;
                    let permission = Self::decode_permission(vm, perm_ptr)?;
                    let isi = Revoke::account_permission(permission, account);
                    let instr = InstructionBox::from(isi);
                    Ok(self.queue_instruction(instr))
                }
                ivm::syscalls::SYSCALL_GRANT_CONTRACT_ENTRYPOINT
                | ivm::syscalls::SYSCALL_REVOKE_CONTRACT_ENTRYPOINT => {
                    let account: AccountId =
                        Self::decode_tlv_typed(vm, vm.register(10), PointerType::AccountId)?;
                    let selector_tlv = vm.validate_tlv(vm.register(11))?;
                    if selector_tlv.type_id != PointerType::Blob {
                        return Err(ivm::VMError::NoritoInvalid);
                    }
                    let entrypoint = core::str::from_utf8(selector_tlv.payload)
                        .map_err(|_| ivm::VMError::DecodeError)?;
                    if entrypoint.is_empty() || entrypoint.trim() != entrypoint {
                        return Err(ivm::VMError::DecodeError);
                    }
                    let contract = self
                        .current_contract_runtime_context
                        .as_ref()
                        .map(|context| context.contract_address.clone())
                        .ok_or(ivm::VMError::PermissionDenied)?;
                    let permission = Permission::from(CanInvokeContractEntrypoint {
                        contract,
                        entrypoint: entrypoint.to_owned(),
                    });
                    let instruction = if number == ivm::syscalls::SYSCALL_GRANT_CONTRACT_ENTRYPOINT
                    {
                        InstructionBox::from(Grant::account_permission(permission, account))
                    } else {
                        InstructionBox::from(Revoke::account_permission(permission, account))
                    };
                    Ok(self.queue_instruction(instruction))
                }
                ivm::syscalls::SYSCALL_CREATE_TRIGGER => {
                    let ptr = vm.register(10);
                    let spec: Json = Self::decode_tlv_json(vm, ptr)?;
                    let trigger = if let Ok(trigger) = spec.try_into_any_norito::<Trigger>() {
                        trigger
                    } else {
                        let value: json::Value = spec
                            .try_into_any_norito::<json::Value>()
                            .map_err(|_| ivm::VMError::DecodeError)?;
                        let mut map = match value {
                            json::Value::Object(map) => map,
                            _ => return Err(ivm::VMError::DecodeError),
                        };
                        let id_value = map.remove("id").ok_or(ivm::VMError::DecodeError)?;
                        let id_str = id_value.as_str().ok_or(ivm::VMError::DecodeError)?;
                        let id: TriggerId =
                            id_str.parse().map_err(|_| ivm::VMError::DecodeError)?;
                        let action_value = map.remove("action").ok_or(ivm::VMError::DecodeError)?;
                        let mut action = Self::decode_trigger_action_spec(action_value)?;
                        if action.authority.subject_id() == self.authority.subject_id() {
                            action.authority = self.authority.clone();
                        }
                        Trigger::new(id, action)
                    };
                    let instr = InstructionBox::from(Register::trigger(trigger));
                    Ok(self.queue_instruction(instr))
                }
                ivm::syscalls::SYSCALL_REMOVE_TRIGGER => {
                    let ptr = vm.register(10);
                    let name: Name = Self::decode_tlv_typed(vm, ptr, PointerType::Name)?;
                    let id = TriggerId::new(name);
                    let isi = Unregister::trigger(id);
                    let instr = InstructionBox::from(UnregisterBox::from(isi));
                    Ok(self.queue_instruction(instr))
                }
                ivm::syscalls::SYSCALL_SET_TRIGGER_ENABLED => {
                    let ptr = vm.register(10);
                    let enabled = vm.register(11) != 0;
                    let name: Name = Self::decode_tlv_typed(vm, ptr, PointerType::Name)?;
                    let id = TriggerId::new(name);
                    let key: Name = TRIGGER_ENABLED_METADATA_KEY
                        .parse()
                        .map_err(|_| ivm::VMError::DecodeError)?;
                    let isi = SetKeyValue::trigger(id, key, Json::from(enabled));
                    let instr = InstructionBox::from(SetKeyValueBox::from(isi));
                    Ok(self.queue_instruction(instr))
                }
                ivm::syscalls::SYSCALL_REGISTER_SMART_CONTRACT_CODE => {
                    let ptr = vm.register(10);
                    // Decode manifest registration request from Norito-encoded TLV bytes.
                    let tlv = vm.validate_tlv(ptr)?;
                    if tlv.type_id != PointerType::NoritoBytes {
                        return Err(ivm::VMError::NoritoInvalid);
                    }
                    let request: scode::RegisterSmartContractCode =
                        decode_canonical_norito(tlv.payload)
                            .map_err(|_| ivm::VMError::DecodeError)?;
                    let instr = InstructionBox::from(request);
                    Ok(self.queue_instruction(instr))
                }
                ivm::syscalls::SYSCALL_REGISTER_SMART_CONTRACT_BYTES => {
                    let ptr = vm.register(10);
                    let request: scode::RegisterSmartContractBytes =
                        Self::decode_tlv_typed(vm, ptr, PointerType::NoritoBytes)?;
                    let instr = InstructionBox::from(request);
                    Ok(self.queue_instruction(instr))
                }
                ivm::syscalls::SYSCALL_ACTIVATE_CONTRACT_INSTANCE => {
                    let ptr = vm.register(10);
                    let request: scode::ActivateContractInstance =
                        Self::decode_tlv_typed(vm, ptr, PointerType::NoritoBytes)?;
                    let instr = InstructionBox::from(request);
                    self.ensure_instruction_queue_allowed(&instr)?;
                    Ok(self.queue_instruction(instr))
                }
                ivm::syscalls::SYSCALL_DEACTIVATE_CONTRACT_INSTANCE => {
                    let ptr = vm.register(10);
                    let request: scode::DeactivateContractInstance =
                        Self::decode_tlv_typed(vm, ptr, PointerType::NoritoBytes)?;
                    let instr = InstructionBox::from(request);
                    self.ensure_instruction_queue_allowed(&instr)?;
                    Ok(self.queue_instruction(instr))
                }
                ivm::syscalls::SYSCALL_REMOVE_SMART_CONTRACT_BYTES => {
                    let ptr = vm.register(10);
                    let request: scode::RemoveSmartContractBytes =
                        Self::decode_tlv_typed(vm, ptr, PointerType::NoritoBytes)?;
                    let instr = InstructionBox::from(request);
                    Ok(self.queue_instruction(instr))
                }
                // ----------------- NFT (Non-fungible) ISIs -----------------
                ivm::syscalls::SYSCALL_NFT_MINT_ASSET => {
                    let nft_id_ptr = vm.register(10);
                    let owner_ptr = vm.register(11);
                    let owner: AccountId =
                        Self::decode_tlv_typed(vm, owner_ptr, PointerType::AccountId)?;
                    let nft_id: NftId = Self::decode_tlv_typed(vm, nft_id_ptr, PointerType::NftId)?;
                    let nft = Nft::new(nft_id.clone(), Metadata::default());
                    let mut gas = self.queue_instruction(InstructionBox::from(RegisterBox::from(
                        Register::nft(nft),
                    )));
                    if owner != self.authority {
                        let transfer = InstructionBox::from(TransferBox::from(Transfer::nft(
                            self.authority.clone(),
                            nft_id,
                            owner,
                        )));
                        gas = gas.saturating_add(self.queue_instruction(transfer));
                    }
                    Ok(gas)
                }
                ivm::syscalls::SYSCALL_NFT_TRANSFER_ASSET => {
                    let from_ptr = vm.register(10);
                    let nft_id_ptr = vm.register(11);
                    let to_ptr = vm.register(12);
                    let from: AccountId =
                        Self::decode_tlv_typed(vm, from_ptr, PointerType::AccountId)?;
                    let nft_id: NftId = Self::decode_tlv_typed(vm, nft_id_ptr, PointerType::NftId)?;
                    let to: AccountId = Self::decode_tlv_typed(vm, to_ptr, PointerType::AccountId)?;
                    let isi = Transfer::nft(from, nft_id, to);
                    let instr = InstructionBox::from(TransferBox::from(isi));
                    Ok(self.queue_instruction(instr))
                }
                ivm::syscalls::SYSCALL_NFT_SET_METADATA => {
                    let nft_id_ptr = vm.register(10);
                    let key_ptr = vm.register(11);
                    let value_ptr = vm.register(12);

                    let nft_id: NftId = Self::decode_tlv_typed(vm, nft_id_ptr, PointerType::NftId)?;
                    let key: Name = Self::decode_tlv_typed(vm, key_ptr, PointerType::Name)?;
                    let value: Json = Self::decode_tlv_json(vm, value_ptr)?;

                    let isi = SetKeyValue::nft(nft_id, key, value);
                    let instr = InstructionBox::from(SetKeyValueBox::from(isi));
                    Ok(self.queue_instruction(instr))
                }
                ivm::syscalls::SYSCALL_NFT_BURN_ASSET => {
                    let nft_id_ptr = vm.register(10);
                    let nft_id: NftId = Self::decode_tlv_typed(vm, nft_id_ptr, PointerType::NftId)?;
                    let isi = Unregister::nft(nft_id);
                    let instr = InstructionBox::from(UnregisterBox::from(isi));
                    Ok(self.queue_instruction(instr))
                }
                // Sample convenience: create one NFT per known account (from snapshot)
                ivm::syscalls::SYSCALL_CREATE_NFTS_FOR_ALL_USERS => {
                    let (instructions, next_sequence) = self.create_nfts_for_all_preview();
                    let exact_gas = Self::create_nfts_for_all_instructions_gas(&instructions);
                    ivm::host::preflight_reserved_syscall_gas(vm, exact_gas)?;
                    let gas = instructions.into_iter().fold(0_u64, |gas, instruction| {
                        gas.saturating_add(self.queue_instruction(instruction))
                    });
                    self.nft_seq = next_sequence;
                    debug_assert_eq!(gas.max(Self::create_nfts_for_all_gas()), exact_gas);
                    Ok(exact_gas)
                }
                // Set SmartContract execution depth parameter to x10
                ivm::syscalls::SYSCALL_SET_SMARTCONTRACT_EXECUTION_DEPTH => {
                    let depth_raw = vm.register(10);
                    // If zero, treat as no-op to avoid setting an invalid value
                    if depth_raw == 0 {
                        let gas = Self::smartcontract_depth_gas();
                        ivm::host::preflight_reserved_syscall_gas(vm, gas)?;
                        return Ok(gas);
                    }
                    // SmartContractParameter::ExecutionDepth expects a u8.
                    let depth: u8 = u8::try_from(depth_raw).unwrap_or(u8::MAX);
                    let param = Parameter::SmartContract(
                        iroha_data_model::parameter::SmartContractParameter::ExecutionDepth(depth),
                    );
                    let instr = InstructionBox::from(SetParameter::new(param));
                    let gas =
                        crate::gas::meter_instruction(&instr).max(Self::smartcontract_depth_gas());
                    ivm::host::preflight_reserved_syscall_gas(vm, gas)?;
                    let _queued_gas = self.queue_instruction(instr);
                    Ok(gas)
                }
                // Accept one of the operation-tagged instruction bridges used by Kotodama.
                ivm::syscalls::SYSCALL_SMARTCONTRACT_EXECUTE_INSTRUCTION => {
                    let operation_tag = vm.register(11);
                    if operation_tag
                        == ivm::syscalls::SMARTCONTRACT_INSTRUCTION_TAG_RECORD_SCCP_MESSAGE
                        && !self.can_record_sccp_message()
                    {
                        // Reject an unproved SCCP request before copying or decoding its attacker-
                        // controlled payload. Other operation tags retain their own typed gates.
                        return Err(ivm::VMError::PermissionDenied);
                    }
                    let ib = Self::decode_opaque_instruction(vm)?;
                    self.ensure_instruction_queue_allowed(&ib)?;
                    let any_ref = ib.as_any();
                    match operation_tag {
                        ivm::syscalls::SMARTCONTRACT_INSTRUCTION_TAG_SUBMIT_BALLOT => {
                            let sb = any_ref
                                .downcast_ref::<DMZk::SubmitBallot>()
                                .ok_or(ivm::VMError::PermissionDenied)?;
                            let mut proof = sb.ballot_proof.clone();
                            let pending_hash = if proof.envelope_hash.is_none() {
                                self.zk_last_env_hash_ballot.front().copied()
                            } else {
                                None
                            };
                            if let Some(hash) = pending_hash {
                                proof.envelope_hash = Some(hash);
                            }
                            let instruction = InstructionBox::from(DMZk::SubmitBallot {
                                election_id: sb.election_id.clone(),
                                ciphertext: sb.ciphertext.clone(),
                                ballot_proof: proof,
                                nullifier: sb.nullifier,
                            });
                            let gas = crate::gas::meter_instruction(&instruction);
                            ivm::host::preflight_reserved_syscall_gas(vm, gas)?;
                            if pending_hash.is_some() {
                                debug_assert_eq!(
                                    Arc::make_mut(&mut self.zk_last_env_hash_ballot).pop_front(),
                                    pending_hash
                                );
                            }
                            let queued_gas = self.queue_instruction(instruction);
                            debug_assert_eq!(queued_gas, gas);
                            Ok(gas)
                        }
                        ivm::syscalls::SMARTCONTRACT_INSTRUCTION_TAG_UNSHIELD => {
                            let unshield = any_ref
                                .downcast_ref::<DMZk::Unshield>()
                                .ok_or(ivm::VMError::PermissionDenied)?;
                            let mut proof = unshield.proof.clone();
                            let pending_hash = if proof.envelope_hash.is_none() {
                                self.zk_last_env_hash_unshield.front().copied()
                            } else {
                                None
                            };
                            if let Some(hash) = pending_hash {
                                proof.envelope_hash = Some(hash);
                            }
                            let instruction = InstructionBox::from(DMZk::Unshield {
                                asset: unshield.asset.clone(),
                                to: unshield.to.clone(),
                                public_amount: unshield.public_amount().clone(),
                                inputs: unshield.inputs.clone(),
                                outputs: unshield.outputs.clone(),
                                proof,
                                root_hint: unshield.root_hint,
                            });
                            let gas = crate::gas::meter_instruction(&instruction);
                            ivm::host::preflight_reserved_syscall_gas(vm, gas)?;
                            if pending_hash.is_some() {
                                debug_assert_eq!(
                                    Arc::make_mut(&mut self.zk_last_env_hash_unshield).pop_front(),
                                    pending_hash
                                );
                            }
                            let queued_gas = self.queue_instruction(instruction);
                            debug_assert_eq!(queued_gas, gas);
                            Ok(gas)
                        }
                        ivm::syscalls::SMARTCONTRACT_INSTRUCTION_TAG_RECORD_SCCP_MESSAGE => {
                            any_ref
                                .downcast_ref::<iroha_data_model::isi::bridge::RecordSccpMessage>()
                                .ok_or(ivm::VMError::PermissionDenied)?;
                            // The host capability above proves that this is the authenticated root
                            // contract frame of an IvmProved derivation or replay. Overlay admission
                            // independently verifies and scopes the resulting proof authority while
                            // applying the standard ISI.
                            self.queue_instruction_after_preflight(vm, ib)
                        }
                        _ => Err(ivm::VMError::PermissionDenied),
                    }
                }
                ivm::syscalls::SYSCALL_SMARTCONTRACT_EXECUTE_QUERY
                | ivm::syscalls::SYSCALL_QUERY_EXECUTE_NORITO => {
                    let ptr = vm.register(10);
                    let request: QueryRequest =
                        Self::decode_tlv_typed(vm, ptr, PointerType::NoritoBytes)?;
                    let gas_remaining = vm.remaining_gas();
                    let gas_ctx = QueryGasContext::from_request(&request);
                    let Some(state_ref) = self.query_state.get() else {
                        return Err(ivm::VMError::NotImplemented { syscall: number });
                    };
                    let budget = Self::query_execution_budget(&gas_ctx, gas_remaining)?;
                    if matches!(request, QueryRequest::Singular(_)) && budget.max_items() == 0 {
                        return Err(ivm::VMError::OutOfGas);
                    }
                    let query_result = state_ref.execute_query_with_budget(
                        &self.authority,
                        request,
                        Some(budget),
                    )?;
                    let response = query_result.response;
                    let processed_items = query_result.processed_items;
                    let gas = Self::query_gas_cost(
                        &gas_ctx,
                        processed_items,
                        query_result.processed_bytes,
                    );
                    ivm::host::preflight_reserved_syscall_gas(vm, gas)?;
                    if gas > gas_remaining {
                        return Err(ivm::VMError::OutOfGas);
                    }
                    let response_bytes = Self::encode_norito_payload(&response)
                        .map_err(|_| ivm::VMError::DecodeError)?;
                    let payload_len = Self::len_to_u32(response_bytes.len())?;
                    let mut out = Vec::with_capacity(7 + response_bytes.len() + Hash::LENGTH);
                    out.extend_from_slice(&(PointerType::NoritoBytes as u16).to_be_bytes());
                    out.push(1);
                    out.extend_from_slice(&payload_len.to_be_bytes());
                    out.extend_from_slice(&response_bytes);
                    let h: [u8; Hash::LENGTH] = Hash::new(&response_bytes).into();
                    out.extend_from_slice(&h);
                    let p = vm.alloc_host_tlv(&out)?;
                    vm.set_register(10, p);
                    Ok(gas)
                }
                ivm::syscalls::SYSCALL_SUBSCRIPTION_BILL => {
                    self.stage_queued_syscall(vm, Self::subscription_bill)
                }
                ivm::syscalls::SYSCALL_SUBSCRIPTION_RECORD_USAGE => {
                    self.stage_queued_syscall(vm, Self::subscription_record_usage)
                }
                ivm::syscalls::SYSCALL_RESOLVE_ACCOUNT_ALIAS => {
                    let gas_remaining = vm.remaining_gas();
                    let alias_ptr = vm.register(10);
                    let alias_bytes = Self::decode_tlv_blob(vm, alias_ptr)?;
                    let alias_literal =
                        String::from_utf8(alias_bytes).map_err(|_| ivm::VMError::DecodeError)?;
                    let gas_ctx = QueryGasContext::singular();
                    let Some(state_ref) = self.query_state.get() else {
                        return Err(ivm::VMError::NotImplemented { syscall: number });
                    };
                    if Self::query_execution_budget(&gas_ctx, gas_remaining)?.max_items() == 0 {
                        return Err(ivm::VMError::OutOfGas);
                    }
                    let account_id =
                        state_ref.resolve_account_alias(&self.authority, &alias_literal)?;
                    let payload = Self::encode_norito_payload(&account_id)?;
                    let payload_len_u64 = u64::try_from(payload.len()).unwrap_or(u64::MAX);
                    let gas = Self::query_gas_cost(&gas_ctx, 1, payload_len_u64);
                    ivm::host::preflight_reserved_syscall_gas(vm, gas)?;
                    if gas > gas_remaining {
                        return Err(ivm::VMError::OutOfGas);
                    }
                    let payload_len = Self::len_to_u32(payload.len())?;
                    let mut out = Vec::with_capacity(7 + payload.len() + Hash::LENGTH);
                    out.extend_from_slice(&(PointerType::AccountId as u16).to_be_bytes());
                    out.push(1);
                    out.extend_from_slice(&payload_len.to_be_bytes());
                    out.extend_from_slice(&payload);
                    let h: [u8; Hash::LENGTH] = Hash::new(&payload).into();
                    out.extend_from_slice(&h);
                    let p = vm.alloc_host_tlv(&out)?;
                    vm.set_register(10, p);
                    Ok(gas)
                }
                ivm::syscalls::SYSCALL_GET_ACCOUNT_BALANCE => {
                    let account_ptr = vm.register(10);
                    let asset_def_ptr = vm.register(11);
                    let account: AccountId =
                        Self::decode_tlv_typed(vm, account_ptr, PointerType::AccountId)?;
                    let asset_def: AssetDefinitionId =
                        Self::decode_tlv_typed(vm, asset_def_ptr, PointerType::AssetDefinitionId)?;
                    let asset_id = AssetId::of(asset_def, account);
                    let request =
                        QueryRequest::Singular(SingularQueryBox::FindAssetById(FindAssetById {
                            id: asset_id,
                        }));
                    self.execute_singular_query_payload_as(
                        vm,
                        number,
                        PointerType::Quantity,
                        request,
                        |output| match output {
                            SingularQueryOutputBox::Asset(asset) => {
                                Self::encode_amount_payload(asset.value())
                            }
                            _ => Err(ivm::VMError::DecodeError),
                        },
                    )
                }
                ivm::syscalls::SYSCALL_GET_PUBLIC_INPUT => {
                    let name_ptr = vm.register(10);
                    let tlv = Self::expect_tlv(vm, name_ptr, PointerType::Name)?;
                    let name = Self::decode_name_payload(tlv.payload)?;
                    if name.as_ref() == TRIGGER_EVENT_PUBLIC_INPUT_KEY {
                        self.prepared_argument_record_pointer = None;
                        if let Some(record) = self.entrypoint_argument_record.as_ref() {
                            if !is_type_allowed_for_policy(
                                vm.syscall_policy(),
                                PointerType::NoritoBytes,
                            ) {
                                return Err(ivm::VMError::AbiTypeNotAllowed {
                                    abi: vm.abi_version(),
                                    type_id: PointerType::NoritoBytes as u16,
                                });
                            }
                            let guest_binding = record.binding_bytes().as_slice();
                            let bytes = u64::try_from(guest_binding.len()).unwrap_or(u64::MAX);
                            let gas = PUBLIC_INPUT_GAS_BASE_DEFAULT.saturating_add(
                                PUBLIC_INPUT_GAS_PER_BYTE_DEFAULT.saturating_mul(bytes),
                            );
                            ivm::host::preflight_reserved_syscall_gas(vm, gas)?;
                            let ptr = Self::alloc_norito_bytes(vm, guest_binding)?;
                            vm.set_register(10, ptr);
                            self.prepared_argument_record_pointer = Some(ptr);
                            return Ok(gas);
                        }
                        let Some(args) = self.args.as_ref() else {
                            return Err(ivm::VMError::PermissionDenied);
                        };
                        if !is_type_allowed_for_policy(vm.syscall_policy(), PointerType::Json) {
                            return Err(ivm::VMError::AbiTypeNotAllowed {
                                abi: vm.abi_version(),
                                type_id: PointerType::Json as u16,
                            });
                        }
                        let payload = Self::encode_norito_payload(args)?;
                        let payload_len = Self::len_to_u32(payload.len())?;
                        let mut out = Vec::with_capacity(7 + payload.len() + Hash::LENGTH);
                        out.extend_from_slice(&(PointerType::Json as u16).to_be_bytes());
                        out.push(1);
                        out.extend_from_slice(&payload_len.to_be_bytes());
                        out.extend_from_slice(&payload);
                        let h: [u8; Hash::LENGTH] = Hash::new(&payload).into();
                        out.extend_from_slice(&h);
                        let bytes = u64::try_from(out.len()).unwrap_or(u64::MAX);
                        let gas = PUBLIC_INPUT_GAS_BASE_DEFAULT.saturating_add(
                            PUBLIC_INPUT_GAS_PER_BYTE_DEFAULT.saturating_mul(bytes),
                        );
                        ivm::host::preflight_reserved_syscall_gas(vm, gas)?;
                        let ptr = vm.alloc_host_tlv(&out)?;
                        vm.set_register(10, ptr);
                        return Ok(gas);
                    }
                    let Some(record) = self.public_inputs.get(&name) else {
                        return Err(ivm::VMError::PermissionDenied);
                    };
                    if !is_type_allowed_for_policy(vm.syscall_policy(), record.type_id) {
                        return Err(ivm::VMError::AbiTypeNotAllowed {
                            abi: vm.abi_version(),
                            type_id: record.type_id as u16,
                        });
                    }
                    let gas = record.gas_cost();
                    ivm::host::preflight_reserved_syscall_gas(vm, gas)?;
                    let ptr = vm.alloc_host_tlv(&record.tlv)?;
                    vm.set_register(10, ptr);
                    Ok(gas)
                }
                // ZK verify syscalls are handled here so CoreHost can enforce VK binding
                // and run full backend verification before arming ISI latches.
                ivm::syscalls::SYSCALL_ZK_VERIFY_TRANSFER => {
                    // Capture TLV payload hash (envelope hash) and verify the bound proof.
                    let ptr = vm.register(10);
                    let tlv = vm.validate_tlv(ptr)?;
                    if tlv.type_id != PointerType::NoritoBytes {
                        return Err(ivm::VMError::NoritoInvalid);
                    }
                    let (envelope, gas) = self.decode_metered_zk_envelope(vm, tlv.payload)?;
                    let envelope = match envelope {
                        Ok(envelope) => envelope,
                        Err(code) => {
                            vm.set_register(10, 0);
                            vm.set_register(11, code);
                            return Ok(gas);
                        }
                    };
                    let env_hash: [u8; 32] = Hash::new(tlv.payload).into();
                    let ok = match self.verify_bound_envelope(envelope, tlv.payload, "transfer") {
                        Ok(ok) => ok,
                        Err(code) => {
                            vm.set_register(10, 0);
                            vm.set_register(11, code);
                            return Ok(gas);
                        }
                    };
                    vm.set_register(10, u64::from(ok));
                    vm.set_register(11, if ok { 0 } else { ivm::host::ERR_VERIFY });
                    if ok {
                        Arc::make_mut(&mut self.zk_verified_transfer).push_back(env_hash);
                        Arc::make_mut(&mut self.zk_last_env_hash_transfer).push_back(env_hash);
                    }
                    Ok(gas)
                }
                ivm::syscalls::SYSCALL_ZK_VERIFY_UNSHIELD => {
                    let ptr = vm.register(10);
                    let tlv = vm.validate_tlv(ptr)?;
                    if tlv.type_id != PointerType::NoritoBytes {
                        return Err(ivm::VMError::NoritoInvalid);
                    }
                    let (envelope, gas) = self.decode_metered_zk_envelope(vm, tlv.payload)?;
                    let envelope = match envelope {
                        Ok(envelope) => envelope,
                        Err(code) => {
                            vm.set_register(10, 0);
                            vm.set_register(11, code);
                            return Ok(gas);
                        }
                    };
                    let env_hash: [u8; 32] = Hash::new(tlv.payload).into();
                    let ok = match self.verify_bound_envelope(envelope, tlv.payload, "unshield") {
                        Ok(ok) => ok,
                        Err(code) => {
                            vm.set_register(10, 0);
                            vm.set_register(11, code);
                            return Ok(gas);
                        }
                    };
                    vm.set_register(10, u64::from(ok));
                    vm.set_register(11, if ok { 0 } else { ivm::host::ERR_VERIFY });
                    if ok {
                        Arc::make_mut(&mut self.zk_verified_unshield).push_back(env_hash);
                        Arc::make_mut(&mut self.zk_last_env_hash_unshield).push_back(env_hash);
                    }
                    Ok(gas)
                }
                ivm::syscalls::SYSCALL_ZK_VOTE_VERIFY_BALLOT => {
                    let ptr = vm.register(10);
                    let tlv = vm.validate_tlv(ptr)?;
                    if tlv.type_id != PointerType::NoritoBytes {
                        return Err(ivm::VMError::NoritoInvalid);
                    }
                    let (envelope, gas) = self.decode_metered_zk_envelope(vm, tlv.payload)?;
                    let envelope = match envelope {
                        Ok(envelope) => envelope,
                        Err(code) => {
                            vm.set_register(10, 0);
                            vm.set_register(11, code);
                            return Ok(gas);
                        }
                    };
                    let env_hash: [u8; 32] = Hash::new(tlv.payload).into();
                    let ok = match self.verify_bound_envelope(envelope, tlv.payload, "ballot") {
                        Ok(ok) => ok,
                        Err(code) => {
                            vm.set_register(10, 0);
                            vm.set_register(11, code);
                            return Ok(gas);
                        }
                    };
                    vm.set_register(10, u64::from(ok));
                    vm.set_register(11, if ok { 0 } else { ivm::host::ERR_VERIFY });
                    if ok {
                        Arc::make_mut(&mut self.zk_verified_ballot).push_back(env_hash);
                        Arc::make_mut(&mut self.zk_last_env_hash_ballot).push_back(env_hash);
                    }
                    Ok(gas)
                }
                ivm::syscalls::SYSCALL_ZK_VOTE_VERIFY_TALLY => {
                    let ptr = vm.register(10);
                    let tlv = vm.validate_tlv(ptr)?;
                    if tlv.type_id != PointerType::NoritoBytes {
                        return Err(ivm::VMError::NoritoInvalid);
                    }
                    let (envelope, gas) = self.decode_metered_zk_envelope(vm, tlv.payload)?;
                    let envelope = match envelope {
                        Ok(envelope) => envelope,
                        Err(code) => {
                            vm.set_register(10, 0);
                            vm.set_register(11, code);
                            return Ok(gas);
                        }
                    };
                    let env_hash: [u8; 32] = Hash::new(tlv.payload).into();
                    let ok = match self.verify_bound_envelope(envelope, tlv.payload, "tally") {
                        Ok(ok) => ok,
                        Err(code) => {
                            vm.set_register(10, 0);
                            vm.set_register(11, code);
                            return Ok(gas);
                        }
                    };
                    vm.set_register(10, u64::from(ok));
                    vm.set_register(11, if ok { 0 } else { ivm::host::ERR_VERIFY });
                    if ok {
                        Arc::make_mut(&mut self.zk_verified_tally).push_back(env_hash);
                        Arc::make_mut(&mut self.zk_last_env_hash_tally).push_back(env_hash);
                    }
                    Ok(gas)
                }
                ivm::syscalls::SYSCALL_VERIFY_PROOF => {
                    let ptr = vm.register(10);
                    let tlv = vm.validate_tlv(ptr)?;
                    if tlv.type_id != PointerType::NoritoBytes {
                        return Err(ivm::VMError::NoritoInvalid);
                    }
                    let (envelope, gas) = self.decode_metered_zk_envelope(vm, tlv.payload)?;
                    let envelope = match envelope {
                        Ok(envelope) => envelope,
                        Err(code) => {
                            vm.set_register(10, 0);
                            vm.set_register(11, code);
                            return Ok(gas);
                        }
                    };
                    let ok = match self.verify_any_namespace_envelope(envelope, tlv.payload) {
                        Ok(ok) => ok,
                        Err(code) => {
                            vm.set_register(10, 0);
                            vm.set_register(11, code);
                            return Ok(gas);
                        }
                    };
                    vm.set_register(10, u64::from(ok));
                    vm.set_register(11, if ok { 0 } else { ivm::host::ERR_VERIFY });
                    Ok(gas)
                }
                ivm::syscalls::SYSCALL_ZK_VERIFY_BATCH => {
                    let ptr = vm.register(10);
                    let tlv = vm.validate_tlv(ptr)?;
                    if tlv.type_id != PointerType::NoritoBytes {
                        return Err(ivm::VMError::NoritoInvalid);
                    }
                    if u64::try_from(tlv.payload.len()).unwrap_or(u64::MAX)
                        > self.zk_gas_schedule.max_payload_bytes
                    {
                        return Err(ivm::VMError::NoritoInvalid);
                    }
                    let quote = ivm::host::quote_zk_batch_at(vm, ptr, self.zk_gas_schedule)?;
                    ivm::host::preflight_reserved_syscall_gas(vm, quote.gas)?;
                    let max_items = usize::try_from(self.halo2_config.verifier_max_batch)
                        .unwrap_or(usize::MAX)
                        .min(
                            usize::try_from(self.zk_gas_schedule.max_batch_proofs)
                                .unwrap_or(usize::MAX),
                        );
                    let envs = match ivm::host::decode_canonical_zk_batch(tlv.payload, max_items) {
                        Ok(envs) => envs,
                        Err(status) => {
                            vm.set_register(10, 0);
                            vm.set_register(11, status);
                            vm.set_register(12, u64::MAX);
                            return Ok(quote.gas);
                        }
                    };
                    let public_input_count = envs.iter().fold(0_u64, |total, env| {
                        total.saturating_add(
                            self.zk_gas_schedule
                                .public_input_count(env.public_inputs.len()),
                        )
                    });
                    let gas = self.zk_gas_schedule.actual_batch_gas(
                        envs.len(),
                        tlv.payload.len(),
                        public_input_count,
                    );
                    ivm::host::preflight_reserved_syscall_gas(vm, gas)?;
                    let guardrails = self.zk_verify_guardrails();

                    let mut statuses: Vec<u8> = Vec::with_capacity(envs.len());
                    let mut first_error: Option<u64> = None;
                    for env in envs {
                        let mut status = 0u8;
                        let payload = if let Ok(bytes) = Self::encode_norito_payload(&env) {
                            bytes
                        } else {
                            first_error.get_or_insert(ivm::host::ERR_DECODE);
                            statuses.push(status);
                            continue;
                        };
                        let (_env, prepared) = match self
                            .enforce_zk_envelope_any_namespace_value(env, payload.len())
                        {
                            Ok(v) => v,
                            Err(code) => {
                                first_error.get_or_insert(code);
                                statuses.push(status);
                                continue;
                            }
                        };
                        let Some(vk_box) = prepared.record.key.as_ref() else {
                            first_error.get_or_insert(ivm::host::ERR_VK_MISSING);
                            statuses.push(status);
                            continue;
                        };
                        let backend_label = prepared.backend_label.as_ref();
                        let proof = ProofBox::new(backend_label.into(), payload);
                        let report = crate::zk::verify_backend_with_timing_guardrails(
                            backend_label,
                            &proof,
                            Some(vk_box),
                            guardrails,
                        );
                        status = u8::from(report.ok);
                        if !report.ok {
                            first_error.get_or_insert(ivm::host::ERR_VERIFY);
                        }
                        statuses.push(status);
                    }

                    if statuses.is_empty() {
                        vm.set_register(10, 0);
                        vm.set_register(11, ivm::host::ERR_DECODE);
                        return Ok(gas);
                    }

                    let body = Self::encode_norito_payload(&statuses)
                        .map_err(|_| ivm::VMError::metered(gas, ivm::VMError::NoritoInvalid))?;
                    let output_bytes = 7_usize
                        .saturating_add(body.len())
                        .saturating_add(iroha_crypto::Hash::LENGTH);
                    if u64::try_from(output_bytes).unwrap_or(u64::MAX)
                        != self.zk_gas_schedule.batch_output_bytes(statuses.len())
                    {
                        return Err(ivm::VMError::metered(gas, ivm::VMError::NoritoInvalid));
                    }
                    let mut out = Vec::with_capacity(output_bytes);
                    out.extend_from_slice(&(PointerType::NoritoBytes as u16).to_be_bytes());
                    out.push(1);
                    out.extend_from_slice(
                        &u32::try_from(body.len()).unwrap_or(u32::MAX).to_be_bytes(),
                    );
                    out.extend_from_slice(&body);
                    let h: [u8; 32] = iroha_crypto::Hash::new(&body).into();
                    out.extend_from_slice(&h);
                    let p = vm.alloc_host_tlv(&out)?;
                    vm.set_register(10, p);
                    if let Some((idx, _)) = statuses.iter().enumerate().find(|(_, s)| **s == 0) {
                        vm.set_register(12, idx as u64);
                    } else {
                        vm.set_register(12, u64::MAX);
                    }
                    if let Some(code) = first_error {
                        vm.set_register(11, code);
                    } else {
                        vm.set_register(11, 0);
                    }
                    Ok(gas)
                }
                // ZK roots read: build response from snapshot and return TLV pointer in r10
                ivm::syscalls::SYSCALL_ZK_ROOTS_GET => {
                    let ptr = vm.register(10);
                    let req_tlv = Self::expect_tlv(vm, ptr, PointerType::NoritoBytes)?;
                    let input_len = req_tlv.payload.len();
                    let req: ivm::zk_verify::RootsGetRequest =
                        decode_canonical_norito(req_tlv.payload)
                            .map_err(|_| ivm::VMError::NoritoInvalid)?;
                    let resp = self.roots_get_response(&req)?;
                    let body = Self::encode_norito_payload(&resp)?;
                    let gas = Self::state_query_gas(input_len.saturating_add(body.len()));
                    ivm::host::preflight_reserved_syscall_gas(vm, gas)?;
                    let body_len = Self::len_to_u32(body.len())?;
                    let mut out = Vec::with_capacity(7 + body.len() + 32);
                    out.extend_from_slice(&(PointerType::NoritoBytes as u16).to_be_bytes());
                    out.push(1);
                    out.extend_from_slice(&body_len.to_be_bytes());
                    out.extend_from_slice(&body);
                    let h: [u8; 32] = iroha_crypto::Hash::new(&body).into();
                    out.extend_from_slice(&h);
                    let p = vm.alloc_host_tlv(&out)?;
                    vm.set_register(10, p);
                    Ok(gas)
                }
                // ZK vote tally read: respond from elections snapshot
                ivm::syscalls::SYSCALL_ZK_VOTE_GET_TALLY => {
                    let ptr = vm.register(10);
                    let req_tlv = Self::expect_tlv(vm, ptr, PointerType::NoritoBytes)?;
                    let input_len = req_tlv.payload.len();
                    let req: ivm::zk_verify::VoteGetTallyRequest =
                        decode_canonical_norito(req_tlv.payload)
                            .map_err(|_| ivm::VMError::NoritoInvalid)?;
                    let resp = self.vote_get_tally_response(&req)?;
                    let body = Self::encode_norito_payload(&resp)?;
                    let gas = Self::state_query_gas(input_len.saturating_add(body.len()));
                    ivm::host::preflight_reserved_syscall_gas(vm, gas)?;
                    let body_len = Self::len_to_u32(body.len())?;
                    let mut out = Vec::with_capacity(7 + body.len() + 32);
                    out.extend_from_slice(&(PointerType::NoritoBytes as u16).to_be_bytes());
                    out.push(1);
                    out.extend_from_slice(&body_len.to_be_bytes());
                    out.extend_from_slice(&body);
                    let h: [u8; 32] = iroha_crypto::Hash::new(&body).into();
                    out.extend_from_slice(&h);
                    let p = vm.alloc_host_tlv(&out)?;
                    vm.set_register(10, p);
                    Ok(gas)
                }
                ivm::syscalls::SYSCALL_VRF_EPOCH_SEED => {
                    use ivm::vrf::VrfEpochSeedRequest;

                    const OK: u64 = 0;
                    const ERR_TYPE: u64 = 1;
                    const ERR_DECODE: u64 = 2;
                    const ERR_OOM: u64 = 3;

                    let ptr = vm.register(10);
                    let tlv = vm.validate_tlv(ptr)?;
                    let input_len = tlv.payload.len();
                    let gas = Self::state_query_gas(input_len);
                    if tlv.type_id != PointerType::NoritoBytes {
                        ivm::host::preflight_reserved_syscall_gas(vm, gas)?;
                        vm.set_register(10, 0);
                        vm.set_register(11, ERR_TYPE);
                        return Ok(gas);
                    }
                    let req: VrfEpochSeedRequest = match decode_canonical_norito(tlv.payload) {
                        Ok(req) => req,
                        Err(_) => {
                            ivm::host::preflight_reserved_syscall_gas(vm, gas)?;
                            vm.set_register(10, 0);
                            vm.set_register(11, ERR_DECODE);
                            return Ok(gas);
                        }
                    };

                    let resp = self.vrf_epoch_seed_response(&req);
                    let body = Self::encode_norito_payload(&resp)?;
                    let gas = Self::state_query_gas(input_len.saturating_add(body.len()));
                    ivm::host::preflight_reserved_syscall_gas(vm, gas)?;
                    let body_len = Self::len_to_u32(body.len())?;
                    let mut out = Vec::with_capacity(7 + body.len() + 32);
                    out.extend_from_slice(&(PointerType::NoritoBytes as u16).to_be_bytes());
                    out.push(1);
                    out.extend_from_slice(&body_len.to_be_bytes());
                    out.extend_from_slice(&body);
                    let h: [u8; 32] = iroha_crypto::Hash::new(&body).into();
                    out.extend_from_slice(&h);
                    match vm.alloc_host_tlv(&out) {
                        Ok(p) => {
                            vm.set_register(10, p);
                            vm.set_register(11, OK);
                        }
                        Err(_) => {
                            vm.set_register(10, 0);
                            vm.set_register(11, ERR_OOM);
                        }
                    }
                    Ok(gas)
                }
                ivm::syscalls::SYSCALL_SORACLOUD_READ_COMMITTED_STATE
                | ivm::syscalls::SYSCALL_SORACLOUD_EMIT_STATE_MUTATION
                | ivm::syscalls::SYSCALL_SORACLOUD_EMIT_MAILBOX_MESSAGE
                | ivm::syscalls::SYSCALL_SORACLOUD_APPEND_JOURNAL
                | ivm::syscalls::SYSCALL_SORACLOUD_PUBLISH_CHECKPOINT
                | ivm::syscalls::SYSCALL_SORACLOUD_READ_SECRET
                | ivm::syscalls::SYSCALL_SORACLOUD_READ_CREDENTIAL
                | ivm::syscalls::SYSCALL_SORACLOUD_EGRESS_FETCH
                | ivm::syscalls::SYSCALL_SORACLOUD_READ_CONFIG
                | ivm::syscalls::SYSCALL_SORACLOUD_READ_SECRET_ENVELOPE => {
                    Self::reject_soracloud_syscall(vm, number)
                }
                // SM helper syscalls are gated by crypto configuration and forwarded to DefaultHost.
                ivm::syscalls::SYSCALL_SM3_HASH
                | ivm::syscalls::SYSCALL_SM2_VERIFY
                | ivm::syscalls::SYSCALL_SM4_GCM_SEAL
                | ivm::syscalls::SYSCALL_SM4_GCM_OPEN
                | ivm::syscalls::SYSCALL_SM4_CCM_SEAL
                | ivm::syscalls::SYSCALL_SM4_CCM_OPEN => {
                    if !self.crypto.sm_helpers_enabled() {
                        return Err(ivm::VMError::PermissionDenied);
                    }
                    let result = self.default.syscall(number, vm);
                    #[cfg(feature = "telemetry")]
                    if let Some(telemetry) = self.telemetry.as_ref() {
                        Self::record_sm_syscall(telemetry, number, &result);
                    }
                    result
                }
                // Durable state syscalls backed by WSV.
                ivm::syscalls::SYSCALL_STATE_GET => {
                    let (path, path_len) = self.decode_durable_state_path(vm, vm.register(10))?;
                    Self::ensure_contract_state_read_allowed(&path)?;
                    let key = self
                        .scoped_durable_state_path(&path)?
                        .unwrap_or_else(|| path.clone());
                    if let Some(entry) = self.durable_state_overlay.get(&key) {
                        match entry {
                            Some(stored) => {
                                let len = Self::durable_state_value_payload_len(stored)?;
                                let gas = ivm::host::state_value_gas(path_len, len);
                                ivm::host::preflight_reserved_syscall_gas(vm, gas)?;
                                ivm::host::validate_declared_state_value_payload(
                                    vm, &path, stored,
                                )?;
                                let stored = stored.clone();
                                self.log_state_read_key(path.as_ref());
                                Self::load_state_value(vm, &stored)?;
                                return Ok(gas);
                            }
                            None => {
                                let gas = ivm::host::state_path_gas(path_len);
                                ivm::host::preflight_reserved_syscall_gas(vm, gas)?;
                                self.log_state_read_key(path.as_ref());
                                vm.set_register(10, 0);
                                return Ok(gas);
                            }
                        }
                    }
                    if let Some(len) = self.durable_state_base_or_live_value_len(&key)? {
                        let gas = ivm::host::state_value_gas(path_len, len);
                        ivm::host::preflight_reserved_syscall_gas(vm, gas)?;
                        let stored = self
                            .durable_state_base_or_live_get(&key)
                            .ok_or(ivm::VMError::DecodeError)?;
                        ivm::host::validate_declared_state_value_payload(
                            vm,
                            &path,
                            stored.as_ref(),
                        )?;
                        let stored = stored.into_owned();
                        self.log_state_read_key(path.as_ref());
                        Self::load_state_value(vm, &stored)?;
                        Ok(gas)
                    } else {
                        let gas = ivm::host::state_path_gas(path_len);
                        ivm::host::preflight_reserved_syscall_gas(vm, gas)?;
                        self.log_state_read_key(path.as_ref());
                        vm.set_register(10, 0);
                        Ok(gas)
                    }
                }
                ivm::syscalls::SYSCALL_STATE_SET => {
                    let path_ptr = vm.register(10);
                    let val_ptr = vm.register(11);
                    let (path, path_len) = self.decode_durable_state_path_payload(vm, path_ptr)?;
                    Self::ensure_contract_state_write_allowed(&path)?;
                    let key = self
                        .scoped_durable_state_path(&path)?
                        .unwrap_or_else(|| path.clone());
                    if crate::validation_fee::is_validation_fee_credit_state_key(&key) {
                        return Err(ivm::VMError::PermissionDenied);
                    }
                    ivm::host::validate_declared_state_path(vm, &path)?;
                    let val_tlv = Self::expect_tlv(vm, val_ptr, PointerType::NoritoBytes)?;
                    ivm::host::validate_state_value_payload_len(val_tlv.payload.len())?;
                    ivm::host::validate_declared_state_value_payload(vm, &path, val_tlv.payload)?;
                    let gas = ivm::host::state_value_gas(path_len, val_tlv.payload.len());
                    if !self.try_reserve_durable_state_update(&key, val_tlv.payload.len()) {
                        return Ok(gas);
                    }
                    let stored = val_tlv.payload.to_vec();
                    self.stage_durable_state_update(key, Some(stored));
                    self.log_state_write_key(path.as_ref());
                    Ok(gas)
                }
                ivm::syscalls::SYSCALL_STATE_DEL => {
                    let (path, path_len) =
                        self.decode_durable_state_path_payload(vm, vm.register(10))?;
                    Self::ensure_contract_state_write_allowed(&path)?;
                    let scoped_path = self.scoped_durable_state_path(&path)?;
                    let key = scoped_path.unwrap_or_else(|| path.clone());
                    let effective_path = &key;
                    if crate::validation_fee::is_validation_fee_credit_state_key(effective_path) {
                        return Err(ivm::VMError::PermissionDenied);
                    }
                    ivm::host::validate_declared_state_path(vm, &path)?;
                    let gas = ivm::host::state_path_gas(path_len);
                    if !self.try_reserve_durable_state_update(&key, 0) {
                        return Ok(gas);
                    }
                    self.stage_durable_state_update(key, None);
                    self.log_state_write_key(path.as_ref());
                    Ok(gas)
                }
                ivm::syscalls::SYSCALL_STATE_KEYS => {
                    let offset = vm.register(11);
                    let limit = vm.register(12);
                    if limit > ivm::syscalls::STATE_KEYS_MAX_ITEMS {
                        return Err(ivm::VMError::NoritoInvalid);
                    }
                    let (prefix, path_len) =
                        self.decode_durable_state_scan_path(vm, vm.register(10))?;
                    let (selected, total, scan_work_gas) =
                        self.collect_durable_state_keys(vm, &prefix, path_len, offset, limit)?;
                    ivm::host::preflight_reserved_state_keys_page(
                        vm,
                        &selected,
                        scan_work_gas,
                        0,
                        u64::try_from(selected.len()).unwrap_or(u64::MAX),
                    )?;
                    self.log_state_read_key(prefix.as_ref());
                    let payload = Self::encode_norito_payload(&selected)?;
                    let gas = ivm::host::STATE_QUERY_GAS_BASE
                        .saturating_add(scan_work_gas)
                        .saturating_add(u64::try_from(payload.len()).unwrap_or(u64::MAX));
                    ivm::host::preflight_reserved_syscall_gas(vm, gas)?;
                    let ptr = Self::alloc_norito_bytes(vm, &payload)?;
                    vm.set_register(10, ptr);
                    vm.set_register(11, total);
                    vm.set_register(12, u64::try_from(selected.len()).unwrap_or(u64::MAX));
                    Ok(gas)
                }
                ivm::syscalls::SYSCALL_STATE_HAS => {
                    let (path, path_len) = self.decode_durable_state_path(vm, vm.register(10))?;
                    Self::ensure_contract_state_read_allowed(&path)?;
                    let present = self.durable_state_key_present(&path)?;
                    self.log_state_read_key(path.as_ref());
                    vm.set_register(10, u64::from(present));
                    Ok(ivm::host::state_path_gas(path_len))
                }
                ivm::syscalls::SYSCALL_STATE_LEN => {
                    let (path, path_len) = self.decode_durable_state_path(vm, vm.register(10))?;
                    Self::ensure_contract_state_read_allowed(&path)?;
                    let gas = ivm::host::state_path_gas(path_len);
                    if let Some(len) = self.durable_state_value_len(&path)? {
                        ivm::host::preflight_reserved_syscall_gas(vm, gas)?;
                        self.log_state_read_key(path.as_ref());
                        vm.set_register(10, u64::try_from(len).unwrap_or(u64::MAX));
                        vm.set_register(11, 1);
                        Ok(gas)
                    } else {
                        ivm::host::preflight_reserved_syscall_gas(vm, gas)?;
                        self.log_state_read_key(path.as_ref());
                        vm.set_register(10, 0);
                        vm.set_register(11, 0);
                        Ok(gas)
                    }
                }
                ivm::syscalls::SYSCALL_STATE_COUNT => {
                    let (prefix, path_len) =
                        self.decode_durable_state_scan_path(vm, vm.register(10))?;
                    let (_, total, scan_work_gas) =
                        self.collect_durable_state_keys(vm, &prefix, path_len, u64::MAX, 0)?;
                    let gas = ivm::host::STATE_QUERY_GAS_BASE.saturating_add(scan_work_gas);
                    ivm::host::preflight_reserved_syscall_gas(vm, gas)?;
                    self.log_state_read_key(prefix.as_ref());
                    vm.set_register(10, total);
                    Ok(gas)
                }
                ivm::syscalls::SYSCALL_DECODE_ARGUMENT_RECORD
                    if self.entrypoint_argument_record.is_some() =>
                {
                    let prepared = self
                        .entrypoint_argument_record
                        .as_ref()
                        .cloned()
                        .ok_or(ivm::VMError::DecodeError)?;
                    let record_pointer = self
                        .prepared_argument_record_pointer
                        .ok_or(ivm::VMError::DecodeError)?;
                    let gas = prepared.install_into_vm(vm, record_pointer)?;
                    self.prepared_argument_record_pointer = None;
                    Ok(gas)
                }
                // Norito serialization and numeric helpers delegate to the IVM codec host.
                forwarded if Self::is_codec_forwarded_syscall(forwarded) => {
                    self.codec_host.syscall(forwarded, vm)
                }
                // Stateless helpers are safe to forward to DefaultHost.
                forwarded if Self::is_default_forwarded_syscall(forwarded) => {
                    self.default.syscall(forwarded, vm)
                }

                // Provide the current authority as a host-owned AccountId pointer.
                // New format: TLV (type_id:u16, version:u8, len:be u32, payload, hash:32).
                // Historical len-prefixed payloads are no longer emitted.
                ivm::syscalls::SYSCALL_GET_AUTHORITY | ivm::syscalls::SYSCALL_SYSVAR_AUTHORITY => {
                    // Encode authority payload
                    let payload = Self::encode_norito_payload(&self.authority)?;
                    let payload_len = Self::len_to_u32(payload.len())?;
                    // Build TLV envelope (AccountId: type_id=1, version=1)
                    let type_id: u16 = 1;
                    let version: u8 = 1;
                    let mut blob = Vec::with_capacity(2 + 1 + 4 + payload.len() + 32);
                    blob.extend_from_slice(&type_id.to_be_bytes());
                    blob.push(version);
                    blob.extend_from_slice(&payload_len.to_be_bytes());
                    blob.extend_from_slice(&payload);
                    // Append hash: single ABI requires valid digest
                    let h = iroha_crypto::Hash::new(&payload);
                    blob.extend_from_slice(h.as_ref());
                    // Prefer INPUT and spill to owned HEAP without overwriting earlier TLVs.
                    let ptr = vm.alloc_host_tlv(&blob)?;
                    vm.set_register(10, ptr);
                    Ok(Self::sysvar_gas(payload.len()))
                }
                ivm::syscalls::SYSCALL_SYSVAR_CONTRACT_SUBJECT => {
                    let subject = self
                        .current_contract_runtime_context
                        .as_ref()
                        .map(|context| &context.contract_subject)
                        .ok_or(ivm::VMError::PermissionDenied)?;
                    let payload = Self::encode_norito_payload(subject)?;
                    let ptr = Self::alloc_tlv_payload(vm, PointerType::AccountId, &payload)?;
                    vm.set_register(10, ptr);
                    Ok(Self::sysvar_gas(payload.len()))
                }
                ivm::syscalls::SYSCALL_CURRENT_TIME_MS
                | ivm::syscalls::SYSCALL_SYSVAR_BLOCK_TIME_MS => {
                    vm.set_register(10, self.current_block_time_ms.unwrap_or(0));
                    Ok(Self::sysvar_gas(0))
                }
                ivm::syscalls::SYSCALL_SYSVAR_CHAIN_ID => {
                    if self.chain_id_bytes.is_empty() {
                        vm.set_register(10, 0);
                        Ok(Self::sysvar_gas(0))
                    } else {
                        let ptr =
                            Self::alloc_tlv_payload(vm, PointerType::Blob, &self.chain_id_bytes)?;
                        vm.set_register(10, ptr);
                        Ok(Self::sysvar_gas(self.chain_id_bytes.len()))
                    }
                }
                ivm::syscalls::SYSCALL_SYSVAR_BLOCK_HEIGHT => {
                    vm.set_register(10, self.current_block_height.unwrap_or(0));
                    Ok(Self::sysvar_gas(0))
                }
                ivm::syscalls::SYSCALL_SYSVAR_CONTRACT_ADDRESS => {
                    let Some(context) = self.current_contract_runtime_context.as_ref() else {
                        vm.set_register(10, 0);
                        return Ok(Self::sysvar_gas(0));
                    };
                    let payload = Self::encode_norito_payload(&context.contract_address)?;
                    let ptr = Self::alloc_norito_bytes(vm, &payload)?;
                    vm.set_register(10, ptr);
                    Ok(Self::sysvar_gas(payload.len()))
                }
                ivm::syscalls::SYSCALL_SYSVAR_ENTRYPOINT => {
                    let Some(context) = self.current_contract_runtime_context.as_ref() else {
                        vm.set_register(10, 0);
                        return Ok(Self::sysvar_gas(0));
                    };
                    let ptr = Self::alloc_tlv_payload(
                        vm,
                        PointerType::Blob,
                        context.entrypoint.as_bytes(),
                    )?;
                    vm.set_register(10, ptr);
                    Ok(Self::sysvar_gas(context.entrypoint.len()))
                }
                ivm::syscalls::SYSCALL_CORE_QUERY_GET => {
                    let tag = CoreQueryEntityTagV1::try_from(vm.register(10))
                        .map_err(|_| ivm::VMError::DecodeError)?;
                    self.execute_core_query_get(vm, number, tag)
                }
                ivm::syscalls::SYSCALL_CORE_QUERY_PAGE => {
                    let tag = CoreQueryEntityTagV1::try_from(vm.register(10))
                        .map_err(|_| ivm::VMError::DecodeError)?;
                    let offset = i64::from_ne_bytes(vm.register(11).to_ne_bytes());
                    let limit = vm.register(12);
                    self.execute_core_query_page(vm, number, tag, offset, limit)
                }
                ivm::syscalls::SYSCALL_QUERY_GET_CONTRACT_MANIFEST => {
                    let code_hash: Hash =
                        Self::decode_query_key(vm, vm.register(10), PointerType::NoritoBytes)?;
                    let request =
                    QueryRequest::Singular(SingularQueryBox::FindContractManifestByCodeHash(
                        iroha_data_model::query::smart_contract::prelude::FindContractManifestByCodeHash {
                            code_hash,
                        },
                    ));
                    self.execute_singular_query_payload(
                        vm,
                        number,
                        request,
                        |output| match output {
                            SingularQueryOutputBox::ContractManifest(manifest) => {
                                Self::encode_norito_payload(&manifest)
                            }
                            _ => Err(ivm::VMError::DecodeError),
                        },
                    )
                }
                ivm::syscalls::SYSCALL_QUERY_GET_PARAMETER => {
                    let name: Name =
                        Self::decode_query_key(vm, vm.register(10), PointerType::Name)?;
                    let gas_remaining = vm.remaining_gas();
                    let gas_ctx = QueryGasContext::singular();
                    let Some(state_ref) = self.query_state.get() else {
                        return Err(ivm::VMError::NotImplemented { syscall: number });
                    };
                    if Self::query_execution_budget(&gas_ctx, gas_remaining)?.max_items() == 0 {
                        return Err(ivm::VMError::OutOfGas);
                    }
                    let parameter = state_ref.parameter_by_name(&name)?;
                    let payload = Self::encode_norito_payload(&parameter)?;
                    Self::finish_direct_singular_query_payload(vm, gas_remaining, payload)
                }
                ivm::syscalls::SYSCALL_QUERY_GET_CONTRACT_INSTANCE => {
                    let lookup = Self::decode_contract_instance_lookup(vm, vm.register(10))?;
                    let gas_remaining = vm.remaining_gas();
                    let gas_ctx = QueryGasContext::singular();
                    let Some(state_ref) = self.query_state.get() else {
                        return Err(ivm::VMError::NotImplemented { syscall: number });
                    };
                    if Self::query_execution_budget(&gas_ctx, gas_remaining)?.max_items() == 0 {
                        return Err(ivm::VMError::OutOfGas);
                    }
                    let instance = match lookup {
                        ContractInstanceLookup::Address(address) => {
                            state_ref.contract_instance_by_address(&address)?
                        }
                        ContractInstanceLookup::Alias(alias) => {
                            state_ref.contract_instance_by_alias(&alias)?
                        }
                    };
                    let payload = Self::encode_norito_payload(&instance)?;
                    Self::finish_direct_singular_query_payload(vm, gas_remaining, payload)
                }
                ivm::syscalls::SYSCALL_CALL_CONTRACT => self.handle_call_contract(vm),
                ivm::syscalls::SYSCALL_CALL_CONTRACT_QUANTITY2 => {
                    self.handle_call_contract_quantity2(vm)
                }

                ivm::syscalls::SYSCALL_AXT_BEGIN => self.handle_axt_begin(vm),
                ivm::syscalls::SYSCALL_AXT_TOUCH => self.handle_axt_touch(vm),
                ivm::syscalls::SYSCALL_AXT_COMMIT => self.handle_axt_commit(vm),
                ivm::syscalls::SYSCALL_VERIFY_DS_PROOF => self.handle_axt_verify_ds_proof(vm),
                ivm::syscalls::SYSCALL_USE_ASSET_HANDLE => self.handle_axt_use_asset_handle(vm),

                // All other allowed stateful operations must be routed via ISIs
                // before this host can execute them directly.
                _ => Err(ivm::VMError::metered_not_implemented(
                    ivm::gas::G_CONTRACT_ADMIN,
                    number,
                )),
            }
        })();
        self.ensure_output_budget()?;
        result
    }

    /// Downcast support for hosts with extra methods/state.
    fn as_any(&mut self) -> &mut dyn Any
    where
        Self: 'static,
    {
        self
    }

    fn begin_tx(&mut self, declared: &ivm::parallel::StateAccessSet) -> Result<(), ivm::VMError> {
        if !self.nested_contract_call_journals.is_empty() {
            return Err(ivm::VMError::DecodeError);
        }
        self.durable_state_overlay.clear();
        self.durable_state_authorizations.clear();
        self.state_access_log = ivm::host::AccessLog {
            durable_read_paths_complete: true,
            ..ivm::host::AccessLog::default()
        };
        self.codec_host.begin_tx(declared)
    }

    fn finish_tx(&mut self) -> Result<ivm::host::AccessLog, ivm::VMError> {
        self.ensure_output_budget()?;
        if !self.access_log_enabled {
            return Ok(ivm::host::AccessLog::default());
        }
        Ok(self.state_access_log.clone())
    }

    fn access_logging_supported(&self) -> bool {
        self.access_log_enabled
    }
}

#[cfg(test)]
mod pointer_abi_tests;

#[cfg(test)]
fn build_program(code: &[u8], vector_length: u8) -> Vec<u8> {
    let mut program = ivm::ProgramMetadata {
        version_major: 1,
        version_minor: 0,
        mode: 0,
        vector_length,
        max_cycles: 1_000_000,
        abi_version: 1,
    }
    .encode();
    program.extend_from_slice(code);
    program
}

#[cfg(test)]
#[path = "host/tests.rs"]
mod tests;
