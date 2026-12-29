//! Access-set derivation for transactions and instructions.
//!
//! Produces deterministic read/write key sets to feed the conflict-aware
//! scheduler described in `new_pipeline.md`.

use core::fmt::Write as _;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, OnceLock},
};

use iroha_crypto::Hash as IrohaHash;
// ZK ISIs live in the data model; import the module for pattern matches
use iroha_data_model::isi::ExecuteTrigger;
use iroha_data_model::{
    account::AccountId,
    asset::{AssetDefinitionId, AssetId},
    isi::{
        BurnBox, GrantBox, InstructionBox, Log, MintBox, RegisterBox, RemoveKeyValueBox, RevokeBox,
        SetKeyValueBox, TransferBox, UnregisterBox, zk,
    },
    metadata::Metadata,
    nexus::LaneId,
    nft::NftId,
    permission,
    prelude::*,
    role::RoleId,
    rwa::RwaId,
    smart_contract::manifest::{
        ContractManifest, DynamicAccessHint, EntrypointDescriptor, MANIFEST_METADATA_KEY,
    },
    state::{
        AccountMetadataKey, AccountRoleKey, AssetDefinitionMetadataKey, AssetMetadataKey,
        CanonicalStateKey, DomainMetadataKey, NftMetadataKey, RwaMetadataKey,
        StateAccessSetAdvisory, TriggerMetadataKey, TxQueueKey,
    },
    transaction::{SignedTransaction, executable::ContractInvocation},
};
use ivm::host::IVMHost;
use mv::storage::StorageReadOnly; // bring trait into scope for .get()
use parking_lot::RwLock;

use crate::{
    executor::transaction_gas_limit,
    smartcontracts::triggers::set::{ExecutableRef, SetReadOnly},
    smartcontracts::{code, ivm::host::QueryStateSource},
    state::{StateReadOnly, WorldReadOnly},
};

/// Canonical string key used for conflict detection (Norito-like ordering).
///
/// Keys are generated deterministically from data model identifiers such as
/// `AccountId`, `DomainId`, `AssetDefinitionId`, `AssetId`, `NftId`, and `RwaId`.
pub type AccessKey = String;

const AUTHORITY_ACCOUNT_KEY: &str = "account:$authority";
/// Synthetic scheduler epoch covering every change that can affect a named
/// entrypoint permission check (direct grants, role bindings, and role grants).
const AUTHORIZATION_EPOCH_KEY: &str = "authorization:*";
const ACCOUNT_WILDCARD_KEY: &str = "account:*";
const ASSET_WILDCARD_KEY: &str = "asset:*";
const ASSET_DEF_WILDCARD_KEY: &str = "asset_def:*";
const NEXUS_ACTIVE_LANE_CATALOG_KEY: &str = "nexus.active_lane_catalog";
const SCCP_ON_CHAIN_REGISTRY_KEY: &str = "parameter.custom:sccp_registry_v1";

/// Access set with separate read and write collections.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct AccessSet {
    /// Set of keys read by a transaction or instruction batch.
    pub read_keys: BTreeSet<AccessKey>,
    /// Set of keys written by a transaction or instruction batch.
    pub write_keys: BTreeSet<AccessKey>,
}

impl AccessSet {
    /// Create an empty access set.
    pub fn new() -> Self {
        Self::default()
    }
    /// Add a single read key.
    pub fn add_read(&mut self, k: AccessKey) {
        self.read_keys.insert(k);
    }
    /// Add a single write key.
    pub fn add_write(&mut self, k: AccessKey) {
        self.write_keys.insert(k);
    }
    /// Merge another access set into this one.
    pub fn union_with(&mut self, other: AccessSet) {
        self.read_keys.extend(other.read_keys);
        self.write_keys.extend(other.write_keys);
    }
    /// Conservative set that conflicts with everything (serializes the tx).
    pub fn global() -> Self {
        let mut s = Self::new();
        s.add_write("*".to_string());
        s
    }
}

/// Origin of an IVM access set used by the scheduler.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub(crate) enum AccessSetSource {
    /// Derived from manifest-level `access_set_hints`.
    ManifestHints,
    /// Derived from entrypoint-level hints on the manifest.
    EntrypointHints,
    /// Derived from a dynamic prepass that merged ISI targets and state access logs.
    PrepassMerge,
    /// Conservative fallback (global conflicts).
    ConservativeFallback,
}

#[derive(Clone, Hash, PartialEq, Eq, PartialOrd, Ord)]
struct AccessSetCacheKey {
    code_hash: IrohaHash,
    entrypoint: Option<String>,
}

struct AccessSetCacheEntry {
    manifest_hash: IrohaHash,
    set: AccessSet,
}

fn access_set_cache() -> &'static RwLock<BTreeMap<AccessSetCacheKey, AccessSetCacheEntry>> {
    static ACCESS_SET_CACHE: OnceLock<RwLock<BTreeMap<AccessSetCacheKey, AccessSetCacheEntry>>> =
        OnceLock::new();
    ACCESS_SET_CACHE.get_or_init(|| RwLock::new(BTreeMap::new()))
}

fn access_set_cache_get(key: &AccessSetCacheKey, manifest_hash: &IrohaHash) -> Option<AccessSet> {
    let cache = access_set_cache();
    {
        let guard = cache.read();
        if let Some(entry) = guard.get(key) {
            if entry.manifest_hash == *manifest_hash {
                return Some(entry.set.clone());
            }
        } else {
            return None;
        }
    }
    let mut guard = cache.write();
    if let Some(entry) = guard.get(key) {
        if entry.manifest_hash == *manifest_hash {
            return Some(entry.set.clone());
        }
        guard.remove(key);
    }
    None
}

fn access_set_cache_put(key: AccessSetCacheKey, manifest_hash: IrohaHash, set: AccessSet) {
    let mut guard = access_set_cache().write();
    guard.insert(key, AccessSetCacheEntry { manifest_hash, set });
}

#[cfg(test)]
fn access_set_cache_clear() {
    access_set_cache().write().clear();
}

fn manifest_signature_hash(manifest: &ContractManifest) -> IrohaHash {
    IrohaHash::new(manifest.signature_payload_bytes())
}

fn prepared_contract_for_access<R>(
    state_ro: &R,
    code_hash: IrohaHash,
) -> Option<ivm::PreparedContract>
where
    R: StateReadOnly,
{
    let cache = state_ro.prepared_contract_cache();
    if let Some(contract) = cache.get(code_hash) {
        return Some(contract.as_ref().clone());
    }
    code::with_code_bytes(state_ro, &code_hash, |bytecode| {
        cache.get_or_prepare(code_hash, bytecode)
    })?
    .ok()
    .map(|contract| contract.as_ref().clone())
}

fn manifest_from_metadata(tx: &SignedTransaction) -> Option<ContractManifest> {
    let key: Name = MANIFEST_METADATA_KEY.parse().ok()?;
    tx.metadata()
        .get(&key)
        .and_then(|json| json.clone().try_into_any_norito::<ContractManifest>().ok())
}

#[derive(Clone, Debug)]
struct ContractCallExecutionContext {
    entrypoint: Option<String>,
    entrypoint_pc: Option<u64>,
    entrypoint_permission: Option<String>,
    argument_record: Option<ivm::PreparedArgumentRecord>,
    authorization: Option<crate::executor::ContractEntrypointAuthorizationSnapshot>,
}

fn requested_contract_entrypoint(metadata: &Metadata) -> Option<String> {
    metadata
        .get("contract_entrypoint")
        .and_then(|raw| raw.clone().try_into_any_norito::<String>().ok())
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn add_embedded_entrypoint_authorization_read(
    set: &mut AccessSet,
    bytecode: &[u8],
    metadata: &Metadata,
) -> bool {
    let Some(selector) = requested_contract_entrypoint(metadata) else {
        return true;
    };
    let Ok(parsed) = ivm::ProgramMetadata::parse(bytecode) else {
        return false;
    };
    let Some(interface) = parsed.contract_interface.as_ref() else {
        return false;
    };
    let Some(descriptor) = interface
        .entrypoints
        .iter()
        .find(|candidate| candidate.name == selector)
    else {
        return false;
    };
    let Ok(permission) = crate::executor::raw_contract_entrypoint_permission(descriptor, &selector)
    else {
        return false;
    };
    if permission.is_some() {
        set.add_read(AUTHORIZATION_EPOCH_KEY.to_owned());
    }
    true
}

fn add_prepared_entrypoint_authorization_read(
    set: &mut AccessSet,
    contract: &ivm::PreparedContract,
    metadata: &Metadata,
) -> bool {
    let Some(selector) = requested_contract_entrypoint(metadata) else {
        return true;
    };
    let Some(descriptor) = contract.entrypoint_descriptor(&selector) else {
        return false;
    };
    let Ok(permission) = crate::executor::raw_contract_entrypoint_permission(descriptor, &selector)
    else {
        return false;
    };
    if permission.is_some() {
        set.add_read(AUTHORIZATION_EPOCH_KEY.to_owned());
    }
    true
}

fn resolve_callable_contract_entrypoint(
    bytecode: &[u8],
    selector: &str,
    interface_required_message: &'static str,
    raw_ivm: bool,
) -> Result<(u64, Option<String>, Option<ivm::EntrypointArgumentSchemaV1>), String> {
    let parsed = ivm::ProgramMetadata::parse(bytecode)
        .map_err(|err| format!("invalid contract artifact for contract call dispatch: {err}"))?;
    let prefix_len = parsed.prefix_len() as u64;
    let contract_interface = parsed
        .contract_interface
        .as_ref()
        .ok_or_else(|| interface_required_message.to_owned())?;
    let descriptor = contract_interface
        .entrypoints
        .iter()
        .find(|candidate| candidate.name == selector)
        .ok_or_else(|| format!("unknown contract entrypoint `{selector}`"))?;
    let permission = if raw_ivm {
        crate::executor::raw_contract_entrypoint_permission(descriptor, selector)
    } else {
        crate::executor::callable_contract_entrypoint_permission(descriptor, selector)
    }
    .map_err(|error| error.to_string())?;
    Ok((
        prefix_len + descriptor.entry_pc,
        permission,
        descriptor.argument_schema.clone(),
    ))
}

fn is_self_describing_contract(bytecode: &[u8]) -> bool {
    ivm::ProgramMetadata::parse(bytecode)
        .ok()
        .and_then(|parsed| parsed.contract_interface)
        .is_some()
}

fn parse_contract_call_execution_context(
    metadata: &Metadata,
    bytecode: &[u8],
    gas_limit: u64,
    authorization: Option<crate::executor::ContractEntrypointAuthorizationSnapshot>,
) -> Result<Option<ContractCallExecutionContext>, String> {
    let entrypoint = requested_contract_entrypoint(metadata);
    let payload = metadata.get("contract_payload").cloned();

    let (entrypoint, entrypoint_pc, entrypoint_permission, argument_schema) = if let Some(
        selector,
    ) =
        entrypoint.as_deref()
    {
        let (entrypoint_pc, entrypoint_permission, argument_schema) =
            resolve_callable_contract_entrypoint(
                bytecode,
                selector,
                "contract call entrypoint metadata requires a self-describing contract artifact",
                true,
            )?;
        let selected = authorization.as_ref().ok_or_else(|| {
            "raw-IVM contract entrypoint prepass requires an authorized live contract binding"
                .to_owned()
        })?;
        if selected.entrypoint != selector || selected.permission != entrypoint_permission {
            return Err(
                "raw-IVM contract entrypoint authorization changed before argument preparation"
                    .to_owned(),
            );
        }
        (
            Some(selector.to_owned()),
            Some(entrypoint_pc),
            entrypoint_permission,
            argument_schema,
        )
    } else if is_self_describing_contract(bytecode) {
        return Err(
            "self-describing contract calls require explicit contract_entrypoint metadata"
                .to_owned(),
        );
    } else if payload.is_none() {
        return Ok(None);
    } else {
        (None, None, None, None)
    };

    let canonical_record = crate::executor::encode_contract_argument_record(
        argument_schema.as_ref(),
        payload.as_ref(),
    )
    .map_err(|error| error.to_string())?;
    let argument_record = match (argument_schema.as_ref(), canonical_record) {
        (None, None) => None,
        (Some(schema), Some(record)) => Some(
            ivm::prepare_argument_record_with_gas_limit(schema, Arc::from(record), gas_limit)
                .map_err(|error| error.to_string())?,
        ),
        _ => return Err("contract argument schema and canonical record diverged".to_owned()),
    };
    Ok(Some(ContractCallExecutionContext {
        entrypoint,
        entrypoint_pc,
        entrypoint_permission,
        argument_record,
        authorization,
    }))
}

fn parse_prepared_contract_call_execution_context(
    metadata: &Metadata,
    contract: &ivm::PreparedContract,
    gas_limit: u64,
    authorization: Option<crate::executor::ContractEntrypointAuthorizationSnapshot>,
) -> Result<Option<ContractCallExecutionContext>, String> {
    let entrypoint = requested_contract_entrypoint(metadata);
    let payload = metadata.get("contract_payload").cloned();

    let (entrypoint, entrypoint_pc, entrypoint_permission, argument_schema) =
        if let Some(selector) = entrypoint.as_deref() {
            let descriptor = contract
                .entrypoint_descriptor(selector)
                .ok_or_else(|| format!("unknown contract entrypoint `{selector}`"))?;
            let entrypoint_pc = contract.entrypoint_pc(selector).ok_or_else(|| {
                format!("contract entrypoint `{selector}` has no validated program counter")
            })?;
            let entrypoint_permission =
                crate::executor::raw_contract_entrypoint_permission(descriptor, selector)
                    .map_err(|error| error.to_string())?;
            let selected = authorization.as_ref().ok_or_else(|| {
                "raw-IVM contract entrypoint prepass requires an authorized live contract binding"
                    .to_owned()
            })?;
            if selected.entrypoint != selector || selected.permission != entrypoint_permission {
                return Err(
                    "raw-IVM contract entrypoint authorization changed before argument preparation"
                        .to_owned(),
                );
            }
            (
                Some(selector.to_owned()),
                Some(entrypoint_pc),
                entrypoint_permission,
                descriptor.argument_schema.clone(),
            )
        } else {
            return Err(
                "self-describing contract calls require explicit contract_entrypoint metadata"
                    .to_owned(),
            );
        };

    let canonical_record = crate::executor::encode_contract_argument_record(
        argument_schema.as_ref(),
        payload.as_ref(),
    )
    .map_err(|error| error.to_string())?;
    let argument_record = match (argument_schema.as_ref(), canonical_record) {
        (None, None) => None,
        (Some(schema), Some(record)) => Some(
            ivm::prepare_argument_record_with_gas_limit(schema, Arc::from(record), gas_limit)
                .map_err(|error| error.to_string())?,
        ),
        _ => return Err("contract argument schema and canonical record diverged".to_owned()),
    };
    Ok(Some(ContractCallExecutionContext {
        entrypoint,
        entrypoint_pc,
        entrypoint_permission,
        argument_record,
        authorization,
    }))
}

fn parse_contract_invocation_execution_context(
    invocation: &ContractInvocation,
    contract: &ivm::PreparedContract,
    gas_limit: u64,
    authorization: crate::executor::ContractEntrypointAuthorizationSnapshot,
) -> Result<ContractCallExecutionContext, String> {
    let selector = invocation.entrypoint.trim();
    if selector.is_empty() {
        return Err("contract entrypoint must not be empty".to_owned());
    }

    let descriptor = contract
        .entrypoint_descriptor(selector)
        .ok_or_else(|| format!("unknown contract entrypoint `{selector}`"))?;
    let entrypoint_pc = contract.entrypoint_pc(selector).ok_or_else(|| {
        format!("contract entrypoint `{selector}` has no validated program counter")
    })?;
    let entrypoint_permission =
        crate::executor::callable_contract_entrypoint_permission(descriptor, selector)
            .map_err(|error| error.to_string())?;
    let argument_schema = descriptor.argument_schema.clone();
    if authorization.entrypoint != selector || authorization.permission != entrypoint_permission {
        return Err(
            "deployed contract entrypoint authorization changed before argument preparation"
                .to_owned(),
        );
    }

    let argument_record = match (argument_schema.as_ref(), invocation.arguments.as_deref()) {
        (None, None) => None,
        (None, Some(_)) => {
            return Err("zero-parameter entrypoint must not carry an argument record".to_owned());
        }
        (Some(_), None) => {
            return Err("parameterized entrypoint requires an argument record".to_owned());
        }
        (Some(schema), Some(arguments)) => Some(
            ivm::prepare_argument_record_with_gas_limit(
                schema,
                Arc::<[u8]>::from(arguments),
                gas_limit,
            )
            .map_err(|error| error.to_string())?,
        ),
    };
    Ok(ContractCallExecutionContext {
        entrypoint: Some(selector.to_owned()),
        entrypoint_pc: Some(entrypoint_pc),
        entrypoint_permission,
        argument_record,
        authorization: Some(authorization),
    })
}

fn apply_contract_call_execution_context(
    vm: &mut ivm::IVM,
    context: Option<&ContractCallExecutionContext>,
) -> Result<(), String> {
    if let Some(context) = context
        && let Some(entrypoint_pc) = context.entrypoint_pc
    {
        // Match runtime contract-call semantics during access derivation so
        // non-`main` entrypoints can return cleanly to the VM end-of-stream.
        vm.set_register(1, vm.memory.code_len());
        vm.set_program_counter(entrypoint_pc).map_err(|err| {
            format!(
                "contract entrypoint `{}` resolved to invalid pc: {err}",
                context.entrypoint.as_deref().unwrap_or("<unspecified>")
            )
        })?;
    }
    Ok(())
}

fn manifest_access_set(
    manifest: &ContractManifest,
    code_hash: IrohaHash,
    contract: &ivm::PreparedContract,
    cache_enabled: bool,
    requested_entrypoint: Option<&str>,
) -> Option<(AccessSet, AccessSetSource)> {
    if contract.code_hash() != code_hash {
        return None;
    }
    let manifest_hash = cache_enabled.then(|| manifest_signature_hash(manifest));
    let mut selected_entrypoint_name = None;
    let mut authorization_read_required = false;
    if let Some(entrypoints) = manifest.entrypoints.as_deref() {
        let entrypoint = select_entrypoint(entrypoints, requested_entrypoint)?;
        selected_entrypoint_name = Some(entrypoint.name.clone());
        authorization_read_required = entrypoint_requires_authorization_read(entrypoint);
        if !entrypoint_access_hints_are_complete(entrypoint) {
            return None;
        }
        let key = AccessSetCacheKey {
            code_hash,
            entrypoint: Some(entrypoint.name.clone()),
        };
        if let Some(hash) = manifest_hash.as_ref() {
            if let Some(mut set) = access_set_cache_get(&key, hash) {
                if authorization_read_required {
                    set.add_read(AUTHORIZATION_EPOCH_KEY.to_owned());
                }
                return Some((set, AccessSetSource::EntrypointHints));
            }
        }
        if let Some(set) = entrypoint_access_set_if_safe(contract, entrypoint) {
            if let Some(hash) = manifest_hash.as_ref() {
                access_set_cache_put(key, hash.clone(), set.clone());
            }
            return Some((set, AccessSetSource::EntrypointHints));
        }

        // Entrypoint metadata is the most precise description available. If it is
        // incomplete or otherwise unsafe, do not mask that failure by falling back
        // to the contract-wide hints: those may contain the same under-approximation.
        if !entrypoint.read_keys.is_empty() || !entrypoint.write_keys.is_empty() {
            return None;
        }
        // A complete, explicitly empty entrypoint set may use the wider static
        // contract hints as a conservative over-approximation.
    }
    if let Some(hints) = manifest.access_set_hints.as_ref() {
        if !hints.dynamic_reads.is_empty() || !hints.dynamic_writes.is_empty() {
            return None;
        }
        let key = AccessSetCacheKey {
            code_hash,
            entrypoint: selected_entrypoint_name,
        };
        if let Some(hash) = manifest_hash.as_ref() {
            if let Some(mut set) = access_set_cache_get(&key, hash) {
                if authorization_read_required {
                    set.add_read(AUTHORIZATION_EPOCH_KEY.to_owned());
                }
                return Some((set, AccessSetSource::ManifestHints));
            }
        }
        if let Some(mut set) = manifest_hint_access_set_if_safe(contract, hints) {
            if authorization_read_required {
                set.add_read(AUTHORIZATION_EPOCH_KEY.to_owned());
            }
            if let Some(hash) = manifest_hash.as_ref() {
                access_set_cache_put(key, hash.clone(), set.clone());
            }
            return Some((set, AccessSetSource::ManifestHints));
        }
    }
    None
}

/// Derivation strategy for IVM executables.
#[derive(Debug, Copy, Clone)]
pub enum IvmStrategy {
    /// Attempt a dynamic prepass by executing the program with a read-only host and
    /// deriving keys from the queued ISIs. Fallback to conservative on error.
    DynamicThenConservative,
    /// Always conservative (serializes contracts).
    Conservative,
}

/// Derive access set for a signed transaction.
///
/// - ISI batches are analyzed statically by inspecting instruction targets.
/// - IVM contracts: when `ivm_strategy` is `DynamicThenConservative` and `state_view` is provided,
///   a read-only prepass is performed to derive keys from queued ISIs; otherwise conservative.
pub fn derive_for_transaction<R>(
    tx: &SignedTransaction,
    state_ro: Option<&R>,
    ivm_strategy: IvmStrategy,
) -> AccessSet
where
    R: StateReadOnly + QueryStateSource,
{
    derive_for_transaction_with_source(tx, state_ro, ivm_strategy).0
}

/// Derive access set for a signed transaction and report the IVM source, if any.
pub(crate) fn derive_for_transaction_with_source<R>(
    tx: &SignedTransaction,
    state_ro: Option<&R>,
    ivm_strategy: IvmStrategy,
) -> (AccessSet, Option<AccessSetSource>)
where
    R: StateReadOnly + QueryStateSource,
{
    derive_for_transaction_with_source_and_prepared(tx, state_ro, ivm_strategy, None)
}

fn derive_for_transaction_with_source_and_prepared<R>(
    tx: &SignedTransaction,
    state_ro: Option<&R>,
    ivm_strategy: IvmStrategy,
    prepared_contract: Option<&ivm::PreparedContract>,
) -> (AccessSet, Option<AccessSetSource>)
where
    R: StateReadOnly + QueryStateSource,
{
    match tx.instructions() {
        Executable::Instructions(batch) => with_stateful_admission_keys(
            tx,
            derive_from_isi_batch_with_state(batch.as_ref(), state_ro),
            None,
        ),
        // Mixed batches execute against the live state at a singleton DAG barrier. Precise
        // ordered access derivation is intentionally deferred until the live-batch executor can
        // expose one access journal spanning native ISIs and every contract call.
        Executable::Batch(_) => with_stateful_admission_keys(
            tx,
            AccessSet::global(),
            Some(AccessSetSource::ConservativeFallback),
        ),
        Executable::ContractCall(call) => {
            if let Some(view) = state_ro
                && let Some(identity) =
                    code::fetch_bound_contract_identity(view, &call.contract_address)
                && identity.code_hash == call.expected_code_hash
                && let Some(contract) = prepared_contract
                    .filter(|contract| contract.code_hash() == identity.code_hash)
                    .cloned()
                    .or_else(|| prepared_contract_for_access(view, identity.code_hash))
                && let Some(manifest) = view.world().contract_manifests().get(&identity.code_hash)
            {
                if let Some((set, source)) = manifest_access_set(
                    manifest,
                    identity.code_hash,
                    &contract,
                    view.pipeline().access_set_cache_enabled,
                    Some(call.entrypoint.as_str()),
                ) {
                    return with_stateful_admission_keys(tx, set, Some(source));
                }

                if matches!(ivm_strategy, IvmStrategy::DynamicThenConservative) {
                    let mut set = tx_gas_limit(tx)
                        .and_then(|gas_limit| {
                            if contract.code_hash() != identity.code_hash {
                                return Err(
                                    "deployed contract bytecode no longer matches its live binding"
                                        .to_owned(),
                                );
                            }
                            let authorization =
                                crate::executor::authorize_prepared_contract_selector(
                                    view.world(),
                                    tx.authority(),
                                    &contract,
                                    &call.entrypoint,
                                    &identity,
                                )
                                .map_err(|error| error.to_string())?;
                            let context = parse_contract_invocation_execution_context(
                                call,
                                &contract,
                                gas_limit,
                                authorization,
                            )?;
                            derive_from_prepared_ivm_dynamic_with_context(
                                &contract,
                                tx.authority(),
                                Some(context),
                                view,
                                gas_limit,
                            )
                        })
                        .unwrap_or_else(|_| AccessSet::global());
                    let fenced = apply_prepared_ivm_access_fence(&contract, &mut set);
                    let source = if fenced || is_conservative_global(&set) {
                        AccessSetSource::ConservativeFallback
                    } else {
                        AccessSetSource::PrepassMerge
                    };
                    return with_stateful_admission_keys(tx, set, Some(source));
                }
            }

            with_stateful_admission_keys(
                tx,
                AccessSet::global(),
                Some(AccessSetSource::ConservativeFallback),
            )
        }
        Executable::IvmProved(proved) => {
            let mut set = derive_from_isi_batch_with_state(proved.overlay.as_ref(), state_ro);
            let authorization_ok = if let Some(contract) = prepared_contract {
                add_prepared_entrypoint_authorization_read(&mut set, contract, tx.metadata())
            } else {
                add_embedded_entrypoint_authorization_read(
                    &mut set,
                    proved.bytecode.as_ref(),
                    tx.metadata(),
                )
            };
            if !authorization_ok {
                set = AccessSet::global();
            }
            let fenced = if let Some(contract) = prepared_contract {
                apply_prepared_ivm_access_fence(contract, &mut set)
            } else {
                apply_unverified_ivm_access_fence(proved.bytecode.as_ref(), &mut set)
            };
            let source = (fenced || is_conservative_global(&set))
                .then_some(AccessSetSource::ConservativeFallback);
            with_stateful_admission_keys(tx, set, source)
        }
        Executable::Ivm(bytecode) => {
            let bytecode_ref = bytecode.as_ref();
            let requested_entrypoint = requested_contract_entrypoint(tx.metadata());
            // Prepared overlays retain this exact immutable contract. The
            // fallback preparation is reserved for cold convenience callers
            // that did not build an overlay first.
            let prepared = prepared_contract
                .cloned()
                .or_else(|| ivm::prepare_contract(Arc::<[u8]>::from(bytecode_ref)).ok());
            if let Some(contract) = prepared.as_ref() {
                debug_assert_eq!(contract.artifact(), bytecode_ref);
                let code_hash = contract.code_hash();
                // 1) Try static hints from on-chain manifest (by code_hash)
                if let Some(view) = state_ro {
                    if let Some(manifest) = view.world().contract_manifests().get(&code_hash) {
                        if let Some((set, source)) = manifest_access_set(
                            manifest,
                            code_hash,
                            contract,
                            view.pipeline().access_set_cache_enabled,
                            requested_entrypoint.as_deref(),
                        ) {
                            return with_stateful_admission_keys(tx, set, Some(source));
                        }
                    }
                }
                // 1b) Fallback to manifest provided in transaction metadata.
                if let Some(manifest) = manifest_from_metadata(tx) {
                    if manifest.code_hash == Some(code_hash)
                        && manifest_matches_prepared_contract(contract, &manifest)
                    {
                        if let Some((set, source)) = manifest_access_set(
                            &manifest,
                            code_hash,
                            contract,
                            false,
                            requested_entrypoint.as_deref(),
                        ) {
                            return with_stateful_admission_keys(tx, set, Some(source));
                        }
                    }
                }
            }
            // 2) Otherwise, use dynamic prepass if enabled with view, else conservative
            let (set, source) = match (ivm_strategy, state_ro) {
                (IvmStrategy::DynamicThenConservative, Some(view)) => {
                    let mut set = tx_gas_limit(tx)
                        .and_then(|gas_limit| {
                            if let Some(contract) = prepared.as_ref() {
                                derive_from_prepared_ivm_dynamic(
                                    contract,
                                    tx.authority(),
                                    tx.metadata(),
                                    view,
                                    gas_limit,
                                )
                            } else {
                                derive_from_ivm_dynamic(
                                    bytecode_ref,
                                    tx.authority(),
                                    tx.metadata(),
                                    view,
                                    gas_limit,
                                )
                            }
                        })
                        .unwrap_or_else(|_| AccessSet::global());
                    let fenced = if let Some(contract) = prepared.as_ref() {
                        apply_prepared_ivm_access_fence(contract, &mut set)
                    } else {
                        apply_unverified_ivm_access_fence(bytecode_ref, &mut set)
                    };
                    let source = if fenced || is_conservative_global(&set) {
                        AccessSetSource::ConservativeFallback
                    } else {
                        AccessSetSource::PrepassMerge
                    };
                    (set, Some(source))
                }
                _ => (
                    AccessSet::global(),
                    Some(AccessSetSource::ConservativeFallback),
                ),
            };
            with_stateful_admission_keys(tx, set, source)
        }
    }
}

/// Derive access for a transaction whose overlay has already been built.
pub(crate) fn derive_for_prepared_overlay_with_source<R>(
    tx: &SignedTransaction,
    state_ro: &R,
    overlay: &crate::pipeline::overlay::TxOverlay,
    prepared_contract: Option<&ivm::PreparedContract>,
    access_log: Option<&ivm::host::AccessLog>,
    dynamic_prepass: bool,
) -> (AccessSet, Option<AccessSetSource>)
where
    R: StateReadOnly + QueryStateSource,
{
    match tx.instructions() {
        Executable::Instructions(_) => with_stateful_admission_keys(
            tx,
            derive_from_overlay_artifacts(overlay, None, Some(state_ro), false),
            None,
        ),
        Executable::Batch(_) => with_stateful_admission_keys(
            tx,
            AccessSet::global(),
            Some(AccessSetSource::ConservativeFallback),
        ),
        Executable::IvmProved(proved) => {
            let mut set = derive_from_overlay_artifacts(overlay, None, Some(state_ro), false);
            let authorization_ok = if let Some(contract) = prepared_contract {
                add_prepared_entrypoint_authorization_read(&mut set, contract, tx.metadata())
            } else {
                add_embedded_entrypoint_authorization_read(
                    &mut set,
                    proved.bytecode.as_ref(),
                    tx.metadata(),
                )
            };
            if !authorization_ok {
                set = AccessSet::global();
            }
            let fenced = if let Some(contract) = prepared_contract {
                apply_prepared_ivm_access_fence(contract, &mut set)
            } else {
                apply_unverified_ivm_access_fence(proved.bytecode.as_ref(), &mut set)
            };
            let source = (fenced || is_conservative_global(&set))
                .then_some(AccessSetSource::ConservativeFallback);
            with_stateful_admission_keys(tx, set, source)
        }
        Executable::ContractCall(_) | Executable::Ivm(_) => {
            let (hint_set, hint_source) = derive_for_transaction_with_source_and_prepared(
                tx,
                Some(state_ro),
                IvmStrategy::Conservative,
                prepared_contract,
            );
            if matches!(
                hint_source,
                Some(AccessSetSource::ManifestHints | AccessSetSource::EntrypointHints)
            ) {
                return (hint_set, hint_source);
            }
            if !dynamic_prepass {
                return (hint_set, hint_source);
            }

            let set = derive_from_overlay_artifacts(overlay, access_log, Some(state_ro), true);
            let source = if is_conservative_global(&set) {
                AccessSetSource::ConservativeFallback
            } else {
                AccessSetSource::PrepassMerge
            };
            with_stateful_admission_keys(tx, set, Some(source))
        }
    }
}

fn derive_from_overlay_artifacts<R>(
    overlay: &crate::pipeline::overlay::TxOverlay,
    access_log: Option<&ivm::host::AccessLog>,
    state_ro: Option<&R>,
    conservative_if_empty: bool,
) -> AccessSet
where
    R: StateReadOnly + QueryStateSource,
{
    let mut set = AccessSet::new();
    let max_depth = state_ro
        .map(|state| {
            u16::from(
                state
                    .world()
                    .parameters()
                    .smart_contract()
                    .execution_depth(),
            )
        })
        .unwrap_or(0);
    let mut visited_triggers = BTreeSet::new();
    for isi in overlay.instructions() {
        set.union_with(derive_from_instruction(
            isi,
            state_ro,
            &mut visited_triggers,
            0,
            max_depth,
        ));
    }
    if let Some(log) = access_log {
        merge_access_log(&mut set, log);
    }
    for path in overlay.durable_state_overlay().keys() {
        set.add_write(access_key_from_state_log(&path.to_string()));
    }
    if conservative_if_empty && set.read_keys.is_empty() && set.write_keys.is_empty() {
        AccessSet::global()
    } else {
        set
    }
}

fn is_conservative_global(set: &AccessSet) -> bool {
    set.read_keys.is_empty() && set.write_keys.len() == 1 && set.write_keys.contains("*")
}

fn apply_unverified_ivm_access_fence(bytecode: &[u8], set: &mut AccessSet) -> bool {
    let fence = ivm::analysis::analyze_program(bytecode).map_or(
        crate::pipeline::overlay::VmAccessFence::Global,
        |analysis| crate::pipeline::overlay::VmAccessFence::from_program_analysis(&analysis),
    );
    if let Some(key) = fence.scheduler_write_key() {
        set.add_write(key.to_owned());
        true
    } else {
        false
    }
}

fn apply_prepared_ivm_access_fence(contract: &ivm::PreparedContract, set: &mut AccessSet) -> bool {
    let analysis = ivm::analysis::analyze_prepared(contract);
    let fence = crate::pipeline::overlay::VmAccessFence::from_program_analysis(&analysis);
    if let Some(key) = fence.scheduler_write_key() {
        set.add_write(key.to_owned());
        true
    } else {
        false
    }
}

fn manifest_matches_prepared_contract(
    contract: &ivm::PreparedContract,
    manifest: &ContractManifest,
) -> bool {
    manifest.signature_payload() == contract.manifest().signature_payload()
}

fn key_tx_sequence(account: &AccountId) -> AccessKey {
    format!("tx.sequence:{account}")
}

fn key_sccp_outbound_message(
    key: &iroha_data_model::bridge::SccpOutboundMessageKeyV1,
) -> AccessKey {
    let mut out = format!(
        "sccp.outbound.v1:{}:{}:",
        key.lane.source.profile_key(),
        key.lane.target.profile_key()
    );
    for byte in key.message_id {
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn key_bridge_proof_hash(proof_hash: &[u8; 32]) -> AccessKey {
    let mut out = "bridge.proof:".to_owned();
    for byte in proof_hash {
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn key_bridge_backend(backend: &str) -> AccessKey {
    format!("bridge.backend:{backend}")
}

fn key_sccp_native_bridge_message(
    lane: iroha_data_model::bridge::SccpLaneIdV1,
    message_id: [u8; 32],
) -> AccessKey {
    let mut out = format!(
        "sccp.bridge.native:{}:{}:",
        lane.source.profile_key(),
        lane.target.profile_key()
    );
    for byte in message_id {
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

#[cfg(test)]
std::thread_local! {
    static BRIDGE_PROOF_HASH_ATTEMPTS: core::cell::Cell<usize> = const { core::cell::Cell::new(0) };
}

#[cfg(test)]
fn reset_bridge_proof_hash_attempts() {
    BRIDGE_PROOF_HASH_ATTEMPTS.with(|count| count.set(0));
}

#[cfg(test)]
fn bridge_proof_hash_attempts() -> usize {
    BRIDGE_PROOF_HASH_ATTEMPTS.with(core::cell::Cell::get)
}

fn bridge_proof_hash(proof: &iroha_data_model::bridge::BridgeProof) -> Option<[u8; 32]> {
    #[cfg(test)]
    BRIDGE_PROOF_HASH_ATTEMPTS.with(|count| count.set(count.get().saturating_add(1)));
    let backend = proof.backend_label();
    let encoded = norito::to_bytes(proof).ok()?;
    Some(crate::zk::hash_proof(
        &iroha_data_model::proof::ProofBox::new(backend, encoded),
    ))
}

fn sccp_bridge_message_access_key(
    proof: &iroha_data_model::bridge::BridgeProof,
) -> Option<Option<AccessKey>> {
    match &proof.payload {
        // Extracting the exact message key requires trusting nested,
        // proof-controlled framing. Scheduler derivation must not decode that
        // archive or run any curve/pairing work, so destination submissions use
        // the conservative global access set. Execution later resolves the
        // exact key from its single fully validated owned context.
        iroha_data_model::bridge::BridgeProofPayload::SccpDestination(_) => None,
        iroha_data_model::bridge::BridgeProofPayload::NativeProtocol(native) => {
            let decoded = iroha_sccp::decode_bridge_native_protocol_proof_v1(native).ok()?;
            Some(Some(key_sccp_native_bridge_message(
                decoded.source.lane,
                decoded.source.message_id,
            )))
        }
        iroha_data_model::bridge::BridgeProofPayload::Ics(_)
        | iroha_data_model::bridge::BridgeProofPayload::TransparentZk(_) => Some(None),
    }
}

fn derive_submit_bridge_proof_access(
    submit: &iroha_data_model::isi::bridge::SubmitBridgeProof,
) -> AccessSet {
    let Some(sccp_message_key) = sccp_bridge_message_access_key(&submit.proof) else {
        return AccessSet::global();
    };
    let Some(proof_hash) = bridge_proof_hash(&submit.proof) else {
        return AccessSet::global();
    };
    let mut set = AccessSet::new();
    set.add_write(key_bridge_proof_hash(&proof_hash));
    set.add_write(key_bridge_backend(&submit.proof.backend_label()));
    if let Some(sccp_message_key) = sccp_message_key {
        set.add_write(sccp_message_key);
    }
    set
}

fn derive_record_bridge_receipt_access(
    record: &iroha_data_model::isi::bridge::RecordBridgeReceipt,
) -> AccessSet {
    let mut set = AccessSet::new();
    set.add_read(NEXUS_ACTIVE_LANE_CATALOG_KEY.to_owned());
    set.add_write(key_bridge_proof_hash(&record.receipt.proof_hash));
    set
}

fn derive_sccp_outbound_message_access(
    record: &iroha_data_model::isi::bridge::RecordSccpMessage,
) -> AccessSet {
    let Ok(validated) = crate::bridge::validate_recorded_sccp_message_payload_bytes(
        record.context,
        &record.payload_bytes,
    ) else {
        return AccessSet::global();
    };
    let mut set = AccessSet::new();
    set.add_read(NEXUS_ACTIVE_LANE_CATALOG_KEY.to_owned());
    set.add_read(SCCP_ON_CHAIN_REGISTRY_KEY.to_owned());
    set.add_write(key_sccp_outbound_message(&validated.key));
    set
}

fn with_stateful_admission_keys(
    tx: &SignedTransaction,
    mut set: AccessSet,
    source: Option<AccessSetSource>,
) -> (AccessSet, Option<AccessSetSource>) {
    expand_authority_placeholders(&mut set, tx.authority());
    set.add_read(key_account(tx.authority()));
    set.add_write(key_tx_sequence(tx.authority()));
    if let Executable::ContractCall(invocation) = tx.instructions() {
        set.add_read(format!("contract.instance:{}", invocation.contract_address));
        let lifecycle_marker =
            code::contract_lifecycle_state_key(&invocation.contract_address).to_string();
        let lifecycle_key = access_key_from_state_log(&lifecycle_marker);
        set.add_read(lifecycle_key.clone());
        if matches!(
            invocation.entrypoint.as_str(),
            "hajimari" | "始まり" | "kaizen" | "改善"
        ) {
            set.add_write(lifecycle_key);
        }
    }
    (set, source)
}

fn expand_authority_placeholders(set: &mut AccessSet, authority: &AccountId) {
    set.read_keys = set
        .read_keys
        .iter()
        .map(|key| expand_authority_placeholder_key(key, authority))
        .collect();
    set.write_keys = set
        .write_keys
        .iter()
        .map(|key| expand_authority_placeholder_key(key, authority))
        .collect();
}

fn expand_authority_placeholder_key(key: &str, authority: &AccountId) -> String {
    if key == AUTHORITY_ACCOUNT_KEY {
        return key_account(authority);
    }
    if let Some(rest) = key.strip_prefix("asset:")
        && let Some(definition_raw) = rest.strip_suffix(":$authority")
        && let Ok(definition) = AssetDefinitionId::parse_address_literal(definition_raw)
    {
        return key_asset(&AssetId::of(definition, authority.clone()));
    }
    if let Some(key_raw) = key.strip_prefix("account.detail:$authority:")
        && let Ok(name) = key_raw.parse::<Name>()
    {
        return key_account_detail(authority, &name);
    }
    if let Some(role_raw) = key.strip_prefix("role.binding:$authority:")
        && let Ok(role) = role_raw.parse::<RoleId>()
    {
        return key_role_binding(authority, &role);
    }
    if let Some(permission) = key.strip_prefix("perm.account:$authority:")
        && !permission.is_empty()
    {
        return format!("perm.account:{authority}:{permission}");
    }
    key.to_owned()
}

fn is_authority_placeholder_key(key: &str) -> bool {
    if key == AUTHORITY_ACCOUNT_KEY {
        return true;
    }
    if let Some(rest) = key.strip_prefix("asset:")
        && let Some(definition_raw) = rest.strip_suffix(":$authority")
    {
        return AssetDefinitionId::parse_address_literal(definition_raw).is_ok();
    }
    if let Some(key_raw) = key.strip_prefix("account.detail:$authority:") {
        return key_raw.parse::<Name>().is_ok();
    }
    if let Some(role_raw) = key.strip_prefix("role.binding:$authority:") {
        return role_raw.parse::<RoleId>().is_ok();
    }
    if let Some(permission) = key.strip_prefix("perm.account:$authority:") {
        return !permission.is_empty();
    }
    false
}

fn entrypoint_access_set_if_safe(
    contract: &ivm::PreparedContract,
    entrypoint: &EntrypointDescriptor,
) -> Option<AccessSet> {
    if !entrypoint_access_hints_are_complete(entrypoint) {
        return None;
    }
    let mut set = hint_access_set_with_dynamic_if_safe(
        contract,
        &entrypoint.read_keys,
        &entrypoint.write_keys,
        &[],
        &[],
        Some(&entrypoint.name),
    )?;
    if entrypoint_requires_authorization_read(entrypoint) {
        set.add_read(AUTHORIZATION_EPOCH_KEY.to_owned());
    }
    Some(set)
}

fn entrypoint_requires_authorization_read(entrypoint: &EntrypointDescriptor) -> bool {
    entrypoint.permission.is_some()
        || matches!(
            entrypoint.kind,
            iroha_data_model::smart_contract::manifest::EntryPointKind::Hajimari
                | iroha_data_model::smart_contract::manifest::EntryPointKind::Kaizen
        )
}

fn entrypoint_access_hints_are_complete(entrypoint: &EntrypointDescriptor) -> bool {
    entrypoint.access_hints_complete == Some(true) && entrypoint.access_hints_skipped.is_empty()
}

#[cfg(test)]
fn hint_access_set_if_safe(
    bytecode: &[u8],
    read_keys: &[String],
    write_keys: &[String],
) -> Option<AccessSet> {
    let prepared = ivm::prepare_contract(Arc::<[u8]>::from(bytecode)).ok()?;
    hint_access_set_with_dynamic_if_safe(&prepared, read_keys, write_keys, &[], &[], None)
}

#[cfg(test)]
fn entrypoint_access_set_from_bytecode_if_safe(
    bytecode: &[u8],
    entrypoint: &EntrypointDescriptor,
) -> Option<AccessSet> {
    let prepared = ivm::prepare_contract(Arc::<[u8]>::from(bytecode)).ok()?;
    entrypoint_access_set_if_safe(&prepared, entrypoint)
}

#[cfg(test)]
fn manifest_hint_access_set_from_bytecode_if_safe(
    bytecode: &[u8],
    hints: &iroha_data_model::smart_contract::manifest::AccessSetHints,
) -> Option<AccessSet> {
    let prepared = ivm::prepare_contract(Arc::<[u8]>::from(bytecode)).ok()?;
    manifest_hint_access_set_if_safe(&prepared, hints)
}

#[cfg(test)]
fn manifest_access_set_from_bytecode(
    manifest: &ContractManifest,
    code_hash: IrohaHash,
    bytecode: &[u8],
    cache_enabled: bool,
    requested_entrypoint: Option<&str>,
) -> Option<(AccessSet, AccessSetSource)> {
    let prepared = ivm::prepare_contract(Arc::<[u8]>::from(bytecode)).ok()?;
    manifest_access_set(
        manifest,
        code_hash,
        &prepared,
        cache_enabled,
        requested_entrypoint,
    )
}

fn manifest_hint_access_set_if_safe(
    contract: &ivm::PreparedContract,
    hints: &iroha_data_model::smart_contract::manifest::AccessSetHints,
) -> Option<AccessSet> {
    // Dynamic hints currently identify only a base key and do not carry enough
    // information to prove that every concrete state key conflicts with it.
    // Keep them advisory until that relationship is represented explicitly.
    if !hints.dynamic_reads.is_empty() || !hints.dynamic_writes.is_empty() {
        return None;
    }
    hint_access_set_with_dynamic_if_safe(
        contract,
        &hints.read_keys,
        &hints.write_keys,
        &hints.dynamic_reads,
        &hints.dynamic_writes,
        None,
    )
}

fn hint_access_set_with_dynamic_if_safe(
    contract: &ivm::PreparedContract,
    read_keys: &[String],
    write_keys: &[String],
    dynamic_reads: &[DynamicAccessHint],
    dynamic_writes: &[DynamicAccessHint],
    entrypoint: Option<&str>,
) -> Option<AccessSet> {
    let set = access_set_from_hint_keys(read_keys, write_keys, dynamic_reads, dynamic_writes)?;
    let global_read = read_keys.iter().any(|key| key == "*");
    let global_write = write_keys.iter().any(|key| key == "*");
    if global_write {
        return Some(set);
    }
    let report = ivm::analysis::analyze_prepared(contract);
    let state_read_wildcard = read_keys.iter().any(|key| key == "state:*")
        || write_keys.iter().any(|key| key == "state:*");
    let state_write_wildcard = write_keys.iter().any(|key| key == "state:*");
    let static_state = ivm::analysis::analyze_prepared_static_state_accesses(contract, entrypoint);
    if let Some(static_state) = static_state.as_ref() {
        let read_claims_cover = |key: &str| {
            global_read
                || state_read_wildcard
                || read_keys
                    .iter()
                    .chain(write_keys)
                    .any(|claim| state_claim_covers_key(claim, key))
        };
        let write_claims_cover = |key: &str| {
            global_write
                || state_write_wildcard
                || write_keys
                    .iter()
                    .any(|claim| state_claim_covers_key(claim, key))
        };
        let exact_claims_cover = static_state.complete
            && static_state
                .read_keys
                .iter()
                .all(|key| read_claims_cover(key))
            && static_state
                .write_keys
                .iter()
                .all(|key| write_claims_cover(key));
        let conservative_claims_cover =
            (!static_state.has_state_reads || state_read_wildcard || global_read)
                && (!static_state.has_state_writes || state_write_wildcard || global_write);
        if !(global_write || exact_claims_cover || conservative_claims_cover) {
            return None;
        }
    }
    for syscall in &report.syscalls {
        use ivm::syscalls::SyscallAccess;

        let covered = match ivm::syscalls::syscall_access(syscall.number) {
            SyscallAccess::None => true,
            SyscallAccess::StateRead => {
                static_state.is_some() || state_read_wildcard || global_read
            }
            SyscallAccess::StateWrite => {
                static_state.is_some() || state_write_wildcard || global_write
            }
            SyscallAccess::LedgerRead => global_read,
            SyscallAccess::LedgerWrite | SyscallAccess::Dynamic => false,
        };
        if !covered {
            return None;
        }
    }
    Some(set)
}

fn state_claim_covers_key(claim: &str, key: &str) -> bool {
    if claim == key || claim == "state:*" {
        return true;
    }
    let Some(base) = claim
        .strip_prefix("state:")
        .and_then(|rest| rest.strip_suffix("[*]"))
    else {
        return false;
    };
    key.strip_prefix("state:").is_some_and(|rest| {
        rest == base
            || rest
                .strip_prefix(base)
                .is_some_and(|suffix| suffix.starts_with('/'))
    })
}

fn select_entrypoint<'a>(
    entrypoints: &'a [EntrypointDescriptor],
    requested_entrypoint: Option<&str>,
) -> Option<&'a EntrypointDescriptor> {
    if entrypoints.is_empty() {
        return None;
    }
    if let Some(requested) = requested_entrypoint {
        return entrypoints.iter().find(|entry| entry.name == requested);
    }
    None
}

/// Normalize manifest/entrypoint hint keys into canonical WSV keys plus state keys.
#[allow(clippy::too_many_lines)]
fn access_set_from_hint_keys(
    read_keys: &[String],
    write_keys: &[String],
    dynamic_reads: &[DynamicAccessHint],
    dynamic_writes: &[DynamicAccessHint],
) -> Option<AccessSet> {
    let mut advisory = StateAccessSetAdvisory::default();
    let mut state_reads: BTreeSet<String> = BTreeSet::new();
    let mut state_writes: BTreeSet<String> = BTreeSet::new();
    let ingest = |raw: &str,
                  canonical: &mut Vec<CanonicalStateKey>,
                  state_keys: &mut BTreeSet<String>|
     -> Option<()> {
        if raw == "*" {
            state_keys.insert(raw.to_owned());
            return Some(());
        }
        if let Some(rest) = raw.strip_prefix("state:") {
            if rest.is_empty() {
                return None;
            }
            state_keys.insert(raw.to_owned());
            return Some(());
        }
        if let Some(rest) = raw.strip_prefix("zk:election:") {
            if rest.is_empty() || rest.contains('*') {
                return None;
            }
            state_keys.insert(raw.to_owned());
            return Some(());
        }
        if let Some(rest) = raw.strip_prefix("zk_asset:") {
            AssetDefinitionId::parse_address_literal(rest).ok()?;
            state_keys.insert(raw.to_owned());
            return Some(());
        }
        if is_authority_placeholder_key(raw) {
            state_keys.insert(raw.to_owned());
            return Some(());
        }
        if raw == ACCOUNT_WILDCARD_KEY {
            state_keys.insert(raw.to_owned());
            return Some(());
        }
        if raw == ASSET_WILDCARD_KEY || raw == ASSET_DEF_WILDCARD_KEY {
            state_keys.insert(raw.to_owned());
            return Some(());
        }
        if let Some(rest) = raw.strip_prefix("account.detail:") {
            let mut parsed: Option<AccountMetadataKey> = None;
            for split in [rest.split_once(':'), rest.rsplit_once(':')] {
                let Some((id_raw, key_raw)) = split else {
                    continue;
                };
                let Ok(key) = key_raw.parse::<Name>() else {
                    continue;
                };
                match AccountId::parse_encoded(id_raw)
                    .map(iroha_data_model::account::ParsedAccountId::into_account_id)
                {
                    Ok(id) => {
                        parsed = Some(AccountMetadataKey { id, key });
                        break;
                    }
                    Err(_) => continue,
                }
            }
            match parsed {
                Some(key) => {
                    canonical.push(CanonicalStateKey::AccountMetadata(key));
                }
                None => return None,
            }
            return Some(());
        }
        if let Some(rest) = raw.strip_prefix("domain.detail:") {
            let (id, key) = rest.split_once(':')?;
            let id = DomainId::parse_fully_qualified(id).ok()?;
            let key: Name = key.parse().ok()?;
            canonical.push(CanonicalStateKey::DomainMetadata(DomainMetadataKey {
                id,
                key,
            }));
            return Some(());
        }
        if let Some(rest) = raw.strip_prefix("asset_def.detail:") {
            let (id, key) = rest.split_once(':')?;
            let id = AssetDefinitionId::parse_address_literal(id).ok()?;
            let key: Name = key.parse().ok()?;
            canonical.push(CanonicalStateKey::AssetDefinitionMetadata(
                AssetDefinitionMetadataKey { id, key },
            ));
            return Some(());
        }
        if let Some(rest) = raw.strip_prefix("asset.detail:") {
            let mut parsed: Option<AssetMetadataKey> = None;
            for split in [rest.split_once(':'), rest.rsplit_once(':')] {
                let Some((id_raw, key_raw)) = split else {
                    continue;
                };
                let Ok(key) = key_raw.parse::<Name>() else {
                    continue;
                };
                match AssetId::parse_literal(id_raw) {
                    Ok(id) => {
                        parsed = Some(AssetMetadataKey { id, key });
                        break;
                    }
                    Err(_) => continue,
                }
            }
            match parsed {
                Some(key) => {
                    canonical.push(CanonicalStateKey::AssetMetadata(key));
                }
                None => return None,
            }
            return Some(());
        }
        if let Some(rest) = raw.strip_prefix("nft.detail:") {
            let (id, key) = rest.split_once(':')?;
            let id: NftId = id.parse().ok()?;
            let key: Name = key.parse().ok()?;
            canonical.push(CanonicalStateKey::NftMetadata(NftMetadataKey { id, key }));
            return Some(());
        }
        if let Some(rest) = raw.strip_prefix("rwa.detail:") {
            let (id, key) = rest.split_once(':')?;
            let id: RwaId = id.parse().ok()?;
            let key: Name = key.parse().ok()?;
            canonical.push(CanonicalStateKey::RwaMetadata(RwaMetadataKey { id, key }));
            return Some(());
        }
        if let Some(rest) = raw.strip_prefix("trigger.detail:") {
            let (id, key) = rest.split_once(':')?;
            let id: TriggerId = id.parse().ok()?;
            let key: Name = key.parse().ok()?;
            canonical.push(CanonicalStateKey::TriggerMetadata(TriggerMetadataKey {
                id,
                key,
            }));
            return Some(());
        }
        if let Some(rest) = raw.strip_prefix("role.binding:") {
            let mut parsed: Option<AccountRoleKey> = None;
            for split in [rest.split_once(':'), rest.rsplit_once(':')] {
                let Some((account_raw, role_raw)) = split else {
                    continue;
                };
                let Ok(role) = role_raw.parse::<RoleId>() else {
                    continue;
                };
                match AccountId::parse_encoded(account_raw)
                    .map(iroha_data_model::account::ParsedAccountId::into_account_id)
                {
                    Ok(account) => {
                        parsed = Some(AccountRoleKey { account, role });
                        break;
                    }
                    Err(_) => continue,
                }
            }
            match parsed {
                Some(key) => {
                    canonical.push(CanonicalStateKey::AccountRole(key));
                }
                None => return None,
            }
            return Some(());
        }
        if let Some(rest) = raw.strip_prefix("account:") {
            match AccountId::parse_encoded(rest)
                .map(iroha_data_model::account::ParsedAccountId::into_account_id)
            {
                Ok(id) => canonical.push(CanonicalStateKey::Account(id)),
                Err(_) => return None,
            }
            return Some(());
        }
        if let Some(rest) = raw.strip_prefix("domain:") {
            let id = DomainId::parse_fully_qualified(rest).ok()?;
            canonical.push(CanonicalStateKey::Domain(id));
            return Some(());
        }
        if let Some(rest) = raw.strip_prefix("asset_def:") {
            if let Ok(id) = AssetDefinitionId::parse_address_literal(rest) {
                canonical.push(CanonicalStateKey::AssetDefinition(id));
            } else {
                return None;
            }
            return Some(());
        }
        if let Some(rest) = raw.strip_prefix("asset:") {
            match AssetId::parse_literal(rest) {
                Ok(id) => canonical.push(CanonicalStateKey::Asset(id)),
                Err(_) => return None,
            }
            return Some(());
        }
        if let Some(rest) = raw.strip_prefix("nft:") {
            let id: NftId = rest.parse().ok()?;
            canonical.push(CanonicalStateKey::Nft(id));
            return Some(());
        }
        if let Some(rest) = raw.strip_prefix("rwa:") {
            let id: RwaId = rest.parse().ok()?;
            canonical.push(CanonicalStateKey::Rwa(id));
            return Some(());
        }
        if let Some(rest) = raw.strip_prefix("trigger:") {
            let id: TriggerId = rest.parse().ok()?;
            canonical.push(CanonicalStateKey::Trigger(id));
            return Some(());
        }
        if let Some(rest) = raw.strip_prefix("role:") {
            let id: RoleId = rest.parse().ok()?;
            canonical.push(CanonicalStateKey::Role(id));
            return Some(());
        }
        if let Some(rest) = raw.strip_prefix("txqueue:") {
            let hash: iroha_crypto::HashOf<SignedTransaction> = rest.parse().ok()?;
            canonical.push(CanonicalStateKey::TxQueue(TxQueueKey { hash }));
            return Some(());
        }
        None
    };

    for key in read_keys {
        ingest(key, &mut advisory.reads, &mut state_reads)?;
    }
    for key in write_keys {
        ingest(key, &mut advisory.writes, &mut state_writes)?;
    }
    for hint in dynamic_reads {
        ingest_dynamic_hint(hint, &mut state_reads)?;
    }
    for hint in dynamic_writes {
        ingest_dynamic_hint(hint, &mut state_writes)?;
        ingest_dynamic_hint(hint, &mut state_reads)?;
    }

    advisory.canonicalize();

    let render = |key: &CanonicalStateKey| -> AccessKey {
        match key {
            CanonicalStateKey::Domain(id) => format!("domain:{id}"),
            CanonicalStateKey::Account(id) => format!("account:{id}"),
            CanonicalStateKey::Asset(id) => format!("asset:{id}"),
            CanonicalStateKey::AssetDefinition(id) => format!("asset_def:{id}"),
            CanonicalStateKey::Nft(id) => format!("nft:{id}"),
            CanonicalStateKey::Rwa(id) => format!("rwa:{id}"),
            CanonicalStateKey::Trigger(id) => format!("trigger:{id}"),
            CanonicalStateKey::Role(id) => format!("role:{id}"),
            CanonicalStateKey::AccountPermissions(id) => format!("perm.account:{id}"),
            CanonicalStateKey::AccountRole(key) => {
                format!("role.binding:{}:{}", key.account, key.role)
            }
            CanonicalStateKey::TxQueue(key) => format!("txqueue:{}", key.hash),
            CanonicalStateKey::DomainMetadata(key) => {
                format!("domain.detail:{}:{}", key.id, key.key)
            }
            CanonicalStateKey::AccountMetadata(key) => {
                format!("account.detail:{}:{}", key.id, key.key)
            }
            CanonicalStateKey::AssetDefinitionMetadata(key) => {
                format!("asset_def.detail:{}:{}", key.id, key.key)
            }
            CanonicalStateKey::AssetMetadata(key) => format!("asset.detail:{}:{}", key.id, key.key),
            CanonicalStateKey::NftMetadata(key) => format!("nft.detail:{}:{}", key.id, key.key),
            CanonicalStateKey::RwaMetadata(key) => format!("rwa.detail:{}:{}", key.id, key.key),
            CanonicalStateKey::TriggerMetadata(key) => {
                format!("trigger.detail:{}:{}", key.id, key.key)
            }
        }
    };

    let mut set = AccessSet::new();
    for key in advisory.reads {
        set.add_read(render(&key));
    }
    for key in advisory.writes {
        set.add_write(render(&key));
    }
    for key in state_reads {
        set.add_read(key);
    }
    for key in state_writes {
        set.add_write(key);
    }
    Some(set)
}

fn ingest_dynamic_hint(hint: &DynamicAccessHint, state_keys: &mut BTreeSet<String>) -> Option<()> {
    ivm::access_hints::validate_dynamic_access_hint_v1(hint).ok()?;
    state_keys.insert(hint.base_key.clone());
    Some(())
}

fn derive_from_isi_batch_with_state<R>(batch: &[InstructionBox], state_ro: Option<&R>) -> AccessSet
where
    R: StateReadOnly + QueryStateSource,
{
    if let Some(set) = derive_simple_asset_transfer_batch(batch) {
        return set;
    }

    let mut set = AccessSet::new();
    let max_depth = state_ro
        .map(|view| u16::from(view.world().parameters().smart_contract().execution_depth()))
        .unwrap_or(0);
    let mut visited_triggers = BTreeSet::new();
    for instr in batch {
        set.union_with(derive_from_instruction(
            instr,
            state_ro,
            &mut visited_triggers,
            0,
            max_depth,
        ));
    }
    set
}

fn derive_simple_asset_transfer_batch(batch: &[InstructionBox]) -> Option<AccessSet> {
    let mut set = AccessSet::new();
    for instr in batch {
        let transfer = instr.as_any().downcast_ref::<TransferBox>()?;
        let TransferBox::Asset(transfer) = transfer else {
            return None;
        };
        let source_id = transfer.source.clone();
        let destination_id = AssetId::of(
            transfer.source.definition.clone(),
            transfer.destination.clone(),
        );
        add_asset_rw(&mut set, &source_id);
        add_asset_rw(&mut set, &destination_id);
    }
    Some(set)
}

#[allow(clippy::too_many_lines)]
fn derive_from_instruction<R>(
    instr: &InstructionBox,
    state_ro: Option<&R>,
    visited_triggers: &mut BTreeSet<TriggerId>,
    depth: u16,
    max_depth: u16,
) -> AccessSet
where
    R: StateReadOnly + QueryStateSource,
{
    let mut set = AccessSet::new();
    let any = instr.as_any();

    // Logging is side-effect-free; keep it conflict-free.
    if any.downcast_ref::<Log>().is_some() {
        return set;
    }
    if let Some(submit) = any.downcast_ref::<iroha_data_model::isi::bridge::SubmitBridgeProof>() {
        return derive_submit_bridge_proof_access(submit);
    }
    if let Some(record) = any.downcast_ref::<iroha_data_model::isi::bridge::RecordBridgeReceipt>() {
        return derive_record_bridge_receipt_access(record);
    }
    if let Some(record) = any.downcast_ref::<iroha_data_model::isi::bridge::RecordSccpMessage>() {
        return derive_sccp_outbound_message_access(record);
    }

    // Transfers
    if let Some(tb) = any.downcast_ref::<TransferBox>() {
        match tb {
            TransferBox::Asset(t) => {
                // source: AssetId, destination: AccountId
                let src = t.source.clone();
                let dst = AssetId::of(t.source.definition.clone(), t.destination.clone());
                add_asset_rw(&mut set, &src);
                add_asset_rw(&mut set, &dst);
            }
            TransferBox::Domain(t) => {
                add_domain_rw(&mut set, &t.object);
                add_account_r(&mut set, &t.source);
                add_account_r(&mut set, &t.destination);
            }
            TransferBox::AssetDefinition(t) => {
                add_asset_def_rw(&mut set, &t.object);
                add_account_r(&mut set, &t.source);
                add_account_r(&mut set, &t.destination);
            }
            TransferBox::Nft(t) => {
                add_nft_rw(&mut set, &t.object);
                add_account_r(&mut set, &t.source);
                add_account_r(&mut set, &t.destination);
            }
        }
        return set;
    }

    if let Some(rb) = any.downcast_ref::<iroha_data_model::isi::rwa::RwaInstructionBox>() {
        use iroha_data_model::isi::rwa::RwaInstructionBox;

        match rb {
            RwaInstructionBox::Register(r) => {
                add_domain_rw(&mut set, r.rwa.domain());
            }
            RwaInstructionBox::Transfer(t) => {
                add_rwa_rw(&mut set, t.rwa());
                add_account_r(&mut set, t.source());
                add_account_r(&mut set, t.destination());
            }
            RwaInstructionBox::Merge(m) => {
                for parent in m.parents() {
                    add_rwa_rw(&mut set, parent.rwa());
                }
            }
            RwaInstructionBox::Redeem(r) => add_rwa_rw(&mut set, r.rwa()),
            RwaInstructionBox::Freeze(r) => add_rwa_rw(&mut set, r.rwa()),
            RwaInstructionBox::Unfreeze(r) => add_rwa_rw(&mut set, r.rwa()),
            RwaInstructionBox::Hold(r) => add_rwa_rw(&mut set, r.rwa()),
            RwaInstructionBox::Release(r) => add_rwa_rw(&mut set, r.rwa()),
            RwaInstructionBox::ForceTransfer(r) => {
                add_rwa_rw(&mut set, r.rwa());
                add_account_r(&mut set, r.destination());
            }
            RwaInstructionBox::SetControls(r) => add_rwa_rw(&mut set, r.rwa()),
            RwaInstructionBox::SetKeyValue(r) => add_rwa_detail_rw(&mut set, &r.object, &r.key),
            RwaInstructionBox::RemoveKeyValue(r) => add_rwa_detail_rw(&mut set, &r.object, &r.key),
        }
        return set;
    }

    // Mint
    if let Some(mb) = any.downcast_ref::<MintBox>() {
        match mb {
            MintBox::Asset(m) => {
                add_asset_rw(&mut set, &m.destination);
                add_asset_def_rw(&mut set, m.destination.definition());
            }
            MintBox::TriggerRepetitions(m) => {
                add_trigger_rw(&mut set, &m.destination);
            }
        }
        return set;
    }

    // Burn
    if let Some(bb) = any.downcast_ref::<BurnBox>() {
        match bb {
            BurnBox::Asset(b) => {
                add_asset_rw(&mut set, &b.destination);
                add_asset_def_rw(&mut set, b.destination.definition());
            }
            BurnBox::TriggerRepetitions(b) => {
                add_trigger_rw(&mut set, &b.destination);
            }
        }
        return set;
    }

    if any
        .downcast_ref::<iroha_data_model::isi::SetAssetDefinitionBalancePolicy>()
        .is_some()
    {
        return AccessSet::global();
    }

    // Set / Remove key-values
    if let Some(sb) = any.downcast_ref::<SetKeyValueBox>() {
        match sb {
            SetKeyValueBox::Account(s) => {
                add_account_detail_rw(&mut set, &s.object, &s.key);
            }
            SetKeyValueBox::Domain(s) => {
                add_domain_detail_rw(&mut set, &s.object, &s.key);
            }
            SetKeyValueBox::AssetDefinition(s) => {
                add_asset_def_detail_rw(&mut set, &s.object, &s.key);
            }
            SetKeyValueBox::Nft(s) => {
                add_nft_detail_rw(&mut set, &s.object, &s.key);
            }
            SetKeyValueBox::Trigger(s) => {
                set.add_read(key_trigger(&s.object));
                set.add_write(format!("trigger.detail:{}:{}", &s.object, &s.key));
            }
        }
        return set;
    }
    if let Some(rb) = any.downcast_ref::<RemoveKeyValueBox>() {
        match rb {
            RemoveKeyValueBox::Account(r) => {
                add_account_detail_rw(&mut set, &r.object, &r.key);
            }
            RemoveKeyValueBox::Domain(r) => {
                add_domain_detail_rw(&mut set, &r.object, &r.key);
            }
            RemoveKeyValueBox::AssetDefinition(r) => {
                add_asset_def_detail_rw(&mut set, &r.object, &r.key);
            }
            RemoveKeyValueBox::Nft(r) => {
                add_nft_detail_rw(&mut set, &r.object, &r.key);
            }
            RemoveKeyValueBox::Trigger(r) => {
                set.add_read(key_trigger(&r.object));
                set.add_write(format!("trigger.detail:{}:{}", &r.object, &r.key));
            }
        }
        return set;
    }

    // Register / Unregister
    if let Some(rb) = any.downcast_ref::<RegisterBox>() {
        match rb {
            RegisterBox::Domain(r) => add_domain_rw(&mut set, &r.object.id().clone()),
            RegisterBox::Account(r) => add_account_rw(&mut set, r.object.id()),
            RegisterBox::AssetDefinition(r) => {
                add_asset_def_rw(&mut set, &r.object.id().clone());
            }
            RegisterBox::Nft(r) => add_nft_rw(&mut set, r.object.id()),
            RegisterBox::Peer(_) => set = AccessSet::global(),
            RegisterBox::Trigger(r) => add_trigger_rw(&mut set, r.object.id()),
            RegisterBox::Role(r) => {
                add_role_rw(&mut set, r.object.id());
                set.add_write(AUTHORIZATION_EPOCH_KEY.to_owned());
            }
        }
        return set;
    }

    // ZK Voting
    if let Some(instr) = any.downcast_ref::<zk::CreateElection>() {
        // Single election record write
        set.add_write(format!("zk:election:{}", instr.election_id()));
        return set;
    }
    if let Some(instr) = any.downcast_ref::<zk::SubmitBallot>() {
        // Write ciphertext history and nullifiers for this election
        let id = instr.election_id();
        set.add_write(format!("zk:election:{id}:ciphertexts"));
        set.add_write(format!("zk:election:{id}:nullifiers"));
        return set;
    }
    if let Some(instr) = any.downcast_ref::<zk::FinalizeElection>() {
        // Write finalized tally for this election
        set.add_write(format!("zk:election:{}:tally", instr.election_id()));
        return set;
    }
    if let Some(instr) = any.downcast_ref::<zk::Unshield>() {
        let asset_id = AssetId::of(instr.asset().clone(), instr.to().clone());
        add_asset_rw(&mut set, &asset_id);
        add_zk_asset_rw(&mut set, instr.asset());
        let Ok(key) = "zk.unshield.last".parse::<Name>() else {
            return AccessSet::global();
        };
        add_asset_def_detail_rw(&mut set, instr.asset(), &key);
        return set;
    }
    if let Some(ub) = any.downcast_ref::<UnregisterBox>() {
        match ub {
            UnregisterBox::Domain(u) => add_domain_rw(&mut set, &u.object),
            UnregisterBox::Account(u) => add_account_rw(&mut set, &u.object),
            UnregisterBox::AssetDefinition(u) => add_asset_def_rw(&mut set, &u.object),
            UnregisterBox::Nft(u) => add_nft_rw(&mut set, &u.object),
            UnregisterBox::Peer(_) => set = AccessSet::global(),
            UnregisterBox::Trigger(u) => add_trigger_rw(&mut set, &u.object),
            UnregisterBox::Role(u) => {
                add_role_rw(&mut set, &u.object);
                set.add_write(AUTHORIZATION_EPOCH_KEY.to_owned());
            }
        }
        return set;
    }

    // Grant
    if let Some(gb) = any.downcast_ref::<GrantBox>() {
        set.add_write(AUTHORIZATION_EPOCH_KEY.to_owned());
        match gb {
            GrantBox::Permission(g) => {
                add_account_rw(&mut set, &g.destination);
                set.add_write(key_perm_account(&g.destination, &g.object));
            }
            GrantBox::Role(g) => {
                add_account_rw(&mut set, &g.destination);
                set.add_read(key_role(&g.object));
                set.add_write(key_role_binding(&g.destination, &g.object));
            }
            GrantBox::RolePermission(g) => {
                add_role_rw(&mut set, &g.destination);
                set.add_write(key_perm_role(&g.destination, &g.object));
            }
        }
        return set;
    }

    // Revoke
    if let Some(rb) = any.downcast_ref::<RevokeBox>() {
        set.add_write(AUTHORIZATION_EPOCH_KEY.to_owned());
        match rb {
            RevokeBox::Permission(r) => {
                add_account_rw(&mut set, &r.destination);
                set.add_write(key_perm_account(&r.destination, &r.object));
            }
            RevokeBox::Role(r) => {
                add_account_rw(&mut set, &r.destination);
                set.add_read(key_role(&r.object));
                set.add_write(key_role_binding(&r.destination, &r.object));
            }
            RevokeBox::RolePermission(r) => {
                add_role_rw(&mut set, &r.destination);
                set.add_write(key_perm_role(&r.destination, &r.object));
            }
        }
        return set;
    }

    // Execute trigger
    if let Some(exe) = any.downcast_ref::<ExecuteTrigger>() {
        // Executing a trigger can mutate its own action (e.g., via Mint::trigger_repetitions or metadata updates),
        // so treat it as a full trigger write to avoid under-reporting conflicts.
        add_trigger_rw(&mut set, &exe.trigger);
        if let Some(view) = state_ro {
            let can_recurse = depth < max_depth && !visited_triggers.contains(&exe.trigger);
            if can_recurse {
                visited_triggers.insert(exe.trigger.clone());
                // Access planning mirrors execution with a counter wider than
                // the `u8` configured limit. `depth < max_depth` proves this
                // successor is representable without wrapping.
                set.union_with(derive_from_trigger_executable(
                    &exe.trigger,
                    view,
                    visited_triggers,
                    depth + 1,
                    max_depth,
                ));
            }
        }
        return set;
    }
    if let Some(act) =
        any.downcast_ref::<iroha_data_model::isi::staking::ActivatePublicLaneValidator>()
    {
        add_public_lane_validator_rw(&mut set, act.lane_id, &act.validator);
        return set;
    }
    if let Some(exit) =
        any.downcast_ref::<iroha_data_model::isi::staking::ExitPublicLaneValidator>()
    {
        add_public_lane_validator_rw(&mut set, exit.lane_id, &exit.validator);
        return set;
    }

    // Fallback: unknown instruction kind — be conservative.
    AccessSet::global()
}

fn derive_from_trigger_executable<R>(
    trigger_id: &TriggerId,
    state_ro: &R,
    visited_triggers: &mut BTreeSet<TriggerId>,
    depth: u16,
    max_depth: u16,
) -> AccessSet
where
    R: StateReadOnly + QueryStateSource,
{
    let mut set = AccessSet::new();
    let triggers = state_ro.world().triggers();
    let Some((executable, metadata)) = triggers.inspect_by_id(trigger_id, |action| {
        (action.executable().clone(), action.metadata().clone())
    }) else {
        return set;
    };
    match executable {
        ExecutableRef::Instructions(instructions) => {
            for instr in instructions.as_ref() {
                set.union_with(derive_from_instruction(
                    instr,
                    Some(state_ro),
                    visited_triggers,
                    depth,
                    max_depth,
                ));
            }
        }
        ExecutableRef::Batch(_) => set.union_with(AccessSet::global()),
        ExecutableRef::ContractCall(invocation) => {
            if let Some(identity) =
                code::fetch_bound_contract_identity(state_ro, &invocation.contract_address)
                && identity.code_hash == invocation.expected_code_hash
                && let Some(contract) = prepared_contract_for_access(state_ro, identity.code_hash)
                && let Some(manifest) = state_ro
                    .world()
                    .contract_manifests()
                    .get(&identity.code_hash)
                && let Some((hinted, _source)) = manifest_access_set(
                    manifest,
                    identity.code_hash,
                    &contract,
                    state_ro.pipeline().access_set_cache_enabled,
                    Some(invocation.entrypoint.as_str()),
                )
            {
                set.union_with(hinted);
            } else {
                set.union_with(AccessSet::global());
            }
        }
        ExecutableRef::Ivm(hash) => {
            let Some((code, code_hash)) = triggers.get_original_contract_with_code_hash(&hash)
            else {
                set.union_with(AccessSet::global());
                return set;
            };
            let requested_entrypoint = requested_contract_entrypoint(&metadata);
            if let Some(hinted) = derive_access_from_ivm_trigger(
                code,
                code_hash,
                requested_entrypoint.as_deref(),
                state_ro,
            ) {
                set.union_with(hinted);
            } else {
                set.union_with(AccessSet::global());
            }
        }
    }
    set
}

fn derive_access_from_ivm_trigger<R>(
    bytecode: &iroha_data_model::transaction::IvmBytecode,
    code_hash: IrohaHash,
    requested_entrypoint: Option<&str>,
    state_ro: &R,
) -> Option<AccessSet>
where
    R: StateReadOnly + QueryStateSource,
{
    let bytecode_ref = bytecode.as_ref();
    let manifest = state_ro.world().contract_manifests().get(&code_hash)?;
    let cache = state_ro.prepared_contract_cache();
    let contract = cache.get_or_prepare(code_hash, bytecode_ref).ok()?;
    manifest_access_set(
        manifest,
        code_hash,
        &contract,
        state_ro.pipeline().access_set_cache_enabled,
        requested_entrypoint,
    )
    .map(|(set, _source)| set)
}

fn key_account(id: &AccountId) -> AccessKey {
    format!("account:{id}")
}
fn key_account_detail(id: &AccountId, key: &Name) -> AccessKey {
    let mut s = String::new();
    let _ = write!(s, "account.detail:{id}:{key}");
    s
}
fn key_domain(id: &DomainId) -> AccessKey {
    format!("domain:{id}")
}
fn key_domain_detail(id: &DomainId, key: &Name) -> AccessKey {
    format!("domain.detail:{id}:{key}")
}
fn key_asset_def(id: &AssetDefinitionId) -> AccessKey {
    format!("asset_def:{id}")
}
fn key_asset_def_detail(id: &AssetDefinitionId, key: &Name) -> AccessKey {
    format!("asset_def.detail:{id}:{key}")
}
fn key_asset(id: &AssetId) -> AccessKey {
    format!("asset:{id}")
}
fn key_zk_asset(id: &AssetDefinitionId) -> AccessKey {
    format!("zk_asset:{id}")
}
fn key_nft(id: &NftId) -> AccessKey {
    format!("nft:{id}")
}
fn key_nft_detail(id: &NftId, key: &Name) -> AccessKey {
    format!("nft.detail:{id}:{key}")
}
fn key_rwa(id: &RwaId) -> AccessKey {
    format!("rwa:{id}")
}
fn key_rwa_detail(id: &RwaId, key: &Name) -> AccessKey {
    format!("rwa.detail:{id}:{key}")
}

fn add_account_r(set: &mut AccessSet, id: &AccountId) {
    set.add_read(ACCOUNT_WILDCARD_KEY.to_owned());
    set.add_read(key_account(id));
}
fn add_domain_r(set: &mut AccessSet, id: &DomainId) {
    set.add_read(key_domain(id));
}
fn add_account_rw(set: &mut AccessSet, id: &AccountId) {
    set.add_read(ACCOUNT_WILDCARD_KEY.to_owned());
    set.add_write(ACCOUNT_WILDCARD_KEY.to_owned());
    let k = key_account(id);
    set.add_read(k.clone());
    set.add_write(k);
}
fn add_account_detail_rw(set: &mut AccessSet, id: &AccountId, key: &Name) {
    set.add_read(key_account(id));
    let d = key_account_detail(id, key);
    set.add_read(d.clone());
    set.add_write(d);
}
fn add_domain_rw(set: &mut AccessSet, id: &DomainId) {
    let k = key_domain(id);
    set.add_read(k.clone());
    set.add_write(k);
}
fn add_domain_detail_rw(set: &mut AccessSet, id: &DomainId, key: &Name) {
    set.add_read(key_domain(id));
    let d = key_domain_detail(id, key);
    set.add_read(d.clone());
    set.add_write(d);
}
fn add_asset_def_rw(set: &mut AccessSet, id: &AssetDefinitionId) {
    set.add_read(ASSET_DEF_WILDCARD_KEY.to_owned());
    set.add_write(ASSET_DEF_WILDCARD_KEY.to_owned());
    if let Some(domain) = id.try_domain() {
        add_domain_r(set, domain);
    }
    let k = key_asset_def(id);
    set.add_read(k.clone());
    set.add_write(k);
}
fn add_asset_def_r(set: &mut AccessSet, id: &AssetDefinitionId) {
    set.add_read(ASSET_DEF_WILDCARD_KEY.to_owned());
    if let Some(domain) = id.try_domain() {
        add_domain_r(set, domain);
    }
    set.add_read(key_asset_def(id));
}
fn add_asset_def_detail_rw(set: &mut AccessSet, id: &AssetDefinitionId, key: &Name) {
    if let Some(domain) = id.try_domain() {
        add_domain_r(set, domain);
    }
    set.add_read(key_asset_def(id));
    let d = key_asset_def_detail(id, key);
    set.add_read(d.clone());
    set.add_write(d);
}
fn add_asset_rw(set: &mut AccessSet, id: &AssetId) {
    set.add_read(ASSET_WILDCARD_KEY.to_owned());
    set.add_write(ASSET_WILDCARD_KEY.to_owned());
    let k = key_asset(id);
    set.add_read(k.clone());
    set.add_write(k);
    // Asset operations rely on the owning account/domain and definition state.
    add_account_r(set, id.account());
    if let Some(domain) = id.definition().try_domain() {
        add_domain_r(set, domain);
    }
    add_asset_def_r(set, id.definition());
}
fn add_zk_asset_rw(set: &mut AccessSet, id: &AssetDefinitionId) {
    let k = key_zk_asset(id);
    set.add_read(k.clone());
    set.add_write(k);
}
fn add_nft_rw(set: &mut AccessSet, id: &NftId) {
    let k = key_nft(id);
    set.add_read(k.clone());
    set.add_write(k);
}
fn add_nft_detail_rw(set: &mut AccessSet, id: &NftId, key: &Name) {
    set.add_read(key_nft(id));
    let d = key_nft_detail(id, key);
    set.add_read(d.clone());
    set.add_write(d);
}
fn add_rwa_rw(set: &mut AccessSet, id: &RwaId) {
    let k = key_rwa(id);
    set.add_read(k.clone());
    set.add_write(k);
}
fn add_rwa_detail_rw(set: &mut AccessSet, id: &RwaId, key: &Name) {
    set.add_read(key_rwa(id));
    let d = key_rwa_detail(id, key);
    set.add_read(d.clone());
    set.add_write(d);
}

fn key_role(id: &RoleId) -> AccessKey {
    format!("role:{id}")
}
fn key_role_binding(account: &AccountId, role: &RoleId) -> AccessKey {
    format!("role.binding:{account}:{role}")
}
fn key_perm_account(account: &AccountId, perm: &permission::Permission) -> AccessKey {
    format!("perm.account:{}:{}", account, perm.name())
}
fn key_perm_role(role: &RoleId, perm: &permission::Permission) -> AccessKey {
    format!("perm.role:{}:{}", role, perm.name())
}
fn add_role_rw(set: &mut AccessSet, id: &RoleId) {
    let k = key_role(id);
    set.add_read(k.clone());
    set.add_write(k);
}
fn key_trigger(id: &TriggerId) -> AccessKey {
    format!("trigger:{id}")
}
fn key_trigger_repetitions(id: &TriggerId) -> AccessKey {
    format!("trigger.repetitions:{id}")
}
fn key_public_lane_validator(lane: LaneId, validator: &AccountId) -> AccessKey {
    format!("nexus.validator:{lane}:{validator}")
}
fn add_public_lane_validator_rw(set: &mut AccessSet, lane: LaneId, validator: &AccountId) {
    let k = key_public_lane_validator(lane, validator);
    set.add_read(k.clone());
    set.add_write(k);
}
fn add_trigger_rw(set: &mut AccessSet, id: &TriggerId) {
    let key = key_trigger(id);
    set.add_read(key.clone());
    set.add_write(key);
    set.add_write(key_trigger_repetitions(id));
}

fn tx_gas_limit(tx: &SignedTransaction) -> Result<u64, String> {
    transaction_gas_limit(tx).ok_or_else(|| "missing gas limit in fee payment intent".to_owned())
}

fn derive_from_ivm_dynamic<R>(
    bytecode: &[u8],
    authority: &AccountId,
    metadata: &Metadata,
    state_ro: &R,
    gas_limit: u64,
) -> Result<AccessSet, String>
where
    R: StateReadOnly + QueryStateSource,
{
    let selector = crate::executor::requested_contract_entrypoint(metadata)
        .map_err(|error| error.to_string())?;
    let authorization = if let Some(selector) = selector.as_deref() {
        let code_hash = ivm::contract_code_hash(bytecode);
        let identity = crate::executor::require_raw_contract_runtime_identity(
            state_ro.world(),
            code_hash,
            metadata,
        )
        .map_err(|error| error.to_string())?;
        let prepared = ivm::prepare_contract(Arc::<[u8]>::from(bytecode))
            .map_err(|error| format!("failed to prepare raw contract artifact: {error}"))?;
        if prepared.code_hash() != identity.code_hash {
            return Err("raw contract bytecode no longer matches its live binding".to_owned());
        }
        Some(
            crate::executor::authorize_prepared_raw_contract_selector(
                state_ro.world(),
                authority,
                &prepared,
                selector,
                &identity,
            )
            .map_err(|error| error.to_string())?,
        )
    } else {
        crate::smartcontracts::ivm::validate_generic_execution_context(
            state_ro.world(),
            metadata,
            ivm::contract_code_hash(bytecode),
        )
        .map_err(|error| error.to_string())?;
        None
    };
    let contract_call_context =
        parse_contract_call_execution_context(metadata, bytecode, gas_limit, authorization)?;
    derive_from_ivm_dynamic_with_context(
        bytecode,
        authority,
        contract_call_context,
        state_ro,
        gas_limit,
    )
}

fn derive_from_prepared_ivm_dynamic<R>(
    contract: &ivm::PreparedContract,
    authority: &AccountId,
    metadata: &Metadata,
    state_ro: &R,
    gas_limit: u64,
) -> Result<AccessSet, String>
where
    R: StateReadOnly + QueryStateSource,
{
    let selector = crate::executor::requested_contract_entrypoint(metadata)
        .map_err(|error| error.to_string())?;
    let authorization = if let Some(selector) = selector.as_deref() {
        let identity = crate::executor::require_raw_contract_runtime_identity(
            state_ro.world(),
            contract.code_hash(),
            metadata,
        )
        .map_err(|error| error.to_string())?;
        Some(
            crate::executor::authorize_prepared_raw_contract_selector(
                state_ro.world(),
                authority,
                contract,
                selector,
                &identity,
            )
            .map_err(|error| error.to_string())?,
        )
    } else {
        crate::smartcontracts::ivm::validate_generic_execution_context(
            state_ro.world(),
            metadata,
            contract.code_hash(),
        )
        .map_err(|error| error.to_string())?;
        None
    };
    let contract_call_context = parse_prepared_contract_call_execution_context(
        metadata,
        contract,
        gas_limit,
        authorization,
    )?;
    derive_from_prepared_ivm_dynamic_with_context(
        contract,
        authority,
        contract_call_context,
        state_ro,
        gas_limit,
    )
}

#[derive(Clone, Copy)]
enum DynamicIvmProgram<'a> {
    Raw(&'a [u8]),
    Prepared(&'a ivm::PreparedContract),
}

fn derive_from_ivm_dynamic_with_context<R>(
    bytecode: &[u8],
    authority: &AccountId,
    contract_call_context: Option<ContractCallExecutionContext>,
    state_ro: &R,
    gas_limit: u64,
) -> Result<AccessSet, String>
where
    R: StateReadOnly + QueryStateSource,
{
    derive_from_ivm_dynamic_with_source(
        DynamicIvmProgram::Raw(bytecode),
        authority,
        contract_call_context,
        state_ro,
        gas_limit,
    )
}

fn derive_from_prepared_ivm_dynamic_with_context<R>(
    contract: &ivm::PreparedContract,
    authority: &AccountId,
    contract_call_context: Option<ContractCallExecutionContext>,
    state_ro: &R,
    gas_limit: u64,
) -> Result<AccessSet, String>
where
    R: StateReadOnly + QueryStateSource,
{
    derive_from_ivm_dynamic_with_source(
        DynamicIvmProgram::Prepared(contract),
        authority,
        contract_call_context,
        state_ro,
        gas_limit,
    )
}

fn derive_from_ivm_dynamic_with_source<R>(
    program: DynamicIvmProgram<'_>,
    authority: &AccountId,
    contract_call_context: Option<ContractCallExecutionContext>,
    state_ro: &R,
    gas_limit: u64,
) -> Result<AccessSet, String>
where
    R: StateReadOnly + QueryStateSource,
{
    // Execute VM with CoreHost to collect queued ISIs; do not apply.
    if let DynamicIvmProgram::Raw(bytecode) = program {
        ivm::ProgramMetadata::parse(bytecode).map_err(|e| format!("ivm.metadata: {e}"))?;
    }
    if let Some(context) = contract_call_context.as_ref() {
        match (&context.entrypoint, &context.authorization) {
            (Some(entrypoint), Some(authorization)) => {
                if authorization.entrypoint != *entrypoint
                    || authorization.permission != context.entrypoint_permission
                {
                    return Err(
                        "contract prepass authorization does not match the selected entrypoint"
                            .to_owned(),
                    );
                }
                authorization
                    .validate_for_authority(state_ro.world(), authority)
                    .map_err(|error| error.to_string())?;
            }
            (Some(_), None) => {
                return Err(
                    "contract entrypoint prepass requires an authorized live contract binding"
                        .to_owned(),
                );
            }
            (None, Some(_)) => {
                return Err(
                    "legacy IVM prepass must not carry contract entrypoint authorization"
                        .to_owned(),
                );
            }
            (None, None) => {}
        }
    }
    let mut vm = ivm::IVM::new(gas_limit);
    let heap_limit = state_ro
        .world()
        .parameters()
        .smart_contract()
        .memory()
        .get();
    vm.memory
        .set_heap_max_limit(heap_limit)
        .map_err(|e| format!("ivm.heap_limit: {e}"))?;
    // Supply accounts snapshot for vendor helpers to become deterministic.
    let accounts = state_ro.accounts_snapshot();
    let mut host = if let Some(context) = contract_call_context.as_ref() {
        crate::smartcontracts::ivm::host::CoreHostImpl::with_accounts_and_argument_record(
            authority.clone(),
            Arc::clone(&accounts),
            context.argument_record.clone(),
        )
    } else {
        crate::smartcontracts::ivm::host::CoreHostImpl::with_accounts(
            authority.clone(),
            Arc::clone(&accounts),
        )
    }
    .with_access_logging();
    host.set_output_limits_from_parameters(state_ro.world().parameters().smart_contract());
    host.set_prepared_contract_cache(state_ro.prepared_contract_cache());
    host.hydrate_axt_state(state_ro)
        .map_err(|e| format!("ivm.axt_state: {e}"))?;
    #[cfg(feature = "telemetry")]
    host.set_telemetry(state_ro.metrics().clone());
    host.set_crypto_config(state_ro.crypto());
    host.set_zk_config(state_ro.zk());
    host.set_public_inputs_from_parameters(state_ro.world().parameters());
    host.set_vrf_epoch_seeds_from_world(state_ro.world());
    host.set_query_state(state_ro);
    host.set_chain_id(state_ro.chain_id());
    if let Some(authorization) = contract_call_context
        .as_ref()
        .and_then(|context| context.authorization.as_ref())
    {
        let contract_subject = crate::smartcontracts::code::bound_contract_subject_from_world(
            state_ro.world(),
            &authorization.contract_address,
        )
        .ok_or_else(|| {
            format!(
                "contract instance `{}` has no valid subject binding",
                authorization.contract_address
            )
        })?;
        host.bind_contract_runtime_context(contract_subject, authorization.clone());
    } else {
        host.set_generic_execution();
    }
    host.set_zk_snapshots_from_world(state_ro.world(), state_ro.zk())
        .map_err(|e| format!("ivm.zk_snapshots: {e}"))?;
    host.begin_tx(&ivm::parallel::StateAccessSet::default())
        .map_err(|e| format!("ivm.begin_tx: {e}"))?;
    match program {
        DynamicIvmProgram::Raw(bytecode) => vm
            .load_program(bytecode)
            .map_err(|e| format!("ivm.load_program: {e}"))?,
        DynamicIvmProgram::Prepared(contract) => vm
            .load_prepared(contract)
            .map_err(|e| format!("ivm.load_prepared: {e}"))?,
    }
    vm.set_gas_limit(gas_limit);
    apply_contract_call_execution_context(&mut vm, contract_call_context.as_ref())
        .map_err(|e| format!("ivm.contract_call: {e}"))?;
    vm.run_with_host(&mut host)
        .map_err(|e| format!("ivm.run: {e}"))?;
    let mut set = AccessSet::new();
    let mut access_log: Option<ivm::host::AccessLog> = None;
    let max_depth = u16::from(
        state_ro
            .world()
            .parameters()
            .smart_contract()
            .execution_depth(),
    );
    let mut visited_triggers = BTreeSet::new();
    for isi in host.drain_instructions() {
        set.union_with(derive_from_instruction(
            &isi,
            Some(state_ro),
            &mut visited_triggers,
            0,
            max_depth,
        ));
    }
    if host.access_logging_supported() {
        access_log = Some(
            host.finish_tx()
                .map_err(|e| format!("ivm.finish_tx: {e}"))?,
        );
    }
    if let Some(log) = access_log {
        merge_access_log(&mut set, &log);
    }
    if contract_call_context
        .as_ref()
        .and_then(|context| context.entrypoint_permission.as_ref())
        .is_some()
    {
        set.add_read(AUTHORIZATION_EPOCH_KEY.to_owned());
    }
    if set.read_keys.is_empty() && set.write_keys.is_empty() {
        // No syscalls or only helper syscalls: be conservative.
        return Ok(AccessSet::global());
    }
    Ok(set)
}

fn merge_access_log(set: &mut AccessSet, log: &ivm::host::AccessLog) {
    for key in &log.read_keys {
        set.add_read(access_key_from_state_log(key));
    }
    for key in &log.write_keys {
        set.add_write(access_key_from_state_log(key));
    }
}

fn access_key_from_state_log(key: &str) -> AccessKey {
    if key.starts_with("state:") {
        key.to_owned()
    } else {
        format!("state:{key}")
    }
}

#[cfg(test)]
mod tests;
