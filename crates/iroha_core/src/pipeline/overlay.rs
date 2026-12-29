//! Transaction overlay scaffolding.
//!
//! A `TxOverlay` represents the sequence of stateful operations (ISIs) that a
//! transaction intends to perform. In the future, overlays will be created in a
//! read-only execution prepass and later committed in a deterministic order.
//! For now, this module provides a thin wrapper around a list of
//! `InstructionBox` and an `apply` method that executes them via the executor.
//!
//! Future work will extend overlays to be produced by IVM prepasses (draining
//! queued ISIs without mutating state) and to incorporate trigger side effects.
//! For now the type is mostly a thin wrapper that keeps chunking logic and
//! admission limits (`pipeline.overlay_max_*`) in one place.

use core::str::FromStr;
#[cfg(feature = "telemetry")]
use std::time::Instant;
#[cfg(test)]
use std::{
    collections::VecDeque,
    sync::{LazyLock, Mutex},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{Cursor, Seek, SeekFrom, Write},
    mem,
    num::NonZeroU64,
    sync::{Arc, OnceLock},
};

use iroha_config::parameters::actual::QueryCursorMode;
use iroha_crypto::{Hash, streaming::TransportCapabilityResolutionSnapshot};
use iroha_data_model::{
    block::BlockHeader,
    errors::CanonicalErrorKind,
    executor::{IvmAdmissionError, ManifestCodeHashMismatchInfo},
    isi::{
        InstructionBox,
        settlement::{DvpIsi, PvpIsi, SettleFxCorridor, SettlementInstructionBox},
        smart_contract_code::{
            ActivateContractInstance, RegisterSmartContractBytes, RegisterSmartContractCode,
        },
    },
    metadata::Metadata,
    name::Name,
    nexus::AxtRejectContext,
    prelude::{AccountId, ValidationFail},
    proof::VerifyingKeyId,
    smart_contract::ContractAddress,
    smart_contract::manifest::{ContractManifest, MANIFEST_METADATA_KEY},
    state_path::StatePath,
    transaction::{Executable, SignedTransaction, executable::ContractInvocation},
    zk::{
        BackendTag as ZkBackendTag, OpenVerifyEnvelope as ZkOpenVerifyEnvelope,
        OpenVerifyEnvelopeBounds as ZkOpenVerifyEnvelopeBounds, StarkFriOpenProofV1,
    },
};
use ivm::host::IVMHost;
use ivm::{VMError as IvmError, analysis::ProgramAnalysisError};
use mv::storage::StorageReadOnly;
use norito::{codec::Encode as NoritoEncode, streaming::CapabilityFlags};
use sha2::{Digest as _, Sha256};

use crate::{
    executor::{
        ContractEntrypointAuthorizationSnapshot, ensure_asset_definition_registration_allowed,
        extract_register_asset_definition, transaction_gas_limit,
    },
    smartcontracts::{
        code,
        isi::settlement::{
            admission_validate_dvp, admission_validate_fx_corridor, admission_validate_pvp,
        },
        ivm::{
            cache::{ExecutableProgramSummary, GenericProgramSummary, IvmCache, ProgramSummary},
            host::{AmxBudgetViolation, HostOutputLimits, QueryStateSource},
        },
    },
    state::{StateReadOnly, StateTransaction, WorldReadOnly},
    streaming,
};

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct StreamingOverlayMetadata {
    transport: Option<TransportCapabilityResolutionSnapshot>,
    negotiated: Option<CapabilityFlags>,
}

#[cfg(test)]
#[derive(Default)]
struct ProgramHashCache {
    map: BTreeMap<Hash, Hash>,
    order: VecDeque<Hash>,
    cap: usize,
}

#[cfg(test)]
impl ProgramHashCache {
    const DEFAULT_CAP: usize = 64;

    fn new(cap: usize) -> Self {
        Self {
            map: BTreeMap::new(),
            order: VecDeque::new(),
            cap,
        }
    }

    fn get_or_insert(&mut self, code_hash: Hash, abi_hash: Hash) -> Hash {
        if let Some(stored) = self.map.get(&code_hash) {
            return *stored;
        }
        self.map.insert(code_hash, abi_hash);
        self.order.push_back(code_hash);
        if self.order.len() > self.cap {
            if let Some(evicted) = self.order.pop_front() {
                self.map.remove(&evicted);
            }
        }
        abi_hash
    }
}

#[cfg(test)]
static PROGRAM_HASH_CACHE: LazyLock<Mutex<ProgramHashCache>> =
    LazyLock::new(|| Mutex::new(ProgramHashCache::new(ProgramHashCache::DEFAULT_CAP)));

#[derive(Clone, Debug)]
struct ContractCallExecutionContext {
    entrypoint: Option<String>,
    entrypoint_pc: Option<u64>,
    argument_record: Option<ivm::PreparedArgumentRecord>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct OverlayLifecycleCompletion {
    contract_address: ContractAddress,
    pending: code::PendingContractLifecycle,
}

struct ContractOverlayPlan<'a> {
    summary: ProgramSummary,
    vm: crate::smartcontracts::ivm::cache::PreparedRuntimeLease,
    gas_limit: u64,
    call_context: ContractCallExecutionContext,
    runtime_context: crate::executor::ContractRuntimeExecutionContext,
    authorization: ContractEntrypointAuthorizationSnapshot,
    amx_analysis: ivm::analysis::ProgramAnalysis,
    lifecycle: Option<OverlayLifecycleCompletion>,
    artifact_to_register: Option<&'a [u8]>,
    snapshot_bound_contracts: bool,
}

fn smart_contract_heap_limit(state: &impl StateReadOnly) -> u64 {
    state.world().parameters().smart_contract().memory().get()
}

fn validate_overlay_contract_runtime_context(
    world: &impl WorldReadOnly,
    context: &crate::executor::ContractRuntimeExecutionContext,
) -> Result<(), ValidationFail> {
    let live_subject = world
        .contract_subject_bindings()
        .get(&context.contract_address)
        .ok_or_else(|| {
            ValidationFail::NotPermitted(format!(
                "contract instance `{}` has no subject binding",
                context.contract_address
            ))
        })?;
    live_subject
        .validate_for(&context.contract_address)
        .map_err(ValidationFail::NotPermitted)?;
    if context.contract_subject != live_subject.subject {
        return Err(ValidationFail::NotPermitted(
            "prepared contract runtime context has an invalid subject binding".to_owned(),
        ));
    }
    if world
        .contract_instances()
        .get(&context.contract_address)
        .is_none()
    {
        return Err(ValidationFail::NotPermitted(format!(
            "contract instance `{}` is no longer active",
            context.contract_address
        )));
    }
    let live_alias = world
        .contract_alias_bindings()
        .get(&context.contract_address)
        .map(|binding| binding.alias.clone());
    if live_alias != context.contract_alias {
        return Err(ValidationFail::NotPermitted(format!(
            "contract instance `{}` changed alias binding while its effects were prepared",
            context.contract_address
        )));
    }
    if let Some(alias) = live_alias
        && world.contract_aliases().get(&alias) != Some(&context.contract_address)
    {
        return Err(ValidationFail::NotPermitted(format!(
            "contract instance `{}` has an inconsistent live alias binding",
            context.contract_address
        )));
    }
    Ok(())
}

enum ContractDispatchSource<'a> {
    Bytecode(&'a [u8]),
    Prepared(&'a ivm::PreparedContract),
}

impl ContractDispatchSource<'_> {
    fn is_self_describing(&self) -> Result<bool, OverlayBuildError> {
        match self {
            Self::Bytecode(bytecode) => ivm::ProgramMetadata::parse(bytecode)
                .map(|parsed| parsed.contract_interface.is_some())
                .map_err(|err| {
                    OverlayBuildError::ContractCall(format!(
                        "invalid contract artifact for contract call dispatch: {err}"
                    ))
                }),
            Self::Prepared(_) => Ok(true),
        }
    }

    fn callable_entrypoint(
        &self,
        selector: &str,
    ) -> Result<(u64, Option<String>, Option<ivm::EntrypointArgumentSchemaV1>), OverlayBuildError>
    {
        match self {
            Self::Bytecode(bytecode) => {
                let parsed = ivm::ProgramMetadata::parse(bytecode).map_err(|err| {
                    OverlayBuildError::ContractCall(format!(
                        "invalid contract artifact for contract call dispatch: {err}"
                    ))
                })?;
                let prefix_len = parsed.prefix_len() as u64;
                let contract_interface = parsed.contract_interface.as_ref().ok_or_else(|| {
                    OverlayBuildError::ContractCall(
                        "contract call entrypoint metadata requires a self-describing contract artifact"
                            .to_owned(),
                    )
                })?;
                let descriptor = contract_interface
                    .entrypoints
                    .iter()
                    .find(|candidate| candidate.name == selector)
                    .ok_or_else(|| {
                        OverlayBuildError::ContractCall(format!(
                            "unknown contract entrypoint `{selector}`"
                        ))
                    })?;
                let permission =
                    crate::executor::raw_contract_entrypoint_permission(descriptor, selector)
                        .map_err(|error| OverlayBuildError::ContractCall(error.to_string()))?;
                Ok((
                    prefix_len + descriptor.entry_pc,
                    permission,
                    descriptor.argument_schema.clone(),
                ))
            }
            Self::Prepared(contract) => {
                let descriptor = contract.entrypoint_descriptor(selector).ok_or_else(|| {
                    OverlayBuildError::ContractCall(format!(
                        "unknown contract entrypoint `{selector}`"
                    ))
                })?;
                let entrypoint_pc = contract.entrypoint_pc(selector).ok_or_else(|| {
                    OverlayBuildError::ContractCall(format!(
                        "contract entrypoint `{selector}` has no validated program counter"
                    ))
                })?;
                let permission =
                    crate::executor::raw_contract_entrypoint_permission(descriptor, selector)
                        .map_err(|error| OverlayBuildError::ContractCall(error.to_string()))?;
                Ok((
                    entrypoint_pc,
                    permission,
                    descriptor.argument_schema.clone(),
                ))
            }
        }
    }
}

fn parse_raw_contract_call_execution_context(
    metadata: &iroha_data_model::metadata::Metadata,
    bytecode: &[u8],
    gas_limit: u64,
) -> Result<Option<ContractCallExecutionContext>, OverlayBuildError> {
    parse_contract_call_execution_context_from_source(
        metadata,
        ContractDispatchSource::Bytecode(bytecode),
        gas_limit,
        None,
    )
}

fn parse_prepared_contract_call_execution_context(
    metadata: &Metadata,
    contract: &ivm::PreparedContract,
    gas_limit: u64,
    reused_argument_record: Option<&ivm::PreparedArgumentRecord>,
) -> Result<Option<ContractCallExecutionContext>, OverlayBuildError> {
    parse_contract_call_execution_context_from_source(
        metadata,
        ContractDispatchSource::Prepared(contract),
        gas_limit,
        reused_argument_record,
    )
}

fn reject_raw_contract_without_state(bytecode: &[u8]) -> Result<(), OverlayBuildError> {
    let parsed = ivm::ProgramMetadata::parse(bytecode).map_err(|error| {
        OverlayBuildError::ContractCall(format!(
            "invalid contract artifact for contract call dispatch: {error}"
        ))
    })?;
    if parsed.contract_interface.is_some() {
        return Err(OverlayBuildError::ContractCall(
            "raw-IVM contract entrypoint dispatch requires a full state view and live contract binding"
                .to_owned(),
        ));
    }
    Ok(())
}

fn parse_contract_call_execution_context_from_source(
    metadata: &Metadata,
    source: ContractDispatchSource<'_>,
    gas_limit: u64,
    reused_argument_record: Option<&ivm::PreparedArgumentRecord>,
) -> Result<Option<ContractCallExecutionContext>, OverlayBuildError> {
    let entrypoint = metadata
        .get("contract_entrypoint")
        .map(|raw| {
            raw.try_into_any_norito::<String>().map_err(|err| {
                OverlayBuildError::ContractCall(format!(
                    "invalid contract_entrypoint metadata: {err}"
                ))
            })
        })
        .transpose()?
        .map(|value| value.trim().to_owned());
    if entrypoint.as_deref().is_some_and(str::is_empty) {
        return Err(OverlayBuildError::ContractCall(
            "contract_entrypoint must not be empty".to_owned(),
        ));
    }

    let payload = metadata.get("contract_payload").cloned();
    if entrypoint.is_none() {
        if source.is_self_describing()? {
            return Err(OverlayBuildError::ContractCall(
                "self-describing contract calls require explicit contract_entrypoint metadata"
                    .to_owned(),
            ));
        }
        if payload.is_none() {
            return Ok(None);
        }
    }

    let (entrypoint_pc, argument_schema) = if let Some(selector) = entrypoint.as_deref() {
        let (entrypoint_pc, _entrypoint_permission, argument_schema) =
            source.callable_entrypoint(selector)?;
        (Some(entrypoint_pc), argument_schema)
    } else {
        (None, None)
    };
    let canonical_record = crate::executor::encode_contract_argument_record(
        argument_schema.as_ref(),
        payload.as_ref(),
    )
    .map_err(|error| OverlayBuildError::ContractCall(error.to_string()))?;
    let argument_record = match (argument_schema.as_ref(), canonical_record) {
        (None, None) => None,
        (Some(schema), Some(record)) => {
            if let Some(reused) = reused_argument_record
                && reused
                    .is_bound_to(schema, &record)
                    .map_err(|error| OverlayBuildError::ContractCall(error.to_string()))?
            {
                // Reuse only the immutable decode plan. Every rebuilt VM still
                // precharges its complete decode/materialization cost below.
                Some(reused.clone())
            } else {
                Some(
                    ivm::prepare_argument_record_with_gas_limit(
                        schema,
                        Arc::<[u8]>::from(record),
                        gas_limit,
                    )
                    .map_err(|error| OverlayBuildError::ContractCall(error.to_string()))?,
                )
            }
        }
        _ => {
            return Err(OverlayBuildError::ContractCall(
                "contract argument schema and canonical record diverged".to_owned(),
            ));
        }
    };
    Ok(Some(ContractCallExecutionContext {
        entrypoint,
        entrypoint_pc,
        argument_record,
    }))
}

fn parse_prepared_contract_invocation_execution_context(
    invocation: &ContractInvocation,
    contract: &ivm::PreparedContract,
    gas_limit: u64,
    reused_argument_record: Option<&ivm::PreparedArgumentRecord>,
) -> Result<ContractCallExecutionContext, OverlayBuildError> {
    let selector = invocation.entrypoint.trim();
    if selector.is_empty() {
        return Err(OverlayBuildError::ContractCall(
            "contract entrypoint must not be empty".to_owned(),
        ));
    }

    let descriptor = contract.entrypoint_descriptor(selector).ok_or_else(|| {
        OverlayBuildError::ContractCall(format!("unknown contract entrypoint `{selector}`"))
    })?;
    let _permission =
        crate::executor::callable_contract_entrypoint_permission(descriptor, selector)
            .map_err(|error| OverlayBuildError::ContractCall(error.to_string()))?;
    let entrypoint_pc = contract.entrypoint_pc(selector).ok_or_else(|| {
        OverlayBuildError::ContractCall(format!(
            "contract entrypoint `{selector}` has no validated program counter"
        ))
    })?;

    let argument_record = match (
        descriptor.argument_schema.as_ref(),
        invocation.arguments.as_deref(),
    ) {
        (None, None) => None,
        (None, Some(_)) => {
            return Err(OverlayBuildError::ContractCall(
                "zero-parameter entrypoint must not carry an argument record".to_owned(),
            ));
        }
        (Some(_), None) => {
            return Err(OverlayBuildError::ContractCall(
                "parameterized entrypoint requires an argument record".to_owned(),
            ));
        }
        (Some(schema), Some(arguments)) => {
            if let Some(reused) = reused_argument_record
                && reused
                    .is_bound_to(schema, arguments)
                    .map_err(|error| OverlayBuildError::ContractCall(error.to_string()))?
            {
                Some(reused.clone())
            } else {
                Some(
                    ivm::prepare_argument_record_with_gas_limit(
                        schema,
                        Arc::<[u8]>::from(arguments),
                        gas_limit,
                    )
                    .map_err(|error| OverlayBuildError::ContractCall(error.to_string()))?,
                )
            }
        }
    };
    Ok(ContractCallExecutionContext {
        entrypoint: Some(selector.to_owned()),
        entrypoint_pc: Some(entrypoint_pc),
        argument_record,
    })
}

fn authorize_and_prepare_raw_contract_dispatch<R: StateReadOnly>(
    state_ro: &R,
    tx: &SignedTransaction,
    summary: &ProgramSummary,
    gas_limit: u64,
) -> Result<
    (
        ContractCallExecutionContext,
        crate::executor::ContractRuntimeExecutionContext,
        ContractEntrypointAuthorizationSnapshot,
    ),
    OverlayBuildError,
> {
    let selector = crate::executor::requested_contract_entrypoint(tx.metadata())
        .map_err(|error| OverlayBuildError::ContractCall(error.to_string()))?
        .ok_or_else(|| {
            OverlayBuildError::ContractCall(
                "self-describing raw-IVM contract dispatch requires explicit contract_entrypoint metadata"
                    .to_owned(),
            )
        })?;
    let identity = crate::executor::require_raw_contract_runtime_identity(
        state_ro.world(),
        summary.code_hash,
        tx.metadata(),
    )
    .map_err(|error| OverlayBuildError::ContractCall(error.to_string()))?;
    let authorization = crate::executor::authorize_prepared_raw_contract_selector(
        state_ro.world(),
        tx.authority(),
        summary.prepared_contract(),
        &selector,
        &identity,
    )
    .map_err(|error| OverlayBuildError::ContractCall(error.to_string()))?;
    let contract_subject = code::fetch_bound_contract_subject(state_ro, &identity.contract_address)
        .ok_or_else(|| {
            OverlayBuildError::ContractCall(format!(
                "contract instance `{}` has no valid subject binding",
                identity.contract_address
            ))
        })?;
    let call_context = parse_prepared_contract_call_execution_context(
        tx.metadata(),
        summary.prepared_contract(),
        gas_limit,
        None,
    )?
    .ok_or_else(|| {
        OverlayBuildError::ContractCall(
            "raw-IVM contract dispatch did not materialize its selected entrypoint".to_owned(),
        )
    })?;
    let runtime_context = crate::executor::ContractRuntimeExecutionContext {
        contract_subject,
        contract_address: identity.contract_address,
        contract_alias: identity.contract_alias,
        entrypoint: selector,
    };
    Ok((call_context, runtime_context, authorization))
}

fn validate_bound_contract_manifest(
    manifest: &ContractManifest,
    summary: &ProgramSummary,
) -> Result<(), OverlayBuildError> {
    crate::smartcontracts::ivm::validate_manifest_hashes(
        manifest,
        summary.code_hash,
        summary.abi_hash,
    )
    .map_err(OverlayBuildError::HeaderPolicy)
}

fn map_program_analysis_error(err: ProgramAnalysisError) -> OverlayBuildError {
    match err {
        ProgramAnalysisError::Metadata(_) => OverlayBuildError::IvmHeaderParse,
        ProgramAnalysisError::Decode(decode_err) => OverlayBuildError::IvmLoad(decode_err),
    }
}

fn reject_state_free_axt_syscalls(bytecode: &[u8]) -> Result<(), OverlayBuildError> {
    let analysis = ivm::analysis::analyze_program(bytecode).map_err(map_program_analysis_error)?;
    if let Some(usage) = analysis
        .syscalls
        .iter()
        .find(|usage| ivm::syscalls::is_axt_syscall(usage.number))
    {
        return Err(OverlayBuildError::StateRequiredSyscall(usage.number));
    }
    Ok(())
}

fn map_program_summary_error(error: ivm::VMError) -> OverlayBuildError {
    OverlayBuildError::HeaderPolicy(crate::smartcontracts::ivm::admission_reason_from_vm_error(
        error,
    ))
}

fn cached_amx_analysis(
    ivm_cache: &mut IvmCache,
    summary: &ProgramSummary,
    bytecode: &[u8],
) -> Result<ivm::analysis::ProgramAnalysis, OverlayBuildError> {
    ivm_cache
        .analyze_program(summary, bytecode)
        .map_err(map_program_analysis_error)
}

fn cached_generic_amx_analysis(
    ivm_cache: &mut IvmCache,
    summary: &GenericProgramSummary,
) -> Result<ivm::analysis::ProgramAnalysis, OverlayBuildError> {
    ivm_cache
        .analyze_generic_program(summary)
        .map_err(map_program_analysis_error)
}

#[cfg(feature = "telemetry")]
fn observe_overlay_stage_ms<R>(state_ro: &R, stage: &'static str, started_at: Instant)
where
    R: StateReadOnly,
{
    let aggregate_lane = state_ro.nexus().routing_policy.default_lane;
    state_ro.metrics().observe_pipeline_stage_ms(
        aggregate_lane,
        stage,
        started_at.elapsed().as_secs_f64() * 1_000.0,
    );
}

fn apply_contract_call_execution_context(
    vm: &mut ivm::IVM,
    context: Option<&ContractCallExecutionContext>,
) -> Result<(), OverlayBuildError> {
    if let Some(argument_record) = context.and_then(|context| context.argument_record.as_ref()) {
        argument_record
            .precharge_vm(vm)
            .map_err(OverlayBuildError::IvmRun)?;
    }
    if let Some(context) = context
        && let Some(entrypoint_pc) = context.entrypoint_pc
    {
        // Public by-call entrypoints are compiled as regular functions, not as
        // the artifact's top-level `main`. Seed RA with the end-of-code
        // sentinel so `return` exits execution instead of falling through to pc=0.
        vm.set_register(1, vm.memory.code_len());
        vm.set_program_counter(entrypoint_pc).map_err(|err| {
            OverlayBuildError::ContractCall(format!(
                "contract entrypoint `{}` resolved to invalid pc: {err}",
                context.entrypoint.as_deref().unwrap_or("main")
            ))
        })?;
    }
    Ok(())
}

fn begin_overlay_access_log<QS>(
    host: &mut crate::smartcontracts::ivm::host::CoreHostImpl<QS>,
    capture_access_log: bool,
) -> Result<(), OverlayBuildError>
where
    QS: crate::smartcontracts::ivm::host::QueryStateAccess + Default,
{
    if capture_access_log {
        host.begin_tx(&ivm::parallel::StateAccessSet::default())
            .map_err(OverlayBuildError::IvmRun)?;
    }
    Ok(())
}

fn finish_overlay_access_log<QS>(
    host: &mut crate::smartcontracts::ivm::host::CoreHostImpl<QS>,
    capture_access_log: bool,
) -> Result<Option<ivm::host::AccessLog>, OverlayBuildError>
where
    QS: crate::smartcontracts::ivm::host::QueryStateAccess + Default,
{
    if capture_access_log && host.access_logging_supported() {
        host.finish_tx()
            .map(Some)
            .map_err(OverlayBuildError::IvmRun)
    } else {
        Ok(None)
    }
}

fn default_pipeline_config() -> iroha_config::parameters::actual::Pipeline {
    use iroha_config::parameters::{actual, defaults};

    actual::Pipeline {
        dynamic_prepass: defaults::pipeline::DYNAMIC_PREPASS,
        access_set_cache_enabled: defaults::pipeline::ACCESS_SET_CACHE_ENABLED,
        parallel_overlay: defaults::pipeline::PARALLEL_OVERLAY,
        workers: defaults::pipeline::WORKERS,
        stateless_cache_cap: defaults::pipeline::STATELESS_CACHE_CAP,
        parallel_apply: defaults::pipeline::PARALLEL_APPLY,
        ready_queue_heap: defaults::pipeline::READY_QUEUE_HEAP,
        gpu_key_bucket: defaults::pipeline::GPU_KEY_BUCKET,
        debug_trace_scheduler_inputs: defaults::pipeline::DEBUG_TRACE_SCHEDULER_INPUTS,
        debug_trace_tx_eval: defaults::pipeline::DEBUG_TRACE_TX_EVAL,
        signature_batch_max: defaults::pipeline::SIGNATURE_BATCH_MAX,
        signature_batch_max_ed25519: defaults::pipeline::SIGNATURE_BATCH_MAX_ED25519,
        signature_batch_max_secp256k1: defaults::pipeline::SIGNATURE_BATCH_MAX_SECP256K1,
        signature_batch_max_pqc: defaults::pipeline::SIGNATURE_BATCH_MAX_PQC,
        signature_batch_max_bls: defaults::pipeline::SIGNATURE_BATCH_MAX_BLS,
        cache_size: defaults::pipeline::CACHE_SIZE,
        ivm_cache_max_decoded_ops: defaults::pipeline::IVM_CACHE_MAX_DECODED_OPS,
        ivm_cache_max_bytes: defaults::pipeline::IVM_CACHE_MAX_BYTES,
        ivm_prover_threads: defaults::pipeline::IVM_PROVER_THREADS,
        overlay_max_instructions: defaults::pipeline::OVERLAY_MAX_INSTRUCTIONS,
        overlay_max_bytes: defaults::pipeline::OVERLAY_MAX_BYTES,
        overlay_chunk_instructions: defaults::pipeline::OVERLAY_CHUNK_INSTRUCTIONS,
        gas: actual::Gas {
            tech_account_id: defaults::pipeline::GAS_TECH_ACCOUNT_ID.to_string(),
            accepted_assets: Vec::new(),
            units_per_gas: Vec::new(),
        },
        ivm_max_cycles_upper_bound: defaults::pipeline::IVM_MAX_CYCLES_UPPER_BOUND,
        ivm_max_decoded_instructions: defaults::pipeline::IVM_MAX_DECODED_INSTRUCTIONS,
        ivm_max_decoded_bytes: defaults::pipeline::IVM_MAX_DECODED_BYTES,
        quarantine_max_txs_per_block: defaults::pipeline::QUARANTINE_MAX_TXS_PER_BLOCK,
        quarantine_tx_max_cycles: defaults::pipeline::QUARANTINE_TX_MAX_CYCLES,
        query_default_cursor_mode: QueryCursorMode::Ephemeral,
        query_max_fetch_size: defaults::pipeline::QUERY_MAX_FETCH_SIZE,
        query_stored_min_gas_units: defaults::pipeline::QUERY_STORED_MIN_GAS_UNITS,
        amx_per_dataspace_budget_ms: defaults::pipeline::AMX_PER_DATASPACE_BUDGET_MS,
        amx_group_budget_ms: defaults::pipeline::AMX_GROUP_BUDGET_MS,
        amx_per_instruction_ns: defaults::pipeline::AMX_PER_INSTRUCTION_NS,
        amx_per_memory_access_ns: defaults::pipeline::AMX_PER_MEMORY_ACCESS_NS,
        amx_per_syscall_ns: defaults::pipeline::AMX_PER_SYSCALL_NS,
    }
}

pub(crate) fn resolve_streaming_metadata<R: StateReadOnly>(
    state_ro: &R,
    authority: &AccountId,
) -> StreamingOverlayMetadata {
    let mut metadata = StreamingOverlayMetadata::default();
    let handle = match streaming::global_handle() {
        Some(handle) => handle,
        None => return metadata,
    };

    let mut candidate_keys: Vec<iroha_crypto::PublicKey> = Vec::new();
    if let Some(single) = authority.controller().single_signatory() {
        candidate_keys.push(single.clone());
    } else if let Some(policy) = authority.controller().multisig_policy() {
        candidate_keys.extend(
            policy
                .members()
                .iter()
                .map(|member| member.public_key().clone()),
        );
    }

    if candidate_keys.is_empty() {
        return metadata;
    }

    let peers = state_ro.world().peers();
    for key in candidate_keys {
        if let Some(peer) = peers.iter().find(|peer| peer.public_key() == &key).cloned() {
            metadata.transport = handle
                .transport_capabilities(&peer)
                .map(|resolution| TransportCapabilityResolutionSnapshot::from(&resolution));
            metadata.negotiated = handle.negotiated_capabilities(&peer);
            if metadata.transport.is_some() || metadata.negotiated.is_some() {
                break;
            }
        }
    }

    metadata
}

pub(crate) fn apply_streaming_metadata<
    QS: Default + crate::smartcontracts::ivm::host::QueryStateAccess,
>(
    host: &mut crate::smartcontracts::ivm::host::CoreHostImpl<QS>,
    metadata: StreamingOverlayMetadata,
) {
    if let Some(snapshot) = metadata.transport {
        host.record_transport_caps_snapshot(snapshot);
    }
    if let Some(flags) = metadata.negotiated {
        host.record_negotiated_caps_snapshot(flags);
    }
}

fn require_tx_gas_limit(tx: &SignedTransaction) -> Result<u64, OverlayBuildError> {
    transaction_gas_limit(tx).ok_or_else(|| {
        OverlayBuildError::GasLimit("missing gas limit in fee payment intent".to_owned())
    })
}

pub(crate) fn sccp_ivm_proved_execution_binding<R>(
    state_ro: &R,
    tx: &SignedTransaction,
    proved: &iroha_data_model::transaction::IvmProved,
    gas_used: u64,
) -> Result<crate::state::SccpIvmProvedExecutionBindingV1, OverlayBuildError>
where
    R: StateReadOnly,
{
    let gas_limit = require_tx_gas_limit(tx)?;
    if gas_used > gas_limit {
        return Err(OverlayBuildError::GasLimit(format!(
            "proved IVM replay used {gas_used} gas above transaction limit {gas_limit}"
        )));
    }
    let attachments = tx
        .attachments()
        .ok_or_else(|| OverlayBuildError::ZkProof("missing proof attachments".to_owned()))?;
    let [attachment] = attachments.as_slice() else {
        return Err(OverlayBuildError::ZkProof(
            "Executable::IvmProved expects exactly one proof attachment".to_owned(),
        ));
    };
    if attachment.backend != attachment.vk_ref.backend {
        return Err(OverlayBuildError::ZkProof(
            "proof attachment verifier-key backend mismatch".to_owned(),
        ));
    }
    let vk_record = state_ro
        .world()
        .verifying_keys()
        .get(&attachment.vk_ref)
        .ok_or_else(|| {
            OverlayBuildError::ZkProof(
                "verified proof attachment key disappeared before SCCP execution binding"
                    .to_owned(),
            )
        })?;
    Ok(crate::state::SccpIvmProvedExecutionBindingV1 {
        contract_artifact_sha256: Sha256::digest(proved.bytecode.as_ref()).into(),
        vk_ref: attachment.vk_ref.clone(),
        vk_version: vk_record.version,
        vk_commitment: vk_record.commitment,
        gas_limit,
        gas_used,
    })
}

#[cfg(test)]
const TEST_GAS_LIMIT: u64 = 50_000_000;

#[cfg(test)]
fn test_fee_payment() -> iroha_data_model::transaction::FeePaymentIntent {
    iroha_data_model::transaction::FeePaymentIntent::authority(
        Vec::new(),
        NonZeroU64::new(TEST_GAS_LIMIT),
    )
}

#[cfg(test)]
fn compute_program_hashes(
    meta: &ivm::ProgramMetadata,
    _header_len: usize,
    bytecode: &[u8],
) -> (Hash, Hash) {
    let code_hash = ivm::contract_code_hash(bytecode);
    debug_assert_eq!(meta.abi_version, 1, "only ABI v1 is supported");
    let policy = ivm::SyscallPolicy::AbiV1;
    let computed = Hash::prehashed(ivm::syscalls::compute_abi_hash(policy));
    let abi_hash = PROGRAM_HASH_CACHE
        .lock()
        .expect("program hash cache poisoned")
        .get_or_insert(code_hash, computed);
    (code_hash, abi_hash)
}

/// Apply mutable node policy to an already admitted IVM artifact.
///
/// Opcode and syscall validity belongs to artifact preparation. ABI V1 does not
/// feature-gate either surface, so this metadata-only check deliberately cannot
/// rewalk the program body on warm dispatch.
pub(crate) fn enforce_pre_execution_policy(
    ivm_max_cycles_upper_bound: NonZeroU64,
    meta: &ivm::ProgramMetadata,
) -> Result<(), OverlayBuildError> {
    crate::smartcontracts::ivm::validate_cycle_ceiling(meta, ivm_max_cycles_upper_bound)
        .map_err(OverlayBuildError::HeaderPolicy)?;
    Ok(())
}

pub(crate) fn validate_contract_binding<R: StateReadOnly>(
    state_ro: &R,
    tx: &SignedTransaction,
    summary: &ProgramSummary,
) -> Result<(), OverlayBuildError> {
    let code_hash = summary.code_hash;
    let abi_hash = summary.abi_hash;
    let runtime_identity = crate::executor::resolve_raw_contract_runtime_identity(
        state_ro.world(),
        code_hash,
        tx.metadata(),
    )
    .map_err(|error| OverlayBuildError::ContractCall(error.to_string()))?;
    let mut contract_address = runtime_identity.map(|identity| identity.contract_address);
    if contract_address.is_none() {
        contract_address = tx
            .metadata()
            .get(&Name::from_str("gov_contract_address").expect("static name"))
            .map(|value| {
                value
                    .clone()
                    .try_into_any_norito::<String>()
                    .map_err(|error| {
                        OverlayBuildError::ContractCall(format!(
                            "invalid gov_contract_address metadata: {error}"
                        ))
                    })
            })
            .transpose()?
            .map(|raw| {
                raw.parse::<ContractAddress>().map_err(|error| {
                    OverlayBuildError::ContractCall(format!(
                        "invalid gov_contract_address metadata literal `{raw}`: {error}"
                    ))
                })
            })
            .transpose()?;
    }

    let artifacts = code::fetch_artifacts(state_ro, &code_hash, contract_address.as_ref());
    let manifest_opt = artifacts.manifest.as_ref();

    // A stored V1 manifest is a complete consensus binding, not a collection
    // of optional constraints.
    if let Some(manifest) = manifest_opt {
        crate::smartcontracts::ivm::validate_manifest_hashes(manifest, code_hash, abi_hash)
            .map_err(OverlayBuildError::HeaderPolicy)?;
    }

    // If contract-address metadata is present, ensure the instance binding matches.
    if let Some(contract_address) = contract_address.as_ref() {
        let bound_hash = artifacts.bound_code_hash.ok_or_else(|| {
            OverlayBuildError::HeaderPolicy(IvmAdmissionError::BytecodeDecodingFailed(format!(
                "contract instance `{contract_address}` not found in WSV"
            )))
        })?;

        if bound_hash != code_hash {
            return Err(OverlayBuildError::HeaderPolicy(
                IvmAdmissionError::ManifestCodeHashMismatch(ManifestCodeHashMismatchInfo {
                    expected: bound_hash,
                    actual: code_hash,
                }),
            ));
        }
        manifest_opt.ok_or_else(|| {
            OverlayBuildError::HeaderPolicy(IvmAdmissionError::BytecodeDecodingFailed(
                "contract manifest missing for bound instance".into(),
            ))
        })?;
        let stored_bytecode = artifacts.code_bytes.as_deref().ok_or_else(|| {
            OverlayBuildError::HeaderPolicy(IvmAdmissionError::BytecodeDecodingFailed(format!(
                "contract bytecode for bound instance `{contract_address}` is missing from WSV"
            )))
        })?;
        let submitted_bytecode = match tx.instructions() {
            Executable::Ivm(bytecode) => Some(bytecode.as_ref()),
            Executable::IvmProved(proved) => Some(proved.bytecode.as_ref()),
            Executable::Instructions(_) | Executable::ContractCall(_) | Executable::Batch(_) => {
                None
            }
        };
        if submitted_bytecode.is_some_and(|bytecode| bytecode != stored_bytecode) {
            return Err(OverlayBuildError::HeaderPolicy(
                IvmAdmissionError::BytecodeDecodingFailed(format!(
                    "submitted contract bytecode does not exactly match the artifact stored for bound instance `{contract_address}`"
                )),
            ));
        }
    }

    Ok(())
}

fn metadata_contract_manifest(
    tx: &SignedTransaction,
) -> Result<Option<ContractManifest>, OverlayBuildError> {
    tx.metadata()
        .get(&Name::from_str(MANIFEST_METADATA_KEY).expect("static manifest metadata key"))
        .map(|json| {
            json.clone()
                .try_into_any_norito::<ContractManifest>()
                .map_err(|_| OverlayBuildError::HeaderPolicy(IvmAdmissionError::ManifestMalformed))
        })
        .transpose()
}

fn queued_contract_bytes_match(
    queued: &[InstructionBox],
    code_hash: &Hash,
    bytecode: &[u8],
) -> bool {
    queued.iter().any(|instr| {
        instr
            .as_any()
            .downcast_ref::<RegisterSmartContractBytes>()
            .is_some_and(|bytes| {
                bytes.code_hash() == code_hash && bytes.code().as_slice() == bytecode
            })
    })
}

fn queued_manifest_matches(queued: &[InstructionBox], manifest: &ContractManifest) -> bool {
    queued.iter().any(|instr| {
        instr
            .as_any()
            .downcast_ref::<RegisterSmartContractCode>()
            .is_some_and(|registered| registered.manifest() == manifest)
    })
}

fn append_verified_contract_metadata_registration<R: StateReadOnly>(
    state_ro: &R,
    tx: &SignedTransaction,
    summary: &ProgramSummary,
    bytecode: &[u8],
    queued: &mut Vec<InstructionBox>,
) -> Result<(), OverlayBuildError> {
    let Some(manifest) = metadata_contract_manifest(tx)? else {
        return Ok(());
    };
    let verified = ivm::verify_contract_artifact(bytecode).map_err(|err| {
        OverlayBuildError::HeaderPolicy(IvmAdmissionError::BytecodeDecodingFailed(err.to_string()))
    })?;
    if verified.code_hash != summary.code_hash {
        return Err(OverlayBuildError::HeaderPolicy(
            IvmAdmissionError::ManifestCodeHashMismatch(ManifestCodeHashMismatchInfo {
                expected: verified.code_hash,
                actual: summary.code_hash,
            }),
        ));
    }
    if manifest.signature_payload() != verified.manifest.signature_payload() {
        return Err(OverlayBuildError::HeaderPolicy(
            IvmAdmissionError::BytecodeDecodingFailed(
                "contract manifest metadata does not match embedded CNTR section".into(),
            ),
        ));
    }

    let code_hash = verified.code_hash;
    let code_is_registered = state_ro.world().contract_code().get(&code_hash).is_some()
        || queued_contract_bytes_match(queued, &code_hash, bytecode);
    if !code_is_registered {
        queued.push(
            RegisterSmartContractBytes {
                code_hash,
                code: bytecode.to_vec(),
            }
            .into(),
        );
    }

    let manifest_is_registered = state_ro
        .world()
        .contract_manifests()
        .get(&code_hash)
        .is_some()
        || queued_manifest_matches(queued, &manifest);
    if !manifest_is_registered {
        queued.push(RegisterSmartContractCode { manifest }.into());
    }
    Ok(())
}

fn append_verified_contract_metadata_registration_to_queued<R: StateReadOnly>(
    state_ro: &R,
    tx: &SignedTransaction,
    summary: &ProgramSummary,
    bytecode: &[u8],
    queued: &mut Vec<crate::smartcontracts::ivm::host::QueuedInstruction>,
    contract_runtime_context: Option<&crate::executor::ContractRuntimeExecutionContext>,
    entrypoint_authorization: &ContractEntrypointAuthorizationSnapshot,
) -> Result<(), OverlayBuildError> {
    let mut instructions = queued
        .iter()
        .map(|queued| queued.instruction.clone())
        .collect::<Vec<_>>();
    let original_len = instructions.len();
    append_verified_contract_metadata_registration(
        state_ro,
        tx,
        summary,
        bytecode,
        &mut instructions,
    )?;
    queued.extend(
        instructions
            .into_iter()
            .skip(original_len)
            .map(
                |instruction| crate::smartcontracts::ivm::host::QueuedInstruction {
                    instruction,
                    authority: contract_runtime_context.map_or_else(
                        || tx.authority().clone(),
                        |context| context.contract_subject.clone(),
                    ),
                    contract_runtime_context: contract_runtime_context.cloned(),
                    entrypoint_authorization: Some(entrypoint_authorization.clone()),
                },
            ),
    );
    Ok(())
}

fn append_verified_contract_metadata_registration_without_state(
    tx: &SignedTransaction,
    bytecode: &[u8],
    queued: &mut Vec<InstructionBox>,
) -> Result<(), OverlayBuildError> {
    let Some(manifest) = metadata_contract_manifest(tx)? else {
        return Ok(());
    };
    let verified = ivm::verify_contract_artifact(bytecode).map_err(|err| {
        OverlayBuildError::HeaderPolicy(IvmAdmissionError::BytecodeDecodingFailed(err.to_string()))
    })?;
    if manifest.signature_payload() != verified.manifest.signature_payload() {
        return Err(OverlayBuildError::HeaderPolicy(
            IvmAdmissionError::BytecodeDecodingFailed(
                "contract manifest metadata does not match embedded CNTR section".into(),
            ),
        ));
    }

    let code_hash = verified.code_hash;
    if !queued_contract_bytes_match(queued, &code_hash, bytecode) {
        queued.push(
            RegisterSmartContractBytes {
                code_hash,
                code: bytecode.to_vec(),
            }
            .into(),
        );
    }
    if !queued_manifest_matches(queued, &manifest) {
        queued.push(RegisterSmartContractCode { manifest }.into());
    }
    Ok(())
}

pub(crate) fn prune_redundant_contract_ops<R: StateReadOnly>(
    state_ro: &R,
    queued: &mut Vec<InstructionBox>,
) {
    prune_redundant_contract_ops_with_metadata::<R, ()>(state_ro, queued, None);
}

fn prune_redundant_contract_ops_with_metadata<R, M>(
    state_ro: &R,
    queued: &mut Vec<InstructionBox>,
    metadata: Option<&mut Vec<M>>,
) where
    R: StateReadOnly,
{
    if queued.is_empty() {
        return;
    }
    if let Some(metadata) = metadata.as_ref() {
        debug_assert_eq!(
            metadata.len(),
            queued.len(),
            "overlay execution metadata must align with queued instructions",
        );
    }
    let mut manifest_cache: BTreeMap<Hash, Option<ContractManifest>> = BTreeMap::new();
    let mut code_cache: BTreeMap<Hash, Option<Vec<u8>>> = BTreeMap::new();
    let mut binding_cache: BTreeMap<ContractAddress, Option<Hash>> = BTreeMap::new();
    let retain: Vec<bool> = queued
        .iter()
        .map(|instr| {
            if let Some(reg) = instr.as_any().downcast_ref::<RegisterSmartContractCode>() {
                if let Some(hash) = reg.manifest().code_hash {
                    let existing = manifest_cache.entry(hash).or_insert_with(|| {
                        state_ro.world().contract_manifests().get(&hash).cloned()
                    });
                    if let Some(existing) = existing {
                        if existing == reg.manifest() {
                            return false;
                        }
                    }
                }
            } else if let Some(bytes) = instr.as_any().downcast_ref::<RegisterSmartContractBytes>()
            {
                let cached = code_cache.entry(*bytes.code_hash()).or_insert_with(|| {
                    state_ro
                        .world()
                        .contract_code()
                        .get(bytes.code_hash())
                        .cloned()
                });
                if cached
                    .as_ref()
                    .is_some_and(|existing| existing.as_slice() == bytes.code().as_slice())
                {
                    return false;
                }
            } else if let Some(activate) = instr.as_any().downcast_ref::<ActivateContractInstance>()
            {
                let key = activate.contract_address().clone();
                let bound = binding_cache
                    .entry(key.clone())
                    .or_insert_with(|| state_ro.world().contract_instances().get(&key).copied());
                if bound.is_some_and(|hash| hash == *activate.code_hash()) {
                    return false;
                }
            }
            true
        })
        .collect();
    if retain.iter().all(|keep| *keep) {
        return;
    }
    let prior = mem::take(queued);
    *queued = prior
        .into_iter()
        .zip(retain.iter().copied())
        .filter_map(|(instr, keep)| keep.then_some(instr))
        .collect();
    if let Some(metadata) = metadata {
        let prior = mem::take(metadata);
        *metadata = prior
            .into_iter()
            .zip(retain.into_iter())
            .filter_map(|(entry, keep)| keep.then_some(entry))
            .collect();
    }
}

#[derive(Debug, Clone)]
struct OverlayInstructionExecutionContext {
    authority: AccountId,
    contract_runtime_context: Option<crate::executor::ContractRuntimeExecutionContext>,
    entrypoint_authorization: Option<ContractEntrypointAuthorizationSnapshot>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum TxOverlaySource {
    #[default]
    Instructions,
    ContractCall,
    Ivm,
    IvmProved,
}

/// Overlay of a transaction's intended operations.
#[derive(Debug, Clone, Default)]
pub struct TxOverlay {
    instructions: Vec<InstructionBox>,
    execution_contexts: Option<Vec<OverlayInstructionExecutionContext>>,
    entrypoint_authorization: Option<ContractEntrypointAuthorizationSnapshot>,
    lifecycle_completion: Option<OverlayLifecycleCompletion>,
    ivm_gas_used: Option<u64>,
    completed_axt: Vec<ivm::axt::HostAxtState>,
    durable_state_overlay: BTreeMap<StatePath, Option<Vec<u8>>>,
    durable_state_authorizations:
        BTreeMap<StatePath, Option<ContractEntrypointAuthorizationSnapshot>>,
    source: TxOverlaySource,
    sccp_ivm_proved_execution_binding: Option<crate::state::SccpIvmProvedExecutionBindingV1>,
    byte_size: OnceLock<usize>,
}

/// Overlay plus optional host access log captured during the same VM run.
#[derive(Debug, Clone)]
pub(crate) struct PreparedTxOverlay {
    /// Built transaction overlay.
    pub(crate) overlay: TxOverlay,
    /// Dynamic state access log captured while building the overlay.
    pub(crate) access_log: Option<ivm::host::AccessLog>,
    /// Bytecode-derived scheduler fence for accesses whose concrete target is
    /// not proven by the instruction scanner.
    pub(crate) access_fence: VmAccessFence,
    /// Whether an opaque/nested or ledger-read syscall requires execution
    /// against the live scheduler state rather than the block-start snapshot.
    pub(crate) force_live_rebuild: bool,
    /// Canonical argument plan retained across a selective live-state rebuild.
    pub(crate) prepared_argument_record: Option<ivm::PreparedArgumentRecord>,
    /// Immutable validated contract retained for access derivation without
    /// another artifact hash, parse, decode, or byte copy.
    pub(crate) prepared_contract: Option<ivm::PreparedContract>,
}

/// Conservative scheduler scope required by the reachable syscall surface.
///
/// Concrete host logs are useful for diagnostics and conflict precision, but
/// they describe only the block-start execution. If a predecessor changes a
/// value used for control flow, selective re-execution may choose a different
/// target. This bytecode-derived fence keeps that target change inside the DAG
/// relation established before any overlay is applied.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum VmAccessFence {
    /// Every reachable syscall is VM-local.
    #[default]
    None,
    /// Reachable syscalls are limited to contract-owned durable state.
    State,
    /// Ledger, nested-contract, opaque, or unclassified access is reachable.
    Global,
}

impl VmAccessFence {
    /// Derive a fail-closed fence from decoded bytecode rather than CNTR claims.
    #[must_use]
    pub(crate) fn from_program_analysis(analysis: &ivm::analysis::ProgramAnalysis) -> Self {
        let mut fence = Self::None;
        for syscall in &analysis.syscalls {
            match ivm::syscalls::syscall_access(syscall.number) {
                ivm::syscalls::SyscallAccess::None => {}
                ivm::syscalls::SyscallAccess::StateRead
                | ivm::syscalls::SyscallAccess::StateWrite => {
                    if fence == Self::None {
                        fence = Self::State;
                    }
                }
                ivm::syscalls::SyscallAccess::LedgerRead
                | ivm::syscalls::SyscallAccess::LedgerWrite
                | ivm::syscalls::SyscallAccess::Dynamic => return Self::Global,
            }
        }
        fence
    }

    /// Return whether the bytecode can observe world state not represented by
    /// the durable-state read fingerprint.
    #[must_use]
    pub(crate) fn requires_live_rebuild(analysis: &ivm::analysis::ProgramAnalysis) -> bool {
        analysis.syscalls.iter().any(|syscall| {
            matches!(
                ivm::syscalls::syscall_access(syscall.number),
                ivm::syscalls::SyscallAccess::LedgerRead
                    | ivm::syscalls::SyscallAccess::LedgerWrite
                    | ivm::syscalls::SyscallAccess::Dynamic
            )
        })
    }

    /// Scheduler write key which serializes every access in the required scope.
    #[must_use]
    pub(crate) const fn scheduler_write_key(self) -> Option<&'static str> {
        match self {
            Self::None => None,
            Self::State => Some("state:*"),
            Self::Global => Some("*"),
        }
    }
}

/// Snapshot of the durable-state prefixes read while preparing a VM overlay.
///
/// Overlay construction runs before the block scheduler applies predecessors. A
/// later transaction must therefore re-run its VM when one of the durable paths
/// it observed has changed in the meantime; otherwise a read-modify-write can
/// commit the value computed from the stale block-start snapshot.
#[derive(Clone, Debug)]
pub(crate) struct DurableStateReadSnapshot {
    /// `None` means an invalid/unrepresentable host key forced a fail-closed
    /// fingerprint of the complete durable-state map.
    prefixes: Option<Vec<StatePath>>,
    fingerprint: [u8; 32],
}

impl DurableStateReadSnapshot {
    /// Capture all exact values and descendants covered by the host read log.
    ///
    /// The host uses the same logical key for exact reads and prefix operations
    /// such as `STATE_KEYS`. Fingerprinting the whole prefix is conservative for
    /// exact reads and complete for both forms. Deployed contracts report the
    /// concrete contract-instance namespace; raw IVM execution reports the
    /// unscoped path it actually uses.
    pub(crate) fn capture<R>(
        tx: &SignedTransaction,
        access_log: Option<&ivm::host::AccessLog>,
        state_ro: &R,
    ) -> Option<Self>
    where
        R: StateReadOnly,
    {
        if !matches!(
            tx.instructions(),
            Executable::ContractCall(_) | Executable::Ivm(_) | Executable::IvmProved(_)
        ) {
            return None;
        }
        let access_log = access_log?;
        if !access_log.durable_read_paths_complete {
            let fingerprint = durable_state_prefix_fingerprint(None, state_ro);
            return Some(Self {
                prefixes: None,
                fingerprint,
            });
        }
        if access_log.durable_read_paths.is_empty() {
            return None;
        }

        let mut prefixes = BTreeSet::new();
        for concrete_path in &access_log.durable_read_paths {
            let Ok(concrete_path) = StatePath::from_str(concrete_path) else {
                let fingerprint = durable_state_prefix_fingerprint(None, state_ro);
                return Some(Self {
                    prefixes: None,
                    fingerprint,
                });
            };
            prefixes.insert(concrete_path);
        }

        let prefixes = Some(prefixes.into_iter().collect::<Vec<_>>());
        let fingerprint = durable_state_prefix_fingerprint(prefixes.as_deref(), state_ro);
        Some(Self {
            prefixes,
            fingerprint,
        })
    }

    /// Return whether every observed durable-state prefix still has its
    /// block-preparation value.
    pub(crate) fn is_current<R>(&self, state_ro: &R) -> bool
    where
        R: StateReadOnly,
    {
        durable_state_prefix_fingerprint(self.prefixes.as_deref(), state_ro) == self.fingerprint
    }
}

fn durable_state_prefix_fingerprint<R>(prefixes: Option<&[StatePath]>, state_ro: &R) -> [u8; 32]
where
    R: StateReadOnly,
{
    fn frame(hasher: &mut Sha256, bytes: &[u8]) {
        let len = u64::try_from(bytes.len()).expect("slice length fits u64");
        hasher.update(len.to_le_bytes());
        hasher.update(bytes);
    }

    let mut hasher = Sha256::new();
    hasher.update(b"iroha:durable-state-read-snapshot:v1");
    let state = state_ro.world().smart_contract_state();
    let Some(prefixes) = prefixes else {
        hasher.update(u64::MAX.to_le_bytes());
        for (path, value) in state.iter() {
            let path_raw: &str = path.as_ref();
            frame(&mut hasher, path_raw.as_bytes());
            frame(&mut hasher, value);
        }
        return hasher.finalize().into();
    };
    let prefix_count = u64::try_from(prefixes.len()).expect("prefix count fits u64");
    hasher.update(prefix_count.to_le_bytes());
    for prefix in prefixes {
        let prefix_raw: &str = prefix.as_ref();
        frame(&mut hasher, prefix_raw.as_bytes());
        if let Some(value) = state.get(prefix) {
            hasher.update([1]);
            frame(&mut hasher, prefix_raw.as_bytes());
            frame(&mut hasher, value);
        } else {
            hasher.update([0]);
        }

        // Start directly at `prefix/`. Other valid paths such as `prefix-`
        // can sort between `prefix` and `prefix/`; beginning at `prefix` and
        // breaking on the first non-match would therefore miss descendants.
        let descendant_prefix_raw = format!("{prefix_raw}/");
        let descendant_prefix = StatePath::from_str(&descendant_prefix_raw)
            .expect("a durable-state path with a slash suffix remains a valid StatePath");
        for (path, value) in state.range(descendant_prefix..) {
            let path_raw: &str = path.as_ref();
            if !path_raw.starts_with(&descendant_prefix_raw) {
                break;
            }
            hasher.update([1]);
            frame(&mut hasher, path_raw.as_bytes());
            frame(&mut hasher, value);
        }
        hasher.update([0]);
    }
    hasher.finalize().into()
}

impl PreparedTxOverlay {
    fn new(
        overlay: TxOverlay,
        access_log: Option<ivm::host::AccessLog>,
        access_fence: VmAccessFence,
        force_live_rebuild: bool,
    ) -> Self {
        Self {
            overlay,
            access_log,
            access_fence,
            force_live_rebuild,
            prepared_argument_record: None,
            prepared_contract: None,
        }
    }

    fn with_prepared_argument_record(
        mut self,
        prepared_argument_record: Option<ivm::PreparedArgumentRecord>,
    ) -> Self {
        self.prepared_argument_record = prepared_argument_record;
        self
    }

    fn with_prepared_contract(mut self, contract: &ivm::PreparedContract) -> Self {
        self.prepared_contract = Some(contract.clone());
        self
    }
}

impl TxOverlay {
    /// Create an overlay from a list of instructions.
    pub fn from_instructions(instrs: Vec<InstructionBox>) -> Self {
        Self {
            instructions: instrs,
            execution_contexts: None,
            entrypoint_authorization: None,
            lifecycle_completion: None,
            ivm_gas_used: None,
            completed_axt: Vec::new(),
            durable_state_overlay: BTreeMap::new(),
            durable_state_authorizations: BTreeMap::new(),
            source: TxOverlaySource::Instructions,
            sccp_ivm_proved_execution_binding: None,
            byte_size: OnceLock::new(),
        }
    }

    #[cfg(test)]
    fn from_ivm_proved_instructions(
        instrs: Vec<InstructionBox>,
        _authority: &AccountId,
        contract_runtime_context: crate::executor::ContractRuntimeExecutionContext,
        entrypoint_authorization: ContractEntrypointAuthorizationSnapshot,
    ) -> Self {
        let execution_contexts = instrs
            .iter()
            .map(|_| OverlayInstructionExecutionContext {
                authority: contract_runtime_context.contract_subject.clone(),
                contract_runtime_context: Some(contract_runtime_context.clone()),
                entrypoint_authorization: Some(entrypoint_authorization.clone()),
            })
            .collect();
        Self {
            instructions: instrs,
            execution_contexts: Some(execution_contexts),
            entrypoint_authorization: Some(entrypoint_authorization),
            lifecycle_completion: None,
            ivm_gas_used: None,
            completed_axt: Vec::new(),
            durable_state_overlay: BTreeMap::new(),
            durable_state_authorizations: BTreeMap::new(),
            source: TxOverlaySource::IvmProved,
            sccp_ivm_proved_execution_binding: None,
            byte_size: OnceLock::new(),
        }
    }

    /// Create an overlay from IVM-produced instructions and observed IVM gas usage.
    pub fn from_ivm_instructions(instrs: Vec<InstructionBox>, ivm_gas_used: u64) -> Self {
        Self {
            instructions: instrs,
            execution_contexts: None,
            entrypoint_authorization: None,
            lifecycle_completion: None,
            ivm_gas_used: Some(ivm_gas_used),
            completed_axt: Vec::new(),
            durable_state_overlay: BTreeMap::new(),
            durable_state_authorizations: BTreeMap::new(),
            source: TxOverlaySource::Ivm,
            sccp_ivm_proved_execution_binding: None,
            byte_size: OnceLock::new(),
        }
    }

    /// Create an overlay from IVM-produced artifacts including durable state writes.
    pub fn from_ivm_execution(
        instrs: Vec<InstructionBox>,
        ivm_gas_used: u64,
        durable_state_overlay: BTreeMap<StatePath, Option<Vec<u8>>>,
    ) -> Self {
        let durable_state_authorizations = durable_state_overlay
            .keys()
            .cloned()
            .map(|path| (path, None))
            .collect();
        Self {
            instructions: instrs,
            execution_contexts: None,
            entrypoint_authorization: None,
            lifecycle_completion: None,
            ivm_gas_used: Some(ivm_gas_used),
            completed_axt: Vec::new(),
            durable_state_overlay,
            durable_state_authorizations,
            source: TxOverlaySource::Ivm,
            sccp_ivm_proved_execution_binding: None,
            byte_size: OnceLock::new(),
        }
    }

    fn from_host_execution(
        instructions: Vec<InstructionBox>,
        execution_contexts: Vec<OverlayInstructionExecutionContext>,
        ivm_gas_used: u64,
        completed_axt: Vec<ivm::axt::HostAxtState>,
        durable_state_overlay: BTreeMap<StatePath, Option<Vec<u8>>>,
        durable_state_authorizations: BTreeMap<
            StatePath,
            Option<ContractEntrypointAuthorizationSnapshot>,
        >,
    ) -> Self {
        debug_assert_eq!(instructions.len(), execution_contexts.len());
        Self {
            instructions,
            execution_contexts: Some(execution_contexts),
            entrypoint_authorization: None,
            lifecycle_completion: None,
            ivm_gas_used: Some(ivm_gas_used),
            completed_axt,
            durable_state_overlay,
            durable_state_authorizations,
            source: TxOverlaySource::ContractCall,
            sccp_ivm_proved_execution_binding: None,
            byte_size: OnceLock::new(),
        }
    }

    fn from_queued_execution(
        queued: Vec<crate::smartcontracts::ivm::host::QueuedInstruction>,
        ivm_gas_used: u64,
        completed_axt: Vec<ivm::axt::HostAxtState>,
        durable_state_overlay: BTreeMap<StatePath, Option<Vec<u8>>>,
        durable_state_authorizations: BTreeMap<
            StatePath,
            Option<ContractEntrypointAuthorizationSnapshot>,
        >,
        source: TxOverlaySource,
    ) -> Self {
        let mut instructions = Vec::with_capacity(queued.len());
        let mut execution_contexts = Vec::with_capacity(queued.len());
        for queued in queued {
            instructions.push(queued.instruction);
            execution_contexts.push(OverlayInstructionExecutionContext {
                authority: queued.authority,
                contract_runtime_context: queued.contract_runtime_context,
                entrypoint_authorization: queued.entrypoint_authorization,
            });
        }
        Self {
            instructions,
            execution_contexts: Some(execution_contexts),
            entrypoint_authorization: None,
            lifecycle_completion: None,
            ivm_gas_used: Some(ivm_gas_used),
            completed_axt,
            durable_state_overlay,
            durable_state_authorizations,
            source,
            sccp_ivm_proved_execution_binding: None,
            byte_size: OnceLock::new(),
        }
    }

    fn with_sccp_ivm_proved_execution_binding(
        mut self,
        binding: crate::state::SccpIvmProvedExecutionBindingV1,
    ) -> Self {
        debug_assert_eq!(self.source, TxOverlaySource::IvmProved);
        self.sccp_ivm_proved_execution_binding = Some(binding);
        self
    }

    fn from_ivm_proved_execution(
        queued: Vec<crate::smartcontracts::ivm::host::QueuedInstruction>,
        ivm_gas_used: u64,
        completed_axt: Vec<ivm::axt::HostAxtState>,
        durable_state_overlay: BTreeMap<StatePath, Option<Vec<u8>>>,
        durable_state_authorizations: BTreeMap<
            StatePath,
            Option<ContractEntrypointAuthorizationSnapshot>,
        >,
    ) -> Self {
        Self::from_queued_execution(
            queued,
            ivm_gas_used,
            completed_axt,
            durable_state_overlay,
            durable_state_authorizations,
            TxOverlaySource::IvmProved,
        )
    }

    /// Is this overlay empty?
    pub fn is_empty(&self) -> bool {
        self.instructions.is_empty()
            && self.completed_axt.is_empty()
            && self.durable_state_overlay.is_empty()
    }

    /// Number of instructions in this overlay.
    pub fn instruction_count(&self) -> usize {
        self.instructions.len()
    }

    /// Whether this overlay carries durable smart-contract state changes.
    pub fn has_durable_state_changes(&self) -> bool {
        !self.completed_axt.is_empty()
            || !self.durable_state_overlay.is_empty()
            || self.instructions.iter().any(|instruction| {
                instruction
                    .as_any()
                    .downcast_ref::<iroha_data_model::isi::bridge::RecordSccpMessage>()
                    .is_some()
            })
    }

    /// Iterate over instructions in this overlay.
    pub fn instructions(&self) -> impl ExactSizeIterator<Item = &InstructionBox> {
        self.instructions.iter()
    }

    /// Borrow the overlay instructions as a slice.
    pub fn instruction_slice(&self) -> &[InstructionBox] {
        &self.instructions
    }

    /// Borrow the durable smart-contract state overlay accumulated during IVM execution.
    pub fn durable_state_overlay(&self) -> &BTreeMap<StatePath, Option<Vec<u8>>> {
        &self.durable_state_overlay
    }

    /// Return IVM gas used during overlay prepass, when the source executable was `Executable::Ivm`.
    pub fn ivm_gas_used(&self) -> Option<u64> {
        self.ivm_gas_used
    }

    /// Approximate byte size of this overlay when serialized via Norito TLV.
    pub fn byte_size(&self) -> usize {
        *self.byte_size.get_or_init(|| {
            self.instructions
                .iter()
                .map(|i| NoritoEncode::encode(i).len())
                .sum()
        })
    }

    /// Apply the overlay to the given state transaction via the runtime executor.
    /// Executes instructions in chunks to bound peak working memory.
    ///
    /// # Errors
    /// Returns an error if executing any instruction fails validation or the executor rejects it.
    pub fn apply(
        &self,
        state_tx: &mut StateTransaction<'_, '_>,
        authority: &AccountId,
    ) -> Result<(), ValidationFail> {
        self.apply_inner(state_tx, authority, self.instructions.len().max(1), None)
    }

    /// Apply the overlay with a specific chunk size (number of instructions per chunk).
    ///
    /// # Errors
    /// Returns an error if executing any instruction fails validation or the executor rejects it.
    pub fn apply_with_chunk(
        &self,
        state_tx: &mut StateTransaction<'_, '_>,
        authority: &AccountId,
        chunk_size: usize,
    ) -> Result<(), ValidationFail> {
        self.apply_inner(state_tx, authority, chunk_size.max(1), None)
    }

    /// Apply the exact signed plain-transaction overlay with a scoped bootstrap authorization.
    pub(crate) fn apply_signed_transaction_with_chunk(
        &self,
        state_tx: &mut StateTransaction<'_, '_>,
        authority: &AccountId,
        chunk_size: usize,
        bootstrap_authorization: Option<
            &crate::executor::ContractDeploymentSelfBootstrapAuthorization,
        >,
    ) -> Result<(), ValidationFail> {
        self.apply_inner(
            state_tx,
            authority,
            chunk_size.max(1),
            bootstrap_authorization,
        )
    }

    fn validate_execution_context(
        world: &impl WorldReadOnly,
        execution_context: &OverlayInstructionExecutionContext,
    ) -> Result<(), ValidationFail> {
        match (
            execution_context.contract_runtime_context.as_ref(),
            execution_context.entrypoint_authorization.as_ref(),
        ) {
            (Some(runtime_context), Some(authorization)) => {
                validate_overlay_contract_runtime_context(world, runtime_context)?;
                if runtime_context.contract_address != authorization.contract_address
                    || runtime_context.contract_alias != authorization.contract_alias
                    || runtime_context.entrypoint != authorization.entrypoint
                    || execution_context.authority != runtime_context.contract_subject
                {
                    return Err(ValidationFail::NotPermitted(
                        "prepared contract effect does not match its immutable authorization snapshot"
                            .to_owned(),
                    ));
                }
                authorization.validate(world)
            }
            (Some(_), None) => Err(ValidationFail::NotPermitted(
                "prepared contract effect is missing its entrypoint authorization snapshot"
                    .to_owned(),
            )),
            (None, Some(_)) => Err(ValidationFail::InternalError(
                "overlay entrypoint authorization has no runtime contract context".to_owned(),
            )),
            (None, None) => Ok(()),
        }
    }

    fn durable_path_requires_authorization(path: &StatePath) -> bool {
        let path = path.as_ref();
        path.starts_with("sc/")
            || (path.starts_with(code::CONTRACT_LIFECYCLE_STATE_PREFIX)
                && path
                    .as_bytes()
                    .get(code::CONTRACT_LIFECYCLE_STATE_PREFIX.len())
                    == Some(&b'/'))
    }

    fn validate_durable_authorizations(
        &self,
        world: &impl WorldReadOnly,
    ) -> Result<(), ValidationFail> {
        if self.durable_state_overlay.len() != self.durable_state_authorizations.len()
            || !self
                .durable_state_overlay
                .keys()
                .eq(self.durable_state_authorizations.keys())
        {
            return Err(ValidationFail::InternalError(
                "durable state overlay authorization keys are structurally inconsistent".to_owned(),
            ));
        }
        for (path, authorization) in &self.durable_state_authorizations {
            if (self.source == TxOverlaySource::IvmProved
                || Self::durable_path_requires_authorization(path))
                && authorization.is_none()
            {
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

    fn apply_inner(
        &self,
        state_tx: &mut StateTransaction<'_, '_>,
        authority: &AccountId,
        chunk: usize,
        bootstrap_authorization: Option<
            &crate::executor::ContractDeploymentSelfBootstrapAuthorization,
        >,
    ) -> Result<(), ValidationFail> {
        if let Some(authorization) = bootstrap_authorization {
            if self.source != TxOverlaySource::Instructions {
                return Err(ValidationFail::InternalError(
                    "contract deployment bootstrap authorization attached to a non-instruction overlay"
                        .to_owned(),
                ));
            }
            authorization.validate_instruction_sequence(authority, &self.instructions)?;
        }
        let prior_sccp_ivm_proved_execution_binding =
            state_tx.sccp_ivm_proved_execution_binding.clone();
        state_tx.sccp_ivm_proved_execution_binding = self.sccp_ivm_proved_execution_binding.clone();
        let result = (|| -> Result<(), ValidationFail> {
            if self.source == TxOverlaySource::IvmProved {
                crate::validation_fee::enforce_ivm_proved_completed_axt_admission(
                    self.completed_axt.len(),
                    state_tx,
                )?;
            }
            let has_contract_effect = self.lifecycle_completion.is_some()
                || self.execution_contexts.as_ref().is_some_and(|contexts| {
                    contexts.iter().any(|context| {
                        context.contract_runtime_context.is_some()
                            || context.entrypoint_authorization.is_some()
                    })
                })
                || self
                    .durable_state_authorizations
                    .values()
                    .any(Option::is_some);
            if has_contract_effect && self.entrypoint_authorization.is_none() {
                return Err(ValidationFail::NotPermitted(
                    "contract overlay is missing its root authorization snapshot".to_owned(),
                ));
            }
            if let Some(completion) = self.lifecycle_completion.as_ref() {
                code::validate_contract_lifecycle_completion(
                    &state_tx.world,
                    &completion.contract_address,
                    completion.pending,
                )?;
            }
            if let Some(authorization) = self.entrypoint_authorization.as_ref() {
                if !authorization.is_root() {
                    return Err(ValidationFail::NotPermitted(
                        "contract overlay root authorization contains a parent invocation"
                            .to_owned(),
                    ));
                }
                authorization.validate_for_authority(&state_tx.world, authority)?;
                let retains_root = self
                    .execution_contexts
                    .iter()
                    .flat_map(|contexts| contexts.iter())
                    .filter_map(|context| context.entrypoint_authorization.as_ref())
                    .chain(
                        self.durable_state_authorizations
                            .values()
                            .filter_map(Option::as_ref),
                    )
                    .all(|effect| effect.descends_from(authorization));
                if !retains_root {
                    return Err(ValidationFail::NotPermitted(
                        "contract overlay effect does not retain the root invocation chain"
                            .to_owned(),
                    ));
                }
            }
            if let Some(execution_contexts) = self.execution_contexts.as_ref() {
                if execution_contexts.len() != self.instructions.len() {
                    return Err(ValidationFail::InternalError(
                        "overlay execution context count does not match its instruction count"
                            .to_owned(),
                    ));
                }
                for execution_context in execution_contexts {
                    Self::validate_execution_context(&state_tx.world, execution_context)?;
                }
            }
            self.validate_durable_authorizations(&state_tx.world)?;
            let executor = state_tx.world.executor.clone();
            let mut instruction_index = 0usize;
            for chunk_instrs in self.instructions.chunks(chunk) {
                for instr in chunk_instrs {
                    if let Some(authorization) = self.entrypoint_authorization.as_ref() {
                        authorization.validate_for_authority(&state_tx.world, authority)?;
                    }
                    let execution_context = self
                        .execution_contexts
                        .as_ref()
                        .map(|contexts| &contexts[instruction_index]);
                    if let Some(execution_context) = execution_context {
                        Self::validate_execution_context(&state_tx.world, execution_context)?;
                    }
                    let effect_authority =
                        execution_context.map_or(authority, |context| &context.authority);
                    if let Some(dvp) = instr.as_any().downcast_ref::<DvpIsi>() {
                        admission_validate_dvp(effect_authority, state_tx, dvp)
                            .map_err(ValidationFail::from)?;
                    } else if let Some(pvp) = instr.as_any().downcast_ref::<PvpIsi>() {
                        admission_validate_pvp(effect_authority, state_tx, pvp)
                            .map_err(ValidationFail::from)?;
                    } else if let Some(fx) = instr.as_any().downcast_ref::<SettleFxCorridor>() {
                        admission_validate_fx_corridor(effect_authority, state_tx, fx)
                            .map_err(ValidationFail::from)?;
                    } else if let Some(settlement) =
                        instr.as_any().downcast_ref::<SettlementInstructionBox>()
                    {
                        match settlement {
                            SettlementInstructionBox::Dvp(dvp) => {
                                admission_validate_dvp(effect_authority, state_tx, dvp)
                                    .map_err(ValidationFail::from)?;
                            }
                            SettlementInstructionBox::Pvp(pvp) => {
                                admission_validate_pvp(effect_authority, state_tx, pvp)
                                    .map_err(ValidationFail::from)?;
                            }
                            SettlementInstructionBox::SettleFxCorridor(fx) => {
                                admission_validate_fx_corridor(effect_authority, state_tx, fx)
                                    .map_err(ValidationFail::from)?;
                            }
                            SettlementInstructionBox::SetFxCorridorPolicy(_) => {}
                        }
                    }
                    if let Some(reg_asset_definition) = extract_register_asset_definition(instr) {
                        ensure_asset_definition_registration_allowed(
                            state_tx,
                            effect_authority,
                            &reg_asset_definition,
                        )?;
                    }
                    if let Some(execution_context) = execution_context {
                        executor.execute_borrowed_transaction_overlay_instruction(
                            state_tx,
                            &execution_context.authority,
                            instr,
                            execution_context.contract_runtime_context.as_ref(),
                            instruction_index,
                            bootstrap_authorization,
                        )?;
                    } else {
                        executor.execute_borrowed_transaction_overlay_instruction(
                            state_tx,
                            authority,
                            instr,
                            None,
                            instruction_index,
                            bootstrap_authorization,
                        )?;
                    }
                    // The just-executed leaf may revoke its own permission or mutate its own live
                    // binding. Revalidate both the selected root and this exact leaf immediately,
                    // including after the final queued effect.
                    if let Some(authorization) = self.entrypoint_authorization.as_ref() {
                        authorization.validate_for_authority(&state_tx.world, authority)?;
                    }
                    if let Some(execution_context) = execution_context {
                        Self::validate_execution_context(&state_tx.world, execution_context)?;
                    }
                    instruction_index = instruction_index.saturating_add(1);
                }
            }
            // Revalidate immediately before committing the lifecycle tombstone. Queued effects
            // can invoke helper contracts, so the pre-execution check alone cannot detect a
            // deactivate/reactivate ABA staged while hajimari or kaizen is running.
            if let Some(completion) = self.lifecycle_completion.as_ref() {
                code::validate_contract_lifecycle_completion(
                    &state_tx.world,
                    &completion.contract_address,
                    completion.pending,
                )?;
            }
            // Queued instructions may revoke the selected permission or change the live contract
            // binding. Recheck after they finish so a stale authorization cannot guard durable
            // writes merely because it was valid at the start of overlay application.
            if let Some(authorization) = self.entrypoint_authorization.as_ref() {
                authorization.validate_for_authority(&state_tx.world, authority)?;
            }
            self.validate_durable_authorizations(&state_tx.world)?;
            crate::smartcontracts::ivm::host::HostExecutionArtifacts::record_completed_axt_states(
                state_tx,
                self.completed_axt.clone(),
            );
            for (path, value) in &self.durable_state_overlay {
                if let Some(authorization) = self
                    .durable_state_authorizations
                    .get(path)
                    .and_then(Option::as_ref)
                {
                    authorization.validate(&state_tx.world)?;
                }
                if let Some(stored) = value {
                    state_tx
                        .world
                        .smart_contract_state
                        .insert(path.clone(), stored.clone());
                } else {
                    state_tx.world.smart_contract_state.remove(path.clone());
                }
            }
            Ok(())
        })();
        state_tx.sccp_ivm_proved_execution_binding = prior_sccp_ivm_proved_execution_binding;
        result
    }

    fn with_entrypoint_authorization(
        mut self,
        authorization: Option<ContractEntrypointAuthorizationSnapshot>,
    ) -> Self {
        self.entrypoint_authorization = authorization;
        self
    }

    #[cfg(test)]
    fn with_lifecycle_completion(
        mut self,
        contract_address: &ContractAddress,
        pending: Option<code::PendingContractLifecycle>,
    ) -> Self {
        self.lifecycle_completion = pending.map(|pending| OverlayLifecycleCompletion {
            contract_address: contract_address.clone(),
            pending,
        });
        self
    }
}

fn tx_overlay_from_host_queued<R: StateReadOnly>(
    state_ro: &R,
    queued: Vec<crate::smartcontracts::ivm::host::QueuedInstruction>,
    ivm_gas_used: u64,
    completed_axt: Vec<ivm::axt::HostAxtState>,
    durable_state_overlay: BTreeMap<StatePath, Option<Vec<u8>>>,
    durable_state_authorizations: BTreeMap<
        StatePath,
        Option<ContractEntrypointAuthorizationSnapshot>,
    >,
) -> TxOverlay {
    let mut queued_instructions: Vec<_> = queued
        .iter()
        .map(|queued| queued.instruction.clone())
        .collect();
    let mut execution_contexts: Vec<_> = queued
        .into_iter()
        .map(|queued| OverlayInstructionExecutionContext {
            authority: queued.authority,
            contract_runtime_context: queued.contract_runtime_context,
            entrypoint_authorization: queued.entrypoint_authorization,
        })
        .collect();
    prune_redundant_contract_ops_with_metadata(
        state_ro,
        &mut queued_instructions,
        Some(&mut execution_contexts),
    );
    TxOverlay::from_host_execution(
        queued_instructions,
        execution_contexts,
        ivm_gas_used,
        completed_axt,
        durable_state_overlay,
        durable_state_authorizations,
    )
}

fn tx_overlay_from_ivm_proved_replay<R: StateReadOnly>(
    state_ro: &R,
    replay: IvmProvedReplay,
) -> TxOverlay {
    let IvmProvedReplay {
        queued: replay_queued,
        completed_axt,
        durable_state_overlay,
        durable_state_authorizations,
        access_log: _,
        gas_used,
        events_commitment: _,
        trace_hash: _,
    } = replay;
    let mut queued_instructions: Vec<_> = replay_queued
        .iter()
        .map(|queued| queued.instruction.clone())
        .collect();
    let mut execution_contexts: Vec<_> = replay_queued
        .into_iter()
        .map(|queued| OverlayInstructionExecutionContext {
            authority: queued.authority,
            contract_runtime_context: queued.contract_runtime_context,
            entrypoint_authorization: queued.entrypoint_authorization,
        })
        .collect();
    prune_redundant_contract_ops_with_metadata(
        state_ro,
        &mut queued_instructions,
        Some(&mut execution_contexts),
    );
    let queued = queued_instructions
        .into_iter()
        .zip(execution_contexts)
        .map(|(instruction, execution_context)| {
            crate::smartcontracts::ivm::host::QueuedInstruction {
                instruction,
                authority: execution_context.authority,
                contract_runtime_context: execution_context.contract_runtime_context,
                entrypoint_authorization: execution_context.entrypoint_authorization,
            }
        })
        .collect();
    TxOverlay::from_ivm_proved_execution(
        queued,
        gas_used,
        completed_axt,
        durable_state_overlay,
        durable_state_authorizations,
    )
}

struct GenericOverlayExecution {
    overlay: TxOverlay,
    access_log: Option<ivm::host::AccessLog>,
    access_fence: VmAccessFence,
    force_live_rebuild: bool,
}

fn validate_generic_program_context<R: StateReadOnly>(
    state_ro: &R,
    tx: &SignedTransaction,
    summary: &GenericProgramSummary,
) -> Result<(), OverlayBuildError> {
    crate::smartcontracts::ivm::validate_generic_execution_context(
        state_ro.world(),
        tx.metadata(),
        summary.code_hash,
    )
    .map_err(|error| OverlayBuildError::ContractCall(error.to_string()))
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn execute_generic_program_overlay<R>(
    tx: &SignedTransaction,
    state_ro: &R,
    summary: &GenericProgramSummary,
    ivm_cache: &mut IvmCache,
    accounts: Arc<Vec<AccountId>>,
    streaming_meta: StreamingOverlayMetadata,
    zk_enabled: bool,
    max_cycles: Option<u64>,
    capture_access_log: bool,
) -> Result<GenericOverlayExecution, OverlayBuildError>
where
    R: StateReadOnly + QueryStateSource,
{
    validate_generic_program_context(state_ro, tx, summary)?;
    let meta = summary.metadata.clone();
    validate_header_policy(&meta).map_err(OverlayBuildError::HeaderPolicy)?;
    let wants_zk = meta.mode & ivm::ivm_mode::ZK != 0;
    if wants_zk && !zk_enabled {
        return Err(OverlayBuildError::HeaderPolicy(
            IvmAdmissionError::UnsupportedFeatureBits(ivm::ivm_mode::ZK),
        ));
    }
    let governed_cycles = crate::smartcontracts::ivm::validate_cycle_limits(
        &meta,
        state_ro.pipeline().ivm_max_cycles_upper_bound,
        state_ro.world().parameters().smart_contract().fuel(),
    )
    .map_err(OverlayBuildError::HeaderPolicy)?;
    enforce_pre_execution_policy(state_ro.pipeline().ivm_max_cycles_upper_bound, &meta)?;
    let tx_gas_limit = require_tx_gas_limit(tx)?;
    let amx_analysis = cached_generic_amx_analysis(ivm_cache, summary)?;
    let access_fence = VmAccessFence::from_program_analysis(&amx_analysis);
    let force_live_rebuild = VmAccessFence::requires_live_rebuild(&amx_analysis);
    let prepared_contract_cache = ivm_cache.prepared_contract_cache();
    let mut vm = ivm_cache
        .checkout_generic_runtime(summary, tx_gas_limit, smart_contract_heap_limit(state_ro))
        .map_err(OverlayBuildError::IvmLoad)?;

    let mut host = crate::smartcontracts::ivm::host::CoreHostImpl::with_accounts(
        tx.authority().clone(),
        accounts,
    );
    host.set_output_limits_from_parameters(state_ro.world().parameters().smart_contract());
    host.set_generic_execution();
    host.set_prepared_contract_cache(prepared_contract_cache);
    host.set_amx_analysis(amx_analysis);
    let amx_limits =
        crate::smartcontracts::ivm::host::CoreHost::amx_limits_from_config(state_ro.pipeline());
    host.set_amx_limits(amx_limits);
    host.hydrate_axt_state(state_ro)?;
    host.set_public_inputs_from_parameters(state_ro.world().parameters());
    host.set_vrf_epoch_seeds_from_world(state_ro.world());
    host.set_query_state(state_ro);
    host.set_bound_contract_records_by_subject_snapshot(
        code::snapshot_bound_contract_records_by_subject(state_ro),
    );
    apply_streaming_metadata(&mut host, streaming_meta);
    #[cfg(feature = "telemetry")]
    host.set_telemetry(state_ro.metrics().clone());
    host.set_crypto_config(state_ro.crypto());
    host.set_zk_config(state_ro.zk());
    host.set_chain_id(state_ro.chain_id());
    host.set_zk_snapshots_from_world(state_ro.world(), state_ro.zk())
        .map_err(OverlayBuildError::IvmRun)?;
    if capture_access_log {
        host = host.with_access_logging();
    }
    begin_overlay_access_log(&mut host, capture_access_log)?;
    let effective_cycles =
        max_cycles.map_or(governed_cycles.get(), |cap| cap.min(governed_cycles.get()));
    vm.set_max_cycles(effective_cycles);
    vm.set_gas_limit(tx_gas_limit);
    vm.set_zk_trace_enabled(false);
    run_vm_with_host(&mut vm, &mut host)?;
    let ivm_gas_used = tx_gas_limit.saturating_sub(vm.remaining_gas());
    let access_log = finish_overlay_access_log(&mut host, capture_access_log)?;
    let queued = host.drain_queued_instructions_with_contract_runtime_context(None);
    let (durable_state_overlay, durable_state_authorizations) =
        host.drain_durable_state_overlay_with_authorizations();
    let completed_axt = host.drain_completed_axt_states();
    let overlay = tx_overlay_from_host_queued(
        state_ro,
        queued,
        ivm_gas_used,
        completed_axt,
        durable_state_overlay,
        durable_state_authorizations,
    );
    Ok(GenericOverlayExecution {
        overlay,
        access_log,
        access_fence,
        force_live_rebuild,
    })
}

/// Build an overlay for a signed transaction without mutating state.
///
/// # Errors
/// Returns an error when the IVM header fails policy checks, loading fails, or VM execution fails.
pub fn build_overlay_for_transaction<R>(
    tx: &SignedTransaction,
    state_ro: &R,
) -> Result<TxOverlay, OverlayBuildError>
where
    R: StateReadOnly + QueryStateSource,
{
    let mut ivm_cache = crate::smartcontracts::ivm::cache::IvmCache::new();
    build_overlay_for_transaction_with_cache(tx, state_ro, &mut ivm_cache)
}

/// Build an overlay for a signed transaction using a caller-provided IVM cache.
///
/// # Errors
/// Returns an error when the IVM header fails policy checks, loading fails, or VM execution fails.
#[allow(clippy::too_many_lines)]
pub fn build_overlay_for_transaction_with_cache<R>(
    tx: &SignedTransaction,
    state_ro: &R,
    ivm_cache: &mut crate::smartcontracts::ivm::cache::IvmCache,
) -> Result<TxOverlay, OverlayBuildError>
where
    R: StateReadOnly + QueryStateSource,
{
    let plan = match tx.instructions() {
        Executable::Instructions(batch) => {
            // We already have fully-formed owned instructions; just clone boxes.
            let mut instrs: Vec<InstructionBox> = batch.iter().cloned().collect();
            prune_redundant_contract_ops(state_ro, &mut instrs);
            return Ok(TxOverlay::from_instructions(instrs));
        }
        Executable::Batch(_) => {
            return Err(OverlayBuildError::ContractCall(
                "Executable::Batch must execute through the live scheduler barrier".to_owned(),
            ));
        }
        Executable::ContractCall(call) => {
            let identity = code::fetch_bound_contract_identity(state_ro, &call.contract_address)
                .ok_or_else(|| {
                    OverlayBuildError::ContractCall(format!(
                        "contract instance `{}` not found in WSV",
                        call.contract_address
                    ))
                })?;
            crate::executor::ensure_contract_invocation_code_hash(call, identity.code_hash)
                .map_err(|error| OverlayBuildError::ContractCall(error.to_string()))?;
            let code_hash = identity.code_hash;
            let manifest = state_ro
                .world()
                .contract_manifests()
                .get(&code_hash)
                .ok_or_else(|| {
                    OverlayBuildError::ContractCall(format!(
                        "contract instance `{}` has no manifest",
                        call.contract_address
                    ))
                })?;
            let code_bytes = state_ro
                .world()
                .contract_code()
                .get(&code_hash)
                .ok_or_else(|| {
                    OverlayBuildError::ContractCall(format!(
                        "contract instance `{}` has no bytecode",
                        call.contract_address
                    ))
                })?;
            let summary = ivm_cache
                .summarize_program_with_hash(code_hash, code_bytes.as_ref())
                .map_err(map_program_summary_error)?;
            let gas_limit = require_tx_gas_limit(tx)?;
            let meta = summary.metadata.clone();
            validate_header_policy(&meta).map_err(OverlayBuildError::HeaderPolicy)?;

            let wants_zk = meta.mode & ivm::ivm_mode::ZK != 0;
            if wants_zk && !(state_ro.zk().halo2.enabled || state_ro.zk().stark.enabled) {
                return Err(OverlayBuildError::HeaderPolicy(
                    IvmAdmissionError::UnsupportedFeatureBits(ivm::ivm_mode::ZK),
                ));
            }

            enforce_pre_execution_policy(state_ro.pipeline().ivm_max_cycles_upper_bound, &meta)?;
            validate_bound_contract_manifest(manifest, &summary)?;

            let amx_analysis = cached_amx_analysis(ivm_cache, &summary, code_bytes.as_ref())?;
            let lifecycle_transition = crate::executor::validate_prepared_contract_lifecycle_call(
                state_ro.world(),
                &call.contract_address,
                summary.code_hash,
                summary.prepared_contract(),
                &call.entrypoint,
            )
            .map_err(|error| OverlayBuildError::ContractCall(error.to_string()))?;
            let entrypoint_authorization = crate::executor::authorize_prepared_contract_selector(
                state_ro.world(),
                tx.authority(),
                summary.prepared_contract(),
                &call.entrypoint,
                &identity,
            )
            .map_err(|error| OverlayBuildError::ContractCall(error.to_string()))?;
            let contract_call_context = parse_prepared_contract_invocation_execution_context(
                call,
                summary.prepared_contract(),
                gas_limit,
                None,
            )?;
            let vm = summary
                .checkout_runtime(gas_limit, smart_contract_heap_limit(state_ro))
                .map_err(OverlayBuildError::IvmLoad)?;
            let contract_subject =
                code::fetch_bound_contract_subject(state_ro, &call.contract_address).ok_or_else(
                    || {
                        OverlayBuildError::ContractCall(format!(
                            "contract instance `{}` has no valid subject binding",
                            call.contract_address
                        ))
                    },
                )?;
            let runtime_context = crate::executor::ContractRuntimeExecutionContext {
                contract_subject,
                contract_address: call.contract_address.clone(),
                contract_alias: identity.contract_alias.clone(),
                entrypoint: contract_call_context
                    .entrypoint
                    .clone()
                    .expect("contract invocation parser must set entrypoint"),
            };
            ContractOverlayPlan {
                summary,
                vm,
                gas_limit,
                call_context: contract_call_context,
                runtime_context,
                authorization: entrypoint_authorization,
                amx_analysis,
                lifecycle: lifecycle_transition.map(|pending| OverlayLifecycleCompletion {
                    contract_address: call.contract_address.clone(),
                    pending,
                }),
                artifact_to_register: None,
                snapshot_bound_contracts: false,
            }
        }
        Executable::Ivm(bytecode) => {
            // Validate header against node policy
            let admitted = ivm_cache
                .summarize_executable(bytecode.as_ref())
                .map_err(map_program_summary_error)?;
            let summary = match admitted {
                ExecutableProgramSummary::Contract(summary) => summary,
                ExecutableProgramSummary::Generic(summary) => {
                    let execution = execute_generic_program_overlay(
                        tx,
                        state_ro,
                        &summary,
                        ivm_cache,
                        state_ro.accounts_snapshot(),
                        resolve_streaming_metadata(state_ro, tx.authority()),
                        state_ro.zk().halo2.enabled || state_ro.zk().stark.enabled,
                        None,
                        false,
                    )?;
                    return Ok(execution.overlay);
                }
            };
            let gas_limit = require_tx_gas_limit(tx)?;
            let meta = summary.metadata.clone();
            validate_header_policy(&meta).map_err(OverlayBuildError::HeaderPolicy)?;
            // ABI gating is handled in validate_header_policy (v1-only release).

            let wants_zk = meta.mode & ivm::ivm_mode::ZK != 0;
            if wants_zk && !(state_ro.zk().halo2.enabled || state_ro.zk().stark.enabled) {
                return Err(OverlayBuildError::HeaderPolicy(
                    IvmAdmissionError::UnsupportedFeatureBits(ivm::ivm_mode::ZK),
                ));
            }

            enforce_pre_execution_policy(state_ro.pipeline().ivm_max_cycles_upper_bound, &meta)?;
            validate_contract_binding(state_ro, tx, &summary)?;

            let amx_analysis = cached_amx_analysis(ivm_cache, &summary, bytecode.as_ref())?;
            let (contract_call_context, runtime_context, entrypoint_authorization) =
                authorize_and_prepare_raw_contract_dispatch(state_ro, tx, &summary, gas_limit)?;
            let vm = summary
                .checkout_runtime(gas_limit, smart_contract_heap_limit(state_ro))
                .map_err(OverlayBuildError::IvmLoad)?;
            ContractOverlayPlan {
                summary,
                vm,
                gas_limit,
                call_context: contract_call_context,
                runtime_context,
                authorization: entrypoint_authorization,
                amx_analysis,
                lifecycle: None,
                artifact_to_register: Some(bytecode.as_ref()),
                snapshot_bound_contracts: true,
            }
        }
        Executable::IvmProved(proved) => {
            // Validate header against node policy (same checks as `Executable::Ivm`).
            let summary = ivm_cache
                .summarize_program(proved.bytecode.as_ref())
                .map_err(map_program_summary_error)?;
            let gas_limit = require_tx_gas_limit(tx)?;
            let meta = summary.metadata.clone();
            validate_header_policy(&meta).map_err(OverlayBuildError::HeaderPolicy)?;

            let wants_zk = meta.mode & ivm::ivm_mode::ZK != 0;
            if !wants_zk {
                return Err(OverlayBuildError::ZkProof(
                    "Executable::IvmProved requires IVM ZK mode bit (mode & ZK != 0)".to_owned(),
                ));
            }

            enforce_pre_execution_policy(state_ro.pipeline().ivm_max_cycles_upper_bound, &meta)?;
            validate_contract_binding(state_ro, tx, &summary)?;
            let selector = crate::executor::requested_contract_entrypoint(tx.metadata())
                .map_err(|error| OverlayBuildError::ContractCall(error.to_string()))?
                .ok_or_else(|| {
                    OverlayBuildError::ContractCall(
                        "self-describing proved raw-IVM contract dispatch requires explicit contract_entrypoint metadata"
                            .to_owned(),
                    )
                })?;
            let identity = crate::executor::require_raw_contract_runtime_identity(
                state_ro.world(),
                summary.code_hash,
                tx.metadata(),
            )
            .map_err(|error| OverlayBuildError::ContractCall(error.to_string()))?;
            let entrypoint_authorization =
                crate::executor::authorize_prepared_raw_contract_selector(
                    state_ro.world(),
                    tx.authority(),
                    summary.prepared_contract(),
                    &selector,
                    &identity,
                )
                .map_err(|error| OverlayBuildError::ContractCall(error.to_string()))?;

            // Proved executions do not support the implicit manifest registration append;
            // if a manifest is attached and missing from WSV, reject deterministically.
            enforce_manifest_is_pre_registered(state_ro, tx, summary.code_hash)?;

            let replay = verify_ivm_proved_execution(state_ro, tx, proved, &summary)?;
            let execution_binding =
                sccp_ivm_proved_execution_binding(state_ro, tx, proved, replay.gas_used)?;
            let _ = gas_limit; // still required for admission (fees), even when skipping VM.
            return Ok(tx_overlay_from_ivm_proved_replay(state_ro, replay)
                .with_sccp_ivm_proved_execution_binding(execution_binding)
                .with_entrypoint_authorization(Some(entrypoint_authorization)));
        }
    };

    let ContractOverlayPlan {
        summary,
        mut vm,
        gas_limit,
        call_context,
        runtime_context,
        authorization,
        amx_analysis,
        lifecycle,
        artifact_to_register,
        snapshot_bound_contracts,
    } = plan;
    let runtime_context = Some(runtime_context);
    let accounts = state_ro.accounts_snapshot();
    let mut host =
        crate::smartcontracts::ivm::host::CoreHostImpl::with_accounts_and_argument_record(
            tx.authority().clone(),
            accounts,
            call_context.argument_record.clone(),
        );
    host.set_output_limits_from_parameters(state_ro.world().parameters().smart_contract());
    host.set_prepared_contract_cache(summary.prepared_contract_cache());
    host.set_amx_analysis(amx_analysis);
    host.set_amx_limits(
        crate::smartcontracts::ivm::host::CoreHost::amx_limits_from_config(state_ro.pipeline()),
    );
    host.hydrate_axt_state(state_ro)?;
    host.set_public_inputs_from_parameters(state_ro.world().parameters());
    host.set_vrf_epoch_seeds_from_world(state_ro.world());
    host.set_query_state(state_ro);
    host.set_contract_runtime_context(runtime_context.clone());
    host.set_contract_entrypoint_authorization(Some(authorization.clone()));
    if let Some(completion) = lifecycle.as_ref() {
        host.set_contract_lifecycle_transition(&completion.contract_address, completion.pending);
    }
    if snapshot_bound_contracts {
        host.set_bound_contract_records_by_subject_snapshot(
            code::snapshot_bound_contract_records_by_subject(state_ro),
        );
    }
    apply_streaming_metadata(
        &mut host,
        resolve_streaming_metadata(state_ro, tx.authority()),
    );
    #[cfg(feature = "telemetry")]
    host.set_telemetry(state_ro.metrics().clone());
    host.set_crypto_config(state_ro.crypto());
    host.set_zk_config(state_ro.zk());
    host.set_chain_id(state_ro.chain_id());
    host.set_zk_snapshots_from_world(state_ro.world(), state_ro.zk())
        .map_err(OverlayBuildError::IvmRun)?;
    vm.set_gas_limit(gas_limit);
    apply_contract_call_execution_context(&mut vm, Some(&call_context))?;
    vm.set_zk_trace_enabled(false);
    run_vm_with_host(&mut vm, &mut host)?;
    let ivm_gas_used = gas_limit.saturating_sub(vm.remaining_gas());
    let transport_capabilities = host.transport_caps_snapshot().copied();
    let negotiated_capabilities = host.negotiated_caps_snapshot().copied();
    let mut queued =
        host.drain_queued_instructions_with_contract_runtime_context(runtime_context.clone());
    let (durable_state_overlay, durable_state_authorizations) =
        host.drain_durable_state_overlay_with_authorizations();
    let completed_axt = host.drain_completed_axt_states();
    if state_ro.zk().halo2.enabled && vm.zk_mode_enabled() {
        let trace = vm.register_trace();
        if !trace.is_empty() {
            let job = crate::pipeline::zk_lane::ZkTask {
                tx_hash: Some(iroha_crypto::Hash::prehashed(*tx.hash().as_ref())),
                code_hash: vm.code_hash(),
                program: summary.prepared_contract().shared_artifact(),
                header: None,
                trace,
                constraints: vm.constraints().to_vec(),
                mem_log: vm.memory_log().to_vec(),
                reg_log: vm.register_log().to_vec(),
                step_log: vm.step_log().to_vec(),
                transport_capabilities,
                negotiated_capabilities,
            };
            let _ = crate::pipeline::zk_lane::try_submit(job);
        }
    }
    if let Some(artifact) = artifact_to_register {
        append_verified_contract_metadata_registration_to_queued(
            state_ro,
            tx,
            &summary,
            artifact,
            &mut queued,
            runtime_context.as_ref(),
            &authorization,
        )?;
    }
    let mut overlay = tx_overlay_from_host_queued(
        state_ro,
        queued,
        ivm_gas_used,
        completed_axt,
        durable_state_overlay,
        durable_state_authorizations,
    )
    .with_entrypoint_authorization(Some(authorization));
    overlay.lifecycle_completion = lifecycle;
    Ok(overlay)
}

/// Build an overlay for a transaction using a pre-captured accounts snapshot.
/// Build an overlay for a signed transaction, using a provided snapshot of accounts.
///
/// # Errors
/// Returns an error if the IVM header fails policy checks or running the VM fails.
pub fn build_overlay_for_transaction_with_accounts(
    tx: &SignedTransaction,
    accounts: &[AccountId],
) -> Result<TxOverlay, OverlayBuildError> {
    match tx.instructions() {
        Executable::Instructions(batch) => {
            let instrs: Vec<InstructionBox> = batch.iter().cloned().collect();
            Ok(TxOverlay::from_instructions(instrs))
        }
        Executable::Batch(_) => Err(OverlayBuildError::ContractCall(
            "Executable::Batch requires live state and cannot be flattened into an overlay"
                .to_owned(),
        )),
        Executable::ContractCall(_) => Err(OverlayBuildError::ContractCall(
            "Executable::ContractCall requires a full state view for overlay building".to_owned(),
        )),
        Executable::Ivm(bytecode) => {
            let parsed = ivm::ProgramMetadata::parse(bytecode.as_ref())
                .map_err(|_| OverlayBuildError::IvmHeaderParse)?;
            let meta = parsed.metadata;
            validate_header_policy(&meta).map_err(OverlayBuildError::HeaderPolicy)?;
            let wants_zk = meta.mode & ivm::ivm_mode::ZK != 0;
            if wants_zk {
                return Err(OverlayBuildError::HeaderPolicy(
                    IvmAdmissionError::UnsupportedFeatureBits(ivm::ivm_mode::ZK),
                ));
            }
            let pipeline = default_pipeline_config();
            enforce_pre_execution_policy(pipeline.ivm_max_cycles_upper_bound, &meta)?;
            let tx_gas_limit = require_tx_gas_limit(tx)?;
            reject_raw_contract_without_state(bytecode.as_ref())?;
            crate::smartcontracts::ivm::validate_generic_execution_metadata(tx.metadata())
                .map_err(|error| OverlayBuildError::ContractCall(error.to_string()))?;
            let mut vm = ivm::IVM::new(tx_gas_limit);
            let contract_call_context = parse_raw_contract_call_execution_context(
                tx.metadata(),
                bytecode.as_ref(),
                tx_gas_limit,
            )?;
            let mut host = if let Some(context) = contract_call_context.as_ref() {
                crate::smartcontracts::ivm::host::CoreHost::with_accounts_and_argument_record(
                    tx.authority().clone(),
                    Arc::new(accounts.to_vec()),
                    context.argument_record.clone(),
                )
            } else {
                crate::smartcontracts::ivm::host::CoreHost::with_accounts(
                    tx.authority().clone(),
                    Arc::new(accounts.to_vec()),
                )
            };
            host.set_state_free_generic_execution();
            apply_streaming_metadata(&mut host, StreamingOverlayMetadata::default());
            vm.set_host(host);
            vm.load_program(bytecode.as_ref())
                .map_err(OverlayBuildError::IvmLoad)?;
            reject_state_free_axt_syscalls(bytecode.as_ref())?;
            vm.set_gas_limit(tx_gas_limit);
            apply_contract_call_execution_context(&mut vm, contract_call_context.as_ref())?;
            run_vm(&mut vm)?;
            let ivm_gas_used = tx_gas_limit.saturating_sub(vm.remaining_gas());
            let (mut queued, durable_state_overlay) = if let Some(h) = vm.host_mut_any()
                && let Some(host) = h.downcast_mut::<crate::smartcontracts::ivm::host::CoreHost>()
            {
                (
                    host.drain_instructions(),
                    host.drain_durable_state_overlay(),
                )
            } else {
                (Vec::new(), BTreeMap::new())
            };
            append_verified_contract_metadata_registration_without_state(
                tx,
                bytecode.as_ref(),
                &mut queued,
            )?;
            Ok(TxOverlay::from_ivm_execution(
                queued,
                ivm_gas_used,
                durable_state_overlay,
            ))
        }
        Executable::IvmProved(_) => Err(OverlayBuildError::ZkProof(
            "Executable::IvmProved requires a full state view for proof verification".to_owned(),
        )),
    }
}

/// Build an overlay and optionally capture dynamic state access in the same VM run.
///
/// # Errors
/// Returns an error if the IVM header fails policy checks or running the VM fails.
#[allow(clippy::too_many_lines)]
pub(crate) fn build_prepared_overlay_for_transaction_with_accounts_zk<R>(
    tx: &SignedTransaction,
    accounts: Arc<Vec<AccountId>>,
    state_ro: &R,
    zk_enabled: bool,
    header: &BlockHeader,
    streaming_meta: StreamingOverlayMetadata,
    ivm_cache: &mut IvmCache,
    capture_access_log: bool,
    reused_argument_record: Option<ivm::PreparedArgumentRecord>,
) -> Result<PreparedTxOverlay, OverlayBuildError>
where
    R: StateReadOnly + QueryStateSource,
{
    let plan = match tx.instructions() {
        Executable::Instructions(batch) => {
            let instrs: Vec<InstructionBox> = batch.iter().cloned().collect();
            return Ok(PreparedTxOverlay::new(
                TxOverlay::from_instructions(instrs),
                None,
                VmAccessFence::None,
                false,
            ));
        }
        Executable::Batch(_) => {
            return Err(OverlayBuildError::ContractCall(
                "Executable::Batch must execute through the live scheduler barrier".to_owned(),
            ));
        }
        Executable::ContractCall(call) => {
            #[cfg(feature = "telemetry")]
            let program_prepare_start = Instant::now();
            let identity = code::fetch_bound_contract_identity(state_ro, &call.contract_address)
                .ok_or_else(|| {
                    OverlayBuildError::ContractCall(format!(
                        "contract instance `{}` not found in WSV",
                        call.contract_address
                    ))
                })?;
            crate::executor::ensure_contract_invocation_code_hash(call, identity.code_hash)
                .map_err(|error| OverlayBuildError::ContractCall(error.to_string()))?;
            let code_hash = identity.code_hash;
            let manifest = state_ro
                .world()
                .contract_manifests()
                .get(&code_hash)
                .ok_or_else(|| {
                    OverlayBuildError::ContractCall(format!(
                        "contract instance `{}` has no manifest",
                        call.contract_address
                    ))
                })?;
            let code_bytes = state_ro
                .world()
                .contract_code()
                .get(&code_hash)
                .ok_or_else(|| {
                    OverlayBuildError::ContractCall(format!(
                        "contract instance `{}` has no bytecode",
                        call.contract_address
                    ))
                })?;
            let summary = ivm_cache
                .summarize_program_with_hash(code_hash, code_bytes.as_ref())
                .map_err(map_program_summary_error)?;
            let meta = summary.metadata.clone();
            validate_header_policy(&meta).map_err(OverlayBuildError::HeaderPolicy)?;
            let wants_zk = meta.mode & ivm::ivm_mode::ZK != 0;
            if wants_zk && !zk_enabled {
                return Err(OverlayBuildError::HeaderPolicy(
                    IvmAdmissionError::UnsupportedFeatureBits(ivm::ivm_mode::ZK),
                ));
            }
            enforce_pre_execution_policy(state_ro.pipeline().ivm_max_cycles_upper_bound, &meta)?;
            validate_bound_contract_manifest(manifest, &summary)?;
            let tx_gas_limit = require_tx_gas_limit(tx)?;
            let amx_analysis = cached_amx_analysis(ivm_cache, &summary, code_bytes.as_ref())?;
            let lifecycle_transition = crate::executor::validate_prepared_contract_lifecycle_call(
                state_ro.world(),
                &call.contract_address,
                summary.code_hash,
                summary.prepared_contract(),
                &call.entrypoint,
            )
            .map_err(|error| OverlayBuildError::ContractCall(error.to_string()))?;
            let entrypoint_authorization = crate::executor::authorize_prepared_contract_selector(
                state_ro.world(),
                tx.authority(),
                summary.prepared_contract(),
                &call.entrypoint,
                &identity,
            )
            .map_err(|error| OverlayBuildError::ContractCall(error.to_string()))?;
            let contract_call_context = parse_prepared_contract_invocation_execution_context(
                call,
                summary.prepared_contract(),
                tx_gas_limit,
                reused_argument_record.as_ref(),
            )?;
            let vm = summary
                .checkout_runtime(tx_gas_limit, smart_contract_heap_limit(state_ro))
                .map_err(OverlayBuildError::IvmLoad)?;
            #[cfg(feature = "telemetry")]
            observe_overlay_stage_ms(state_ro, "overlay_program_prepare", program_prepare_start);
            let contract_subject =
                code::fetch_bound_contract_subject(state_ro, &call.contract_address).ok_or_else(
                    || {
                        OverlayBuildError::ContractCall(format!(
                            "contract instance `{}` has no valid subject binding",
                            call.contract_address
                        ))
                    },
                )?;
            let runtime_context = crate::executor::ContractRuntimeExecutionContext {
                contract_subject,
                contract_address: call.contract_address.clone(),
                contract_alias: identity.contract_alias.clone(),
                entrypoint: contract_call_context
                    .entrypoint
                    .clone()
                    .expect("contract invocation parser must set entrypoint"),
            };
            ContractOverlayPlan {
                summary,
                vm,
                gas_limit: tx_gas_limit,
                call_context: contract_call_context,
                runtime_context,
                authorization: entrypoint_authorization,
                amx_analysis,
                lifecycle: lifecycle_transition.map(|pending| OverlayLifecycleCompletion {
                    contract_address: call.contract_address.clone(),
                    pending,
                }),
                artifact_to_register: None,
                snapshot_bound_contracts: false,
            }
        }
        Executable::Ivm(bytecode) => {
            #[cfg(feature = "telemetry")]
            let program_prepare_start = Instant::now();
            let admitted = ivm_cache
                .summarize_executable(bytecode.as_ref())
                .map_err(map_program_summary_error)?;
            let summary = match admitted {
                ExecutableProgramSummary::Contract(summary) => summary,
                ExecutableProgramSummary::Generic(summary) => {
                    let execution = execute_generic_program_overlay(
                        tx,
                        state_ro,
                        &summary,
                        ivm_cache,
                        Arc::clone(&accounts),
                        streaming_meta,
                        zk_enabled,
                        None,
                        capture_access_log,
                    )?;
                    return Ok(PreparedTxOverlay::new(
                        execution.overlay,
                        execution.access_log,
                        execution.access_fence,
                        execution.force_live_rebuild,
                    ));
                }
            };
            let meta = summary.metadata.clone();
            validate_header_policy(&meta).map_err(OverlayBuildError::HeaderPolicy)?;
            let wants_zk = meta.mode & ivm::ivm_mode::ZK != 0;
            if wants_zk && !zk_enabled {
                return Err(OverlayBuildError::HeaderPolicy(
                    IvmAdmissionError::UnsupportedFeatureBits(ivm::ivm_mode::ZK),
                ));
            }
            enforce_pre_execution_policy(state_ro.pipeline().ivm_max_cycles_upper_bound, &meta)?;
            validate_contract_binding(state_ro, tx, &summary)?;
            let tx_gas_limit = require_tx_gas_limit(tx)?;
            let amx_analysis = cached_amx_analysis(ivm_cache, &summary, bytecode.as_ref())?;
            let selector = crate::executor::requested_contract_entrypoint(tx.metadata())
                .map_err(|error| OverlayBuildError::ContractCall(error.to_string()))?
                .ok_or_else(|| {
                    OverlayBuildError::ContractCall(
                        "self-describing raw-IVM contract dispatch requires explicit contract_entrypoint metadata"
                            .to_owned(),
                    )
                })?;
            let identity = crate::executor::require_raw_contract_runtime_identity(
                state_ro.world(),
                summary.code_hash,
                tx.metadata(),
            )
            .map_err(|error| OverlayBuildError::ContractCall(error.to_string()))?;
            let entrypoint_authorization =
                crate::executor::authorize_prepared_raw_contract_selector(
                    state_ro.world(),
                    tx.authority(),
                    summary.prepared_contract(),
                    &selector,
                    &identity,
                )
                .map_err(|error| OverlayBuildError::ContractCall(error.to_string()))?;
            let contract_call_context = parse_prepared_contract_call_execution_context(
                tx.metadata(),
                summary.prepared_contract(),
                tx_gas_limit,
                reused_argument_record.as_ref(),
            )?
            .ok_or_else(|| {
                OverlayBuildError::ContractCall(
                    "raw-IVM contract dispatch did not materialize its selected entrypoint"
                        .to_owned(),
                )
            })?;
            let contract_subject =
                code::fetch_bound_contract_subject(state_ro, &identity.contract_address)
                    .ok_or_else(|| {
                        OverlayBuildError::ContractCall(format!(
                            "contract instance `{}` has no valid subject binding",
                            identity.contract_address
                        ))
                    })?;
            let runtime_context = crate::executor::ContractRuntimeExecutionContext {
                contract_subject,
                contract_address: identity.contract_address.clone(),
                contract_alias: identity.contract_alias.clone(),
                entrypoint: selector,
            };
            let vm = summary
                .checkout_runtime(tx_gas_limit, smart_contract_heap_limit(state_ro))
                .map_err(OverlayBuildError::IvmLoad)?;
            #[cfg(feature = "telemetry")]
            observe_overlay_stage_ms(state_ro, "overlay_program_prepare", program_prepare_start);
            ContractOverlayPlan {
                summary,
                vm,
                gas_limit: tx_gas_limit,
                call_context: contract_call_context,
                runtime_context,
                authorization: entrypoint_authorization,
                amx_analysis,
                lifecycle: None,
                artifact_to_register: Some(bytecode.as_ref()),
                snapshot_bound_contracts: true,
            }
        }
        Executable::IvmProved(proved) => {
            let summary = ivm_cache
                .summarize_program(proved.bytecode.as_ref())
                .map_err(map_program_summary_error)?;
            let meta = summary.metadata.clone();
            validate_header_policy(&meta).map_err(OverlayBuildError::HeaderPolicy)?;
            enforce_pre_execution_policy(state_ro.pipeline().ivm_max_cycles_upper_bound, &meta)?;
            validate_contract_binding(state_ro, tx, &summary)?;
            let selector = crate::executor::requested_contract_entrypoint(tx.metadata())
                .map_err(|error| OverlayBuildError::ContractCall(error.to_string()))?
                .ok_or_else(|| {
                    OverlayBuildError::ContractCall(
                        "self-describing proved raw-IVM contract dispatch requires explicit contract_entrypoint metadata"
                            .to_owned(),
                    )
                })?;
            let identity = crate::executor::require_raw_contract_runtime_identity(
                state_ro.world(),
                summary.code_hash,
                tx.metadata(),
            )
            .map_err(|error| OverlayBuildError::ContractCall(error.to_string()))?;
            let entrypoint_authorization =
                crate::executor::authorize_prepared_raw_contract_selector(
                    state_ro.world(),
                    tx.authority(),
                    summary.prepared_contract(),
                    &selector,
                    &identity,
                )
                .map_err(|error| OverlayBuildError::ContractCall(error.to_string()))?;

            let amx_analysis = cached_amx_analysis(ivm_cache, &summary, proved.bytecode.as_ref())?;
            let access_fence = VmAccessFence::from_program_analysis(&amx_analysis);
            let force_live_rebuild = VmAccessFence::requires_live_rebuild(&amx_analysis);

            enforce_manifest_is_pre_registered(state_ro, tx, summary.code_hash)?;
            let replay = verify_ivm_proved_execution(state_ro, tx, proved, &summary)?;
            let execution_binding =
                sccp_ivm_proved_execution_binding(state_ro, tx, proved, replay.gas_used)?;
            let access_log = replay.access_log.clone();
            return Ok(PreparedTxOverlay::new(
                tx_overlay_from_ivm_proved_replay(state_ro, replay)
                    .with_sccp_ivm_proved_execution_binding(execution_binding)
                    .with_entrypoint_authorization(Some(entrypoint_authorization)),
                access_log,
                access_fence,
                force_live_rebuild,
            )
            .with_prepared_contract(summary.prepared_contract()));
        }
    };

    let ContractOverlayPlan {
        summary,
        mut vm,
        gas_limit,
        call_context,
        runtime_context,
        authorization,
        amx_analysis,
        lifecycle,
        artifact_to_register,
        snapshot_bound_contracts,
    } = plan;
    let access_fence = VmAccessFence::from_program_analysis(&amx_analysis);
    let force_live_rebuild = VmAccessFence::requires_live_rebuild(&amx_analysis);
    let runtime_context = Some(runtime_context);
    let mut host: crate::smartcontracts::ivm::host::CoreHostImpl<
        crate::smartcontracts::ivm::host::QueryStateSlot<_>,
    > = crate::smartcontracts::ivm::host::CoreHostImpl::<
        crate::smartcontracts::ivm::host::QueryStateSlot<_>,
    >::with_accounts_and_argument_record(
        tx.authority().clone(),
        accounts,
        call_context.argument_record.clone(),
    );
    host.set_output_limits_from_parameters(state_ro.world().parameters().smart_contract());
    host.set_prepared_contract_cache(summary.prepared_contract_cache());
    host.set_amx_analysis(amx_analysis);
    #[cfg(feature = "telemetry")]
    let host_hydrate_start = Instant::now();
    host.set_amx_limits(
        crate::smartcontracts::ivm::host::CoreHost::amx_limits_from_config(state_ro.pipeline()),
    );
    host.hydrate_axt_state(state_ro)?;
    host.set_public_inputs_from_parameters(state_ro.world().parameters());
    host.set_vrf_epoch_seeds_from_world(state_ro.world());
    host.set_query_state(state_ro);
    host.set_contract_runtime_context(runtime_context.clone());
    host.set_contract_entrypoint_authorization(Some(authorization.clone()));
    if snapshot_bound_contracts {
        host.set_bound_contract_records_by_subject_snapshot(
            code::snapshot_bound_contract_records_by_subject(state_ro),
        );
    }
    apply_streaming_metadata(&mut host, streaming_meta);
    #[cfg(feature = "telemetry")]
    host.set_telemetry(state_ro.metrics().clone());
    host.set_crypto_config(state_ro.crypto());
    host.set_zk_config(state_ro.zk());
    host.set_chain_id(state_ro.chain_id());
    host.set_zk_snapshots_from_world(state_ro.world(), state_ro.zk())
        .map_err(OverlayBuildError::IvmRun)?;
    if capture_access_log {
        host = host.with_access_logging();
    }
    begin_overlay_access_log(&mut host, capture_access_log)?;
    if let Some(completion) = lifecycle.as_ref() {
        host.set_contract_lifecycle_transition(&completion.contract_address, completion.pending);
    }
    vm.set_gas_limit(gas_limit);
    apply_contract_call_execution_context(&mut vm, Some(&call_context))?;
    vm.set_zk_trace_enabled(false);
    #[cfg(feature = "telemetry")]
    observe_overlay_stage_ms(state_ro, "overlay_host_hydrate", host_hydrate_start);
    #[cfg(feature = "telemetry")]
    let vm_run_start = Instant::now();
    run_vm_with_host(&mut vm, &mut host)?;
    #[cfg(feature = "telemetry")]
    observe_overlay_stage_ms(state_ro, "overlay_vm_run", vm_run_start);
    let ivm_gas_used = gas_limit.saturating_sub(vm.remaining_gas());
    let access_log = finish_overlay_access_log(&mut host, capture_access_log)?;
    let transport_capabilities = host.transport_caps_snapshot().copied();
    let negotiated_capabilities = host.negotiated_caps_snapshot().copied();
    let mut queued =
        host.drain_queued_instructions_with_contract_runtime_context(runtime_context.clone());
    let (durable_state_overlay, durable_state_authorizations) =
        host.drain_durable_state_overlay_with_authorizations();
    let completed_axt = host.drain_completed_axt_states();
    if state_ro.zk().halo2.enabled && vm.zk_mode_enabled() {
        let trace = vm.register_trace();
        if !trace.is_empty() {
            let job = crate::pipeline::zk_lane::ZkTask {
                tx_hash: Some(iroha_crypto::Hash::prehashed(*tx.hash().as_ref())),
                code_hash: vm.code_hash(),
                program: summary.prepared_contract().shared_artifact(),
                header: Some(*header),
                trace,
                constraints: vm.constraints().to_vec(),
                mem_log: vm.memory_log().to_vec(),
                reg_log: vm.register_log().to_vec(),
                step_log: vm.step_log().to_vec(),
                transport_capabilities,
                negotiated_capabilities,
            };
            let _ = crate::pipeline::zk_lane::try_submit(job);
        }
    }
    if let Some(artifact) = artifact_to_register {
        append_verified_contract_metadata_registration_to_queued(
            state_ro,
            tx,
            &summary,
            artifact,
            &mut queued,
            runtime_context.as_ref(),
            &authorization,
        )?;
    }
    let mut overlay = tx_overlay_from_host_queued(
        state_ro,
        queued,
        ivm_gas_used,
        completed_axt,
        durable_state_overlay,
        durable_state_authorizations,
    )
    .with_entrypoint_authorization(Some(authorization));
    overlay.lifecycle_completion = lifecycle;
    Ok(
        PreparedTxOverlay::new(overlay, access_log, access_fence, force_live_rebuild)
            .with_prepared_argument_record(call_context.argument_record.clone())
            .with_prepared_contract(summary.prepared_contract()),
    )
}

/// Build an overlay for a transaction under quarantine limits.
///
/// Applies per-transaction execution caps when running IVM bytecode to collect queued ISIs:
/// - `max_cycles_cap`: if non-zero, caps VM cycles to `min(header.max_cycles, max_cycles_cap, upper_bound_cap)`.
/// - `upper_bound_cap`: mandatory pipeline-wide upper bound on cycles.
///
/// Host wall-clock time is intentionally not an admission input: peers with different hardware
/// must accept or reject the same execution. Operators may still observe elapsed execution time
/// through telemetry, while consensus resource enforcement remains cycle- and gas-bounded.
///
/// # Errors
/// Returns an error if the IVM header fails policy checks or running the VM fails.
#[allow(clippy::too_many_lines)]
pub(crate) fn build_overlay_for_transaction_quarantine(
    tx: &SignedTransaction,
    accounts: Arc<Vec<AccountId>>,
    state_ro: &(impl StateReadOnly + QueryStateSource),
    max_cycles_cap: u64,
    upper_bound_cap: NonZeroU64,
    streaming_meta: StreamingOverlayMetadata,
    ivm_cache: &mut IvmCache,
    reused_argument_record: Option<ivm::PreparedArgumentRecord>,
) -> Result<PreparedTxOverlay, OverlayBuildError> {
    let (plan, effective_cycles) = match tx.instructions() {
        Executable::Instructions(batch) => {
            // Built-in instruction batches do not use VM; return overlay directly.
            let instrs: Vec<InstructionBox> = batch.iter().cloned().collect();
            return Ok(PreparedTxOverlay::new(
                TxOverlay::from_instructions(instrs),
                None,
                VmAccessFence::Global,
                true,
            ));
        }
        Executable::Batch(_) => {
            return Err(OverlayBuildError::ContractCall(
                "Executable::Batch is not supported in quarantine overlay building".to_owned(),
            ));
        }
        Executable::ContractCall(call) => {
            let identity = code::fetch_bound_contract_identity(state_ro, &call.contract_address)
                .ok_or_else(|| {
                    OverlayBuildError::ContractCall(format!(
                        "contract instance `{}` not found in WSV",
                        call.contract_address
                    ))
                })?;
            crate::executor::ensure_contract_invocation_code_hash(call, identity.code_hash)
                .map_err(|error| OverlayBuildError::ContractCall(error.to_string()))?;
            let code_hash = identity.code_hash;
            let manifest = state_ro
                .world()
                .contract_manifests()
                .get(&code_hash)
                .ok_or_else(|| {
                    OverlayBuildError::ContractCall(format!(
                        "contract instance `{}` has no manifest",
                        call.contract_address
                    ))
                })?;
            let code_bytes = state_ro
                .world()
                .contract_code()
                .get(&code_hash)
                .ok_or_else(|| {
                    OverlayBuildError::ContractCall(format!(
                        "contract instance `{}` has no bytecode",
                        call.contract_address
                    ))
                })?;
            let summary = ivm_cache
                .summarize_program_with_hash(code_hash, code_bytes.as_ref())
                .map_err(map_program_summary_error)?;
            let meta = summary.metadata.clone();
            validate_header_policy(&meta).map_err(OverlayBuildError::HeaderPolicy)?;
            if meta.mode & ivm::ivm_mode::ZK != 0 {
                return Err(OverlayBuildError::HeaderPolicy(
                    IvmAdmissionError::UnsupportedFeatureBits(ivm::ivm_mode::ZK),
                ));
            }
            enforce_pre_execution_policy(state_ro.pipeline().ivm_max_cycles_upper_bound, &meta)?;
            let tx_gas_limit = require_tx_gas_limit(tx)?;
            validate_bound_contract_manifest(manifest, &summary)?;
            let mut eff = meta.max_cycles.min(upper_bound_cap.get());
            if max_cycles_cap > 0 {
                eff = eff.min(max_cycles_cap);
            }
            let amx_analysis = cached_amx_analysis(ivm_cache, &summary, code_bytes.as_ref())?;
            let lifecycle_transition = crate::executor::validate_prepared_contract_lifecycle_call(
                state_ro.world(),
                &call.contract_address,
                summary.code_hash,
                summary.prepared_contract(),
                &call.entrypoint,
            )
            .map_err(|error| OverlayBuildError::ContractCall(error.to_string()))?;
            let entrypoint_authorization = crate::executor::authorize_prepared_contract_selector(
                state_ro.world(),
                tx.authority(),
                summary.prepared_contract(),
                &call.entrypoint,
                &identity,
            )
            .map_err(|error| OverlayBuildError::ContractCall(error.to_string()))?;
            let contract_call_context = parse_prepared_contract_invocation_execution_context(
                call,
                summary.prepared_contract(),
                tx_gas_limit,
                reused_argument_record.as_ref(),
            )?;
            let vm = summary
                .checkout_runtime(tx_gas_limit, smart_contract_heap_limit(state_ro))
                .map_err(OverlayBuildError::IvmLoad)?;
            let contract_subject =
                code::fetch_bound_contract_subject(state_ro, &call.contract_address).ok_or_else(
                    || {
                        OverlayBuildError::ContractCall(format!(
                            "contract instance `{}` has no valid subject binding",
                            call.contract_address
                        ))
                    },
                )?;
            let runtime_context = crate::executor::ContractRuntimeExecutionContext {
                contract_subject,
                contract_address: call.contract_address.clone(),
                contract_alias: identity.contract_alias.clone(),
                entrypoint: contract_call_context
                    .entrypoint
                    .clone()
                    .expect("contract invocation parser must set entrypoint"),
            };
            (
                ContractOverlayPlan {
                    summary,
                    vm,
                    gas_limit: tx_gas_limit,
                    call_context: contract_call_context,
                    runtime_context,
                    authorization: entrypoint_authorization,
                    amx_analysis,
                    lifecycle: lifecycle_transition.map(|pending| OverlayLifecycleCompletion {
                        contract_address: call.contract_address.clone(),
                        pending,
                    }),
                    artifact_to_register: None,
                    snapshot_bound_contracts: false,
                },
                eff,
            )
        }
        Executable::Ivm(bytecode) => {
            let admitted = ivm_cache
                .summarize_executable(bytecode.as_ref())
                .map_err(map_program_summary_error)?;
            let summary = match admitted {
                ExecutableProgramSummary::Contract(summary) => summary,
                ExecutableProgramSummary::Generic(summary) => {
                    let mut eff = summary.metadata.max_cycles.min(upper_bound_cap.get());
                    if max_cycles_cap > 0 {
                        eff = eff.min(max_cycles_cap);
                    }
                    let execution = execute_generic_program_overlay(
                        tx,
                        state_ro,
                        &summary,
                        ivm_cache,
                        Arc::clone(&accounts),
                        streaming_meta,
                        false,
                        Some(eff),
                        false,
                    )?;
                    return Ok(PreparedTxOverlay::new(
                        execution.overlay,
                        None,
                        VmAccessFence::Global,
                        true,
                    ));
                }
            };
            let meta = summary.metadata.clone();
            validate_header_policy(&meta).map_err(OverlayBuildError::HeaderPolicy)?;
            if meta.mode & ivm::ivm_mode::ZK != 0 {
                return Err(OverlayBuildError::HeaderPolicy(
                    IvmAdmissionError::UnsupportedFeatureBits(ivm::ivm_mode::ZK),
                ));
            }
            enforce_pre_execution_policy(state_ro.pipeline().ivm_max_cycles_upper_bound, &meta)?;
            validate_contract_binding(state_ro, tx, &summary)?;
            let tx_gas_limit = require_tx_gas_limit(tx)?;
            let mut eff = meta.max_cycles.min(upper_bound_cap.get());
            if max_cycles_cap > 0 {
                eff = eff.min(max_cycles_cap);
            }
            let amx_analysis = cached_amx_analysis(ivm_cache, &summary, bytecode.as_ref())?;
            let selector = crate::executor::requested_contract_entrypoint(tx.metadata())
                .map_err(|error| OverlayBuildError::ContractCall(error.to_string()))?
                .ok_or_else(|| {
                    OverlayBuildError::ContractCall(
                        "self-describing raw-IVM contract dispatch requires explicit contract_entrypoint metadata"
                            .to_owned(),
                    )
                })?;
            let identity = crate::executor::require_raw_contract_runtime_identity(
                state_ro.world(),
                summary.code_hash,
                tx.metadata(),
            )
            .map_err(|error| OverlayBuildError::ContractCall(error.to_string()))?;
            let entrypoint_authorization =
                crate::executor::authorize_prepared_raw_contract_selector(
                    state_ro.world(),
                    tx.authority(),
                    summary.prepared_contract(),
                    &selector,
                    &identity,
                )
                .map_err(|error| OverlayBuildError::ContractCall(error.to_string()))?;
            let contract_call_context = parse_prepared_contract_call_execution_context(
                tx.metadata(),
                summary.prepared_contract(),
                tx_gas_limit,
                reused_argument_record.as_ref(),
            )?
            .ok_or_else(|| {
                OverlayBuildError::ContractCall(
                    "raw-IVM contract dispatch did not materialize its selected entrypoint"
                        .to_owned(),
                )
            })?;
            let contract_subject =
                code::fetch_bound_contract_subject(state_ro, &identity.contract_address)
                    .ok_or_else(|| {
                        OverlayBuildError::ContractCall(format!(
                            "contract instance `{}` has no valid subject binding",
                            identity.contract_address
                        ))
                    })?;
            let runtime_context = crate::executor::ContractRuntimeExecutionContext {
                contract_subject,
                contract_address: identity.contract_address.clone(),
                contract_alias: identity.contract_alias.clone(),
                entrypoint: selector,
            };
            let vm = summary
                .checkout_runtime(tx_gas_limit, smart_contract_heap_limit(state_ro))
                .map_err(OverlayBuildError::IvmLoad)?;
            (
                ContractOverlayPlan {
                    summary,
                    vm,
                    gas_limit: tx_gas_limit,
                    call_context: contract_call_context,
                    runtime_context,
                    authorization: entrypoint_authorization,
                    amx_analysis,
                    lifecycle: None,
                    artifact_to_register: None,
                    snapshot_bound_contracts: true,
                },
                eff,
            )
        }
        Executable::IvmProved(_) => {
            return Err(OverlayBuildError::ZkProof(
                "Executable::IvmProved is not supported in quarantine overlay building".to_owned(),
            ));
        }
    };

    let ContractOverlayPlan {
        summary,
        mut vm,
        gas_limit,
        call_context,
        runtime_context,
        authorization,
        amx_analysis,
        lifecycle,
        artifact_to_register: _,
        snapshot_bound_contracts,
    } = plan;
    let runtime_context = Some(runtime_context);
    let mut host: crate::smartcontracts::ivm::host::CoreHostImpl<
        crate::smartcontracts::ivm::host::QueryStateSlot<_>,
    > = crate::smartcontracts::ivm::host::CoreHostImpl::<
        crate::smartcontracts::ivm::host::QueryStateSlot<_>,
    >::with_accounts_and_argument_record(
        tx.authority().clone(),
        accounts,
        call_context.argument_record.clone(),
    );
    host.set_output_limits_from_parameters(state_ro.world().parameters().smart_contract());
    host.set_prepared_contract_cache(summary.prepared_contract_cache());
    host.set_amx_analysis(amx_analysis);
    host.set_amx_limits(
        crate::smartcontracts::ivm::host::CoreHost::amx_limits_from_config(state_ro.pipeline()),
    );
    host.hydrate_axt_state(state_ro)?;
    host.set_public_inputs_from_parameters(state_ro.world().parameters());
    host.set_vrf_epoch_seeds_from_world(state_ro.world());
    host.set_query_state(state_ro);
    host.set_contract_runtime_context(runtime_context.clone());
    host.set_contract_entrypoint_authorization(Some(authorization.clone()));
    if let Some(completion) = lifecycle.as_ref() {
        host.set_contract_lifecycle_transition(&completion.contract_address, completion.pending);
    }
    if snapshot_bound_contracts {
        host.set_bound_contract_records_by_subject_snapshot(
            code::snapshot_bound_contract_records_by_subject(state_ro),
        );
    }
    apply_streaming_metadata(&mut host, streaming_meta);
    #[cfg(feature = "telemetry")]
    host.set_telemetry(state_ro.metrics().clone());
    host.set_crypto_config(state_ro.crypto());
    host.set_zk_config(state_ro.zk());
    host.set_chain_id(state_ro.chain_id());
    host.set_zk_snapshots_from_world(state_ro.world(), state_ro.zk())
        .map_err(OverlayBuildError::IvmRun)?;
    vm.set_max_cycles(effective_cycles);
    vm.set_gas_limit(gas_limit);
    apply_contract_call_execution_context(&mut vm, Some(&call_context))?;
    run_vm_with_host(&mut vm, &mut host)?;
    let ivm_gas_used = gas_limit.saturating_sub(vm.remaining_gas());
    let queued =
        host.drain_queued_instructions_with_contract_runtime_context(runtime_context.clone());
    let (durable_state_overlay, durable_state_authorizations) =
        host.drain_durable_state_overlay_with_authorizations();
    let completed_axt = host.drain_completed_axt_states();
    let mut overlay = tx_overlay_from_host_queued(
        state_ro,
        queued,
        ivm_gas_used,
        completed_axt,
        durable_state_overlay,
        durable_state_authorizations,
    )
    .with_entrypoint_authorization(Some(authorization));
    overlay.lifecycle_completion = lifecycle;
    Ok(
        PreparedTxOverlay::new(overlay, None, VmAccessFence::Global, true)
            .with_prepared_argument_record(call_context.argument_record.clone())
            .with_prepared_contract(summary.prepared_contract()),
    )
}

#[cfg(test)]
mod tests_overlay_manifest {
    use iroha_data_model::prelude::*;
    use iroha_primitives::json::Json;
    use iroha_test_samples::gen_account_in;
    use nonzero_ext::nonzero;

    use super::*;
    use crate::state::State;

    fn build_wonderland_account(authority: &AccountId) -> iroha_data_model::account::Account {
        iroha_data_model::account::Account::new(authority.clone()).build(authority)
    }

    fn analysis_with_syscalls(numbers: &[u32]) -> ivm::analysis::ProgramAnalysis {
        ivm::analysis::ProgramAnalysis {
            metadata: ivm::ProgramMetadata::default(),
            instruction_count: numbers.len(),
            registers: ivm::analysis::RegisterUsage::default(),
            memory: ivm::analysis::MemoryAccesses::default(),
            syscalls: numbers
                .iter()
                .copied()
                .map(|number| ivm::analysis::SyscallUsage { number, count: 1 })
                .collect(),
        }
    }

    #[test]
    fn vm_access_fence_fails_closed_by_reachable_syscall_class() {
        assert_eq!(
            VmAccessFence::from_program_analysis(&analysis_with_syscalls(&[])),
            VmAccessFence::None
        );
        assert_eq!(
            VmAccessFence::from_program_analysis(&analysis_with_syscalls(&[
                ivm::syscalls::SYSCALL_STATE_GET,
                ivm::syscalls::SYSCALL_STATE_SET,
            ])),
            VmAccessFence::State
        );
        assert!(!VmAccessFence::requires_live_rebuild(
            &analysis_with_syscalls(&[ivm::syscalls::SYSCALL_STATE_GET])
        ));
        assert!(VmAccessFence::requires_live_rebuild(
            &analysis_with_syscalls(&[ivm::syscalls::SYSCALL_CORE_QUERY_GET])
        ));
        assert!(VmAccessFence::requires_live_rebuild(
            &analysis_with_syscalls(&[ivm::syscalls::SYSCALL_TRANSFER_ASSET_SCOPED])
        ));
        assert!(VmAccessFence::requires_live_rebuild(
            &analysis_with_syscalls(&[ivm::syscalls::SYSCALL_CALL_CONTRACT])
        ));
        for syscall in [
            ivm::syscalls::SYSCALL_CORE_QUERY_GET,
            ivm::syscalls::SYSCALL_CORE_QUERY_PAGE,
            ivm::syscalls::SYSCALL_TRANSFER_ASSET_SCOPED,
            ivm::syscalls::SYSCALL_CALL_CONTRACT,
            0x00ff_fffe,
        ] {
            assert_eq!(
                VmAccessFence::from_program_analysis(&analysis_with_syscalls(&[syscall])),
                VmAccessFence::Global,
                "syscall 0x{syscall:06x} must serialize globally"
            );
        }
    }

    #[test]
    fn overlay_error_retryability_excludes_state_invariant_failures() {
        assert!(
            OverlayBuildError::ContractCall("binding not found yet".to_owned())
                .may_change_with_live_state()
        );
        assert!(
            OverlayBuildError::IvmRun(ivm::VMError::PermissionDenied).may_change_with_live_state()
        );
        assert!(!OverlayBuildError::IvmHeaderParse.may_change_with_live_state());
        assert!(
            !OverlayBuildError::GasLimit("missing gas limit".to_owned())
                .may_change_with_live_state()
        );
        assert!(
            !OverlayBuildError::IvmLoad(ivm::VMError::InvalidMetadata).may_change_with_live_state()
        );
        assert!(
            !OverlayBuildError::StateRequiredSyscall(ivm::syscalls::SYSCALL_AXT_BEGIN)
                .may_change_with_live_state()
        );
        assert!(
            !OverlayBuildError::InvalidAxtPolicySnapshot(
                iroha_data_model::nexus::AxtPolicySnapshotValidationError::VersionMismatch {
                    expected: 0,
                    actual: 1,
                },
            )
            .may_change_with_live_state()
        );
        assert!(
            OverlayBuildError::IvmProvedReplay("state-dependent replay".to_owned())
                .may_change_with_live_state()
        );
        assert!(
            !OverlayBuildError::ZkProof("cryptographic failure".to_owned())
                .may_change_with_live_state()
        );
    }

    fn malformed_sccp_record_instruction() -> InstructionBox {
        crate::bridge::test_record_sccp_message(vec![0xFF]).into()
    }

    fn assert_sccp_proof_gate(error: ValidationFail) {
        assert!(
            matches!(
                &error,
                ValidationFail::InstructionFailed(
                    iroha_data_model::isi::error::InstructionExecutionError::InvariantViolation(
                        message,
                    ),
                ) if message.contains("structured verified IVM execution binding")
            ),
            "unexpected SCCP proof-authority error: {error:?}"
        );
    }

    #[test]
    fn plain_overlay_rejects_sccp_recording_without_verified_proof() {
        let (authority, _) = gen_account_in("wonderland");
        let state = State::new_for_testing(
            crate::state::World::default(),
            crate::kura::Kura::blank_kura_for_testing(),
            crate::query::store::LiveQueryStore::start_test(),
        );
        let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0));
        let mut state_tx = block.transaction();
        let overlay = TxOverlay::from_instructions(vec![malformed_sccp_record_instruction()]);

        let error = overlay
            .apply(&mut state_tx, &authority)
            .expect_err("plain overlays must not record SCCP messages");
        assert_sccp_proof_gate(error);
        assert!(state_tx.sccp_ivm_proved_execution_binding.is_none());
    }

    #[test]
    fn proved_overlay_scopes_and_restores_sccp_recording_authority() {
        let (authority, _) = gen_account_in("wonderland");
        let state = State::new_for_testing(
            crate::state::World::default(),
            crate::kura::Kura::blank_kura_for_testing(),
            crate::query::store::LiveQueryStore::start_test(),
        );
        let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0));
        let mut state_tx = block.transaction();
        state_tx.current_lane_id = Some(LaneId::SINGLE);
        state_tx.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
        state_tx.world.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
        let mut proved = TxOverlay::from_instructions(vec![malformed_sccp_record_instruction()]);
        proved.source = TxOverlaySource::IvmProved;
        proved.sccp_ivm_proved_execution_binding =
            Some(crate::state::SccpIvmProvedExecutionBindingV1 {
                contract_artifact_sha256: [0xb1; 32],
                vk_ref: VerifyingKeyId::new("stark/fri/v1", "ivm-execution-v1"),
                vk_version: 1,
                vk_commitment: [0xb2; 32],
                gas_limit: 50_000_000,
                gas_used: 1,
            });

        let proved_error = proved
            .apply(&mut state_tx, &authority)
            .expect_err("proved SCCP record should pass the proof gate and reach lane admission");
        assert!(
            matches!(
                &proved_error,
                ValidationFail::InstructionFailed(
                    iroha_data_model::isi::error::InstructionExecutionError::InvalidParameter(
                        iroha_data_model::isi::error::InvalidParameterError::SmartContract(message),
                    ),
                ) if message.contains("SCCP payload bytes could not be decoded")
            ),
            "proved overlay did not receive scoped SCCP proof authority: {proved_error:?}"
        );
        assert!(
            state_tx.sccp_ivm_proved_execution_binding.is_none(),
            "failed proved overlay must restore SCCP proof authority"
        );

        let plain = TxOverlay::from_instructions(vec![malformed_sccp_record_instruction()]);
        let plain_error = plain
            .apply(&mut state_tx, &authority)
            .expect_err("a later plain overlay must not inherit SCCP proof authority");
        assert_sccp_proof_gate(plain_error);
    }

    #[test]
    fn durable_state_read_snapshot_detects_value_and_descendant_changes() {
        fn state_with_entries(entries: &[(&str, &[u8])]) -> State {
            let mut world = crate::state::World::new();
            for (path, value) in entries {
                world.smart_contract_state_mut_for_testing().insert(
                    path.parse().expect("valid durable-state path"),
                    value.to_vec(),
                );
            }
            State::new_for_testing(
                world,
                crate::kura::Kura::blank_kura_for_testing(),
                crate::query::store::LiveQueryStore::start_test(),
            )
        }

        let (authority, keypair) = iroha_test_samples::gen_account_in("wonderland");
        let transaction = TransactionBuilder::new(
            ChainId::from("snapshot-test"),
            authority,
            test_fee_payment(),
        )
        .with_executable(Executable::Ivm(IvmBytecode::from_compiled(Vec::new())))
        .sign(keypair.private_key());
        let mut access_log = ivm::host::AccessLog::default();
        access_log.read_keys.insert("counter".to_owned());
        access_log
            .durable_read_paths
            .extend(["counter".to_owned(), "sc/nested/counter".to_owned()]);
        access_log.durable_read_paths_complete = true;

        let initial = state_with_entries(&[
            ("counter", b"one"),
            ("counter-lexical-interloper", b"same"),
            ("sc/nested/counter", b"nested-one"),
            ("unrelated", b"stable"),
        ]);
        let snapshot =
            DurableStateReadSnapshot::capture(&transaction, Some(&access_log), &initial.view())
                .expect("non-empty VM read log creates a snapshot");
        assert!(snapshot.is_current(&initial.view()));

        let unrelated = state_with_entries(&[
            ("counter", b"one"),
            ("counter-lexical-interloper", b"same"),
            ("sc/nested/counter", b"nested-one"),
            ("unrelated", b"changed"),
        ]);
        assert!(snapshot.is_current(&unrelated.view()));

        let changed_value = state_with_entries(&[("counter", b"two")]);
        assert!(!snapshot.is_current(&changed_value.view()));

        let changed_concrete_scope = state_with_entries(&[
            ("counter", b"one"),
            ("counter-lexical-interloper", b"same"),
            ("sc/nested/counter", b"nested-two"),
        ]);
        assert!(!snapshot.is_current(&changed_concrete_scope.view()));

        let changed_descendant = state_with_entries(&[
            ("counter", b"one"),
            ("counter-lexical-interloper", b"same"),
            ("counter/child", b"new"),
            ("sc/nested/counter", b"nested-one"),
        ]);
        assert!(!snapshot.is_current(&changed_descendant.view()));
    }

    #[test]
    fn durable_state_read_snapshot_fails_closed_for_invalid_host_key() {
        let (authority, keypair) = iroha_test_samples::gen_account_in("wonderland");
        let transaction = TransactionBuilder::new(
            ChainId::from("snapshot-invalid"),
            authority,
            test_fee_payment(),
        )
        .with_executable(Executable::Ivm(IvmBytecode::from_compiled(Vec::new())))
        .sign(keypair.private_key());
        let mut access_log = ivm::host::AccessLog::default();
        access_log
            .read_keys
            .insert("invalid state key with spaces".to_owned());

        let initial = {
            let mut world = crate::state::World::new();
            world
                .smart_contract_state_mut_for_testing()
                .insert("unrelated".parse().unwrap(), b"one".to_vec());
            State::new_for_testing(
                world,
                crate::kura::Kura::blank_kura_for_testing(),
                crate::query::store::LiveQueryStore::start_test(),
            )
        };
        let snapshot =
            DurableStateReadSnapshot::capture(&transaction, Some(&access_log), &initial.view())
                .expect("invalid VM read key still creates a fail-closed snapshot");

        let changed = {
            let mut world = crate::state::World::new();
            world
                .smart_contract_state_mut_for_testing()
                .insert("unrelated".parse().unwrap(), b"two".to_vec());
            State::new_for_testing(
                world,
                crate::kura::Kura::blank_kura_for_testing(),
                crate::query::store::LiveQueryStore::start_test(),
            )
        };
        assert!(
            !snapshot.is_current(&changed.view()),
            "an unrepresentable access key must conservatively observe the whole state map"
        );
    }

    #[test]
    fn durable_state_read_snapshot_fails_closed_for_partial_concrete_paths() {
        let (authority, keypair) = iroha_test_samples::gen_account_in("wonderland");
        let transaction = TransactionBuilder::new(
            ChainId::from("snapshot-partial"),
            authority,
            test_fee_payment(),
        )
        .with_executable(Executable::Ivm(IvmBytecode::from_compiled(Vec::new())))
        .sign(keypair.private_key());
        let mut access_log = ivm::host::AccessLog::default();
        access_log
            .read_keys
            .extend(["alpha".to_owned(), "nested".to_owned()]);
        access_log.durable_read_paths.insert("alpha".to_owned());

        let make_state = |unrelated: &[u8]| {
            let mut world = crate::state::World::new();
            world
                .smart_contract_state_mut_for_testing()
                .insert("alpha".parse().unwrap(), b"stable".to_vec());
            world
                .smart_contract_state_mut_for_testing()
                .insert("unrelated".parse().unwrap(), unrelated.to_vec());
            State::new_for_testing(
                world,
                crate::kura::Kura::blank_kura_for_testing(),
                crate::query::store::LiveQueryStore::start_test(),
            )
        };
        let initial = make_state(b"one");
        let empty_incomplete_snapshot = DurableStateReadSnapshot::capture(
            &transaction,
            Some(&ivm::host::AccessLog::default()),
            &initial.view(),
        )
        .expect("an unattested empty log creates a fail-closed snapshot");
        assert!(
            !empty_incomplete_snapshot.is_current(&make_state(b"two").view()),
            "an empty custom-host log must not claim that no durable reads occurred"
        );

        let snapshot =
            DurableStateReadSnapshot::capture(&transaction, Some(&access_log), &initial.view())
                .expect("partial concrete log creates a fail-closed snapshot");
        assert!(snapshot.is_current(&initial.view()));
        assert!(
            !snapshot.is_current(&make_state(b"two").view()),
            "missing one logical read path must force a complete-map fingerprint"
        );
    }

    #[test]
    fn lifecycle_overlay_compare_and_consume_rejects_a_stale_second_apply_before_effects() {
        let (authority, _) = gen_account_in("wonderland");
        let domain = iroha_data_model::domain::Domain::new(
            DomainId::try_new("wonderland", "universal").expect("domain id"),
        )
        .build(&authority);
        let account = build_wonderland_account(&authority);
        let world = crate::state::World::with([domain], [account], []);
        let state = State::new_for_testing(
            world,
            crate::kura::Kura::blank_kura_for_testing(),
            crate::query::store::LiveQueryStore::start_test(),
        );
        let contract_address = ContractAddress::derive(
            iroha_data_model::account::address::chain_discriminant(),
            &authority,
            71,
            DataSpaceId::UNIVERSAL,
        )
        .expect("contract address");
        let code_hash = Hash::new(b"lifecycle-overlay-code");
        let pending = code::PendingContractLifecycle::Hajimari {
            transition_id: Hash::new(b"lifecycle-overlay-transition"),
            code_hash,
        };
        let marker = code::contract_lifecycle_state_key(&contract_address);
        let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
        let mut block = state.block(header);
        {
            let mut seed = block.transaction();
            seed.world
                .contract_instances
                .insert(contract_address.clone(), code_hash);
            code::set_pending_contract_lifecycle(&mut seed, &contract_address, Some(pending));
            seed.apply();
        }

        let mut first_writes = BTreeMap::new();
        first_writes.insert(marker.clone(), None);
        let authorization = ContractEntrypointAuthorizationSnapshot::new(
            authority.clone(),
            "hajimari".to_owned(),
            None,
            &code::BoundContractIdentity {
                contract_address: contract_address.clone(),
                contract_alias: None,
                contract_alias_binding: None,
                code_hash,
            },
        );
        let mut first = TxOverlay::from_ivm_execution(Vec::new(), 0, first_writes)
            .with_entrypoint_authorization(Some(authorization.clone()))
            .with_lifecycle_completion(&contract_address, Some(pending));
        first
            .durable_state_authorizations
            .insert(marker.clone(), Some(authorization.clone()));
        {
            let mut transaction = block.transaction();
            first
                .apply(&mut transaction, &authority)
                .expect("first lifecycle completion consumes the exact marker");
            transaction.apply();
        }
        assert!(block.world.smart_contract_state.get(&marker).is_none());

        let forbidden_effect: StatePath = "must-not-apply".parse().expect("state key");
        let mut stale_writes = BTreeMap::new();
        stale_writes.insert(marker.clone(), None);
        stale_writes.insert(forbidden_effect.clone(), Some(vec![0xA5]));
        let mut stale = TxOverlay::from_ivm_execution(Vec::new(), 0, stale_writes)
            .with_entrypoint_authorization(Some(authorization.clone()))
            .with_lifecycle_completion(&contract_address, Some(pending));
        stale
            .durable_state_authorizations
            .insert(marker, Some(authorization.clone()));
        stale
            .durable_state_authorizations
            .insert(forbidden_effect.clone(), Some(authorization));
        let mut transaction = block.transaction();
        let error = stale
            .apply(&mut transaction, &authority)
            .expect_err("a consumed lifecycle marker cannot be replayed");
        assert!(matches!(error, ValidationFail::NotPermitted(_)));
        assert!(
            transaction
                .world
                .smart_contract_state
                .get(&forbidden_effect)
                .is_none(),
            "live lifecycle validation must run before every prepared effect"
        );
    }

    #[test]
    fn deployed_hajimari_call_builds_and_atomically_consumes_its_pending_transition() {
        use iroha_data_model::{
            permission::{Permission, Permissions},
            transaction::executable::ContractInvocation,
        };

        let (authority, keypair) = gen_account_in("wonderland");
        let domain = iroha_data_model::domain::Domain::new(
            DomainId::try_new("wonderland", "universal").expect("domain id"),
        )
        .build(&authority);
        let account = build_wonderland_account(&authority);
        let contract_address = ContractAddress::derive(
            iroha_data_model::account::address::chain_discriminant(),
            &authority,
            72,
            DataSpaceId::UNIVERSAL,
        )
        .expect("contract address");
        let metadata = ivm::ProgramMetadata {
            version_major: 1,
            version_minor: 1,
            mode: 0,
            vector_length: 0,
            max_cycles: 1,
            abi_version: 1,
        };
        let interface = ivm::EmbeddedContractInterfaceV1 {
            seiyaku_name: "HajimariGuard".to_owned(),
            compiler_fingerprint: "iroha-core-lifecycle-overlay-test".to_owned(),
            abi_hash: ivm::syscalls::compute_abi_hash(ivm::SyscallPolicy::AbiV1),
            features_bitmap: 0,
            access_set_hints: None,
            kotoba: Vec::new(),
            entrypoints: vec![ivm::EmbeddedEntrypointDescriptor {
                name: "hajimari".to_owned(),
                kind: iroha_data_model::smart_contract::manifest::EntryPointKind::Hajimari,
                params: Vec::new(),
                argument_schema: None,
                return_type: None,
                return_schema: None,
                permission: None,
                read_keys: Vec::new(),
                write_keys: Vec::new(),
                access_hints_complete: Some(true),
                access_hints_skipped: Vec::new(),
                triggers: Vec::new(),
                entry_pc: 0,
            }],
            error_codes: Vec::new(),
            states: Vec::new(),
        };
        let mut artifact = metadata.encode();
        artifact.extend_from_slice(&interface.encode_section());
        artifact.extend_from_slice(&ivm::encoding::wide::encode_halt().to_le_bytes());
        let verified = ivm::verify_contract_artifact(&artifact).expect("valid hajimari artifact");
        let code_hash = verified.code_hash;
        let manifest = verified.manifest;

        let mut world = crate::state::World::with([domain], [account], []);
        world.contract_code.insert(code_hash, artifact);
        world.contract_manifests.insert(code_hash, manifest);
        world
            .contract_instances
            .insert(contract_address.clone(), code_hash);
        let mut permissions = Permissions::new();
        assert!(permissions.insert(Permission::from(
            iroha_executor_data_model::permission::smart_contract::CanInvokeContractEntrypoint {
                contract: contract_address.clone(),
                entrypoint: "hajimari".to_owned(),
            },
        )));
        world
            .account_permissions_mut_for_testing()
            .insert(authority.clone(), permissions);
        let state = State::new_with_chain(
            world,
            crate::kura::Kura::blank_kura_for_testing(),
            crate::query::store::LiveQueryStore::start_test(),
            ChainId::from("hajimari-overlay"),
        );
        let pending = code::PendingContractLifecycle::Hajimari {
            transition_id: Hash::new(b"hajimari-overlay-transition"),
            code_hash,
        };
        let marker = code::contract_lifecycle_state_key(&contract_address);
        {
            let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0));
            let mut transaction = block.transaction();
            code::set_pending_contract_lifecycle(
                &mut transaction,
                &contract_address,
                Some(pending),
            );
            transaction.apply();
            block.commit().expect("commit pending hajimari transition");
        }

        let tx_metadata = Metadata::default();
        let transaction = TransactionBuilder::new(
            ChainId::from("hajimari-overlay"),
            authority.clone(),
            test_fee_payment(),
        )
        .with_metadata(tx_metadata)
        .with_executable(Executable::ContractCall(ContractInvocation {
            contract_address: contract_address.clone(),
            expected_code_hash: code_hash,
            entrypoint: "hajimari".to_owned(),
            arguments: None,
        }))
        .sign(keypair.private_key());

        let overlay = build_overlay_for_transaction(&transaction, &state.view())
            .expect("the exact pending hajimari call must prepare");
        assert_eq!(
            overlay
                .lifecycle_completion
                .as_ref()
                .map(|completion| completion.pending),
            Some(pending)
        );
        assert_eq!(overlay.durable_state_overlay.get(&marker), Some(&None));

        let mut block = state.block(BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0));
        let mut state_transaction = block.transaction();
        overlay
            .apply(&mut state_transaction, &authority)
            .expect("live hajimari transition remains valid at apply");
        state_transaction.apply();
        block.commit().expect("commit hajimari call");

        let view = state.view();
        assert!(view.world().smart_contract_state().get(&marker).is_none());
        assert!(
            code::validate_contract_lifecycle_call(
                view.world(),
                &contract_address,
                code_hash,
                iroha_data_model::smart_contract::manifest::EntryPointKind::Hajimari,
            )
            .is_err(),
            "hajimari/始まり must be single-use"
        );
    }

    fn minimal_contract_artifact_bytes(abi_version: u8, permission: Option<&str>) -> Vec<u8> {
        let meta = ivm::ProgramMetadata {
            version_major: 1,
            version_minor: 1,
            mode: 0,
            vector_length: 0,
            max_cycles: 1,
            abi_version,
        };
        let interface = ivm::EmbeddedContractInterfaceV1 {
            seiyaku_name: "TestContract".to_owned(),
            compiler_fingerprint: "iroha-core-overlay-test".to_owned(),
            abi_hash: ivm::syscalls::compute_abi_hash(ivm::SyscallPolicy::AbiV1),
            features_bitmap: 0,
            access_set_hints: None,
            kotoba: Vec::new(),
            entrypoints: vec![ivm::EmbeddedEntrypointDescriptor {
                name: "main".to_owned(),
                kind: iroha_data_model::smart_contract::manifest::EntryPointKind::Kotoage,
                params: Vec::new(),
                argument_schema: None,
                return_type: None,
                return_schema: None,
                permission: permission.map(str::to_owned),
                read_keys: Vec::new(),
                write_keys: Vec::new(),
                access_hints_complete: None,
                access_hints_skipped: Vec::new(),
                triggers: Vec::new(),
                entry_pc: 0,
            }],
            error_codes: Vec::new(),
            states: Vec::new(),
        };
        let mut artifact = meta.encode();
        artifact.extend_from_slice(&interface.encode_section());
        artifact.extend_from_slice(&ivm::encoding::wide::encode_halt().to_le_bytes());
        artifact
    }

    fn minimal_contract_artifact_with_permission(
        abi_version: u8,
        permission: Option<&str>,
    ) -> (Vec<u8>, ContractManifest) {
        let artifact = minimal_contract_artifact_bytes(abi_version, permission);
        let verified =
            ivm::verify_contract_artifact(&artifact).expect("valid overlay test artifact");
        (artifact, verified.manifest)
    }

    fn minimal_contract_artifact(abi_version: u8) -> (Vec<u8>, ContractManifest) {
        minimal_contract_artifact_with_permission(abi_version, Some("CanInvoke"))
    }

    struct ParameterizedArtifactFixture {
        bytes: Vec<u8>,
        verified: ivm::VerifiedContractArtifact,
        prepared: ivm::PreparedContract,
        arguments: iroha_data_model::transaction::executable::ContractArgumentRecord,
    }

    fn parameterized_artifact_fixture(
        source: &str,
        entrypoint: &str,
    ) -> ParameterizedArtifactFixture {
        let bytes = ivm::KotodamaCompiler::new()
            .compile_source(source)
            .expect("compile parameterized contract fixture");
        let verified =
            ivm::verify_contract_artifact(&bytes).expect("verify parameterized contract fixture");
        let prepared = ivm::prepare_contract(Arc::from(bytes.clone()))
            .expect("prepare parameterized contract fixture");
        let schema = prepared
            .entrypoint_descriptor(entrypoint)
            .and_then(|descriptor| descriptor.argument_schema.as_ref())
            .expect("parameterized entrypoint schema");
        let arguments = ivm::encode_argument_record_from_json(
            schema,
            &Json::from(norito::json!({ "value": "7" })),
        )
        .expect("encode canonical parameterized arguments");
        let arguments =
            iroha_data_model::transaction::executable::ContractArgumentRecord::try_new(arguments)
                .expect("bounded parameterized argument record");
        ParameterizedArtifactFixture {
            bytes,
            verified,
            prepared,
            arguments,
        }
    }

    #[test]
    fn warm_pre_execution_policy_does_not_rewalk_opcodes() {
        let artifact = minimal_contract_artifact_bytes(1, Some("CanInvoke"));
        let code_hash = ivm::contract_code_hash(&artifact);
        let mut cache = IvmCache::with_capacity(2);
        cache
            .summarize_program_with_hash(code_hash, &artifact)
            .expect("cold artifact preparation");
        let cold_stats = cache.stats();

        // A trusted content-addressed hit needs no artifact bytes. The
        // pre-execution gate consumes only authenticated prepared metadata, so
        // it cannot add a second opcode walk to this warm dispatch.
        let summary = cache
            .summarize_program_with_hash(code_hash, &[])
            .expect("warm summary lookup without artifact bytes");
        enforce_pre_execution_policy(nonzero!(1_u64), &summary.metadata)
            .expect("prepared metadata remains within the live cycle ceiling");

        let warm_stats = cache.stats();
        assert_eq!(warm_stats.metadata_hits, cold_stats.metadata_hits + 1);
        assert_eq!(warm_stats.artifact_hashes, cold_stats.artifact_hashes);
        assert_eq!(warm_stats.preparations, cold_stats.preparations);
    }

    fn minimal_generic_program() -> Vec<u8> {
        let mut program = ivm::ProgramMetadata {
            max_cycles: 100,
            ..ivm::ProgramMetadata::default()
        }
        .encode();
        program.extend_from_slice(&ivm::encoding::wide::encode_halt().to_le_bytes());
        program
    }

    fn minimal_generic_program_with_syscall(syscall: u32) -> Vec<u8> {
        let mut program = ivm::ProgramMetadata {
            max_cycles: 100,
            ..ivm::ProgramMetadata::default()
        }
        .encode();
        program.extend_from_slice(
            &ivm::encoding::wide::encode_sys(
                ivm::instruction::wide::system::SCALL,
                u8::try_from(syscall).expect("test syscall fits in the V1 encoding"),
            )
            .to_le_bytes(),
        );
        program.extend_from_slice(&ivm::encoding::wide::encode_halt().to_le_bytes());
        program
    }

    fn state_free_generic_transaction(
        authority: AccountId,
        keypair: &iroha_crypto::KeyPair,
        program: Vec<u8>,
        metadata: Metadata,
    ) -> SignedTransaction {
        TransactionBuilder::new(
            ChainId::from("state-free-generic-overlay"),
            authority,
            test_fee_payment(),
        )
        .with_metadata(metadata)
        .with_executable(Executable::Ivm(IvmBytecode::from_compiled(program)))
        .sign(keypair.private_key())
    }

    #[test]
    fn state_free_generic_overlay_enforces_contract_only_syscall_profile() {
        let (authority, keypair) = gen_account_in("wonderland");

        for syscall in [
            ivm::syscalls::SYSCALL_STATE_GET,
            ivm::syscalls::SYSCALL_STATE_SET,
            ivm::syscalls::SYSCALL_CALL_CONTRACT,
        ] {
            let metadata = Metadata::default();
            let transaction = state_free_generic_transaction(
                authority.clone(),
                &keypair,
                minimal_generic_program_with_syscall(syscall),
                metadata,
            );

            let error = build_overlay_for_transaction_with_accounts(&transaction, &[])
                .expect_err("state-free execution must apply the generic syscall profile");
            assert_eq!(
                error,
                OverlayBuildError::IvmLoad(ivm::VMError::GenericSyscallNotAllowed { syscall })
            );
        }
    }

    #[test]
    fn state_free_generic_overlay_rejects_every_axt_syscall_before_execution() {
        let (authority, keypair) = gen_account_in("wonderland");

        for syscall in [
            ivm::syscalls::SYSCALL_AXT_BEGIN,
            ivm::syscalls::SYSCALL_AXT_TOUCH,
            ivm::syscalls::SYSCALL_AXT_COMMIT,
            ivm::syscalls::SYSCALL_VERIFY_DS_PROOF,
            ivm::syscalls::SYSCALL_USE_ASSET_HANDLE,
        ] {
            let program = minimal_generic_program_with_syscall(syscall);
            assert!(
                matches!(
                    IvmCache::new().summarize_executable(&program),
                    Ok(ExecutableProgramSummary::Generic(_))
                ),
                "live-state generic ABI V1 admission must retain AXT syscall 0x{syscall:02x}"
            );
            let transaction = state_free_generic_transaction(
                authority.clone(),
                &keypair,
                program,
                Metadata::default(),
            );

            let error = build_overlay_for_transaction_with_accounts(&transaction, &[])
                .expect_err("state-free execution must reject the complete AXT surface");
            assert_eq!(error, OverlayBuildError::StateRequiredSyscall(syscall));
        }
    }

    #[test]
    fn state_free_generic_overlay_rejects_reserved_contract_metadata_before_execution() {
        let (authority, keypair) = gen_account_in("wonderland");
        for reserved_key in [
            "contract_entrypoint",
            "contract_payload",
            "contract_address",
        ] {
            let mut metadata = Metadata::default();
            metadata.insert(
                reserved_key.parse().expect("reserved metadata key"),
                Json::new("malformed-or-forged"),
            );
            let transaction = state_free_generic_transaction(
                authority.clone(),
                &keypair,
                minimal_generic_program(),
                metadata,
            );

            let error = build_overlay_for_transaction_with_accounts(&transaction, &[])
                .expect_err("generic execution must reject contract provenance metadata");
            assert!(
                matches!(
                    &error,
                    OverlayBuildError::ContractCall(message)
                        if message.contains("generic IVM programs cannot carry")
                            && message.contains(reserved_key)
                ),
                "unexpected rejection for `{reserved_key}`: {error:?}"
            );
        }
    }

    #[test]
    fn state_free_generic_overlay_still_accepts_stateless_programs() {
        let (authority, keypair) = gen_account_in("wonderland");
        let metadata = Metadata::default();
        let transaction = state_free_generic_transaction(
            authority,
            &keypair,
            minimal_generic_program(),
            metadata,
        );

        let overlay = build_overlay_for_transaction_with_accounts(&transaction, &[])
            .expect("stateless generic HALT must remain executable");
        assert_eq!(overlay.instruction_count(), 0);
        assert!(overlay.durable_state_overlay.is_empty());
    }

    #[test]
    fn full_state_overlay_executes_authenticated_generic_programs() {
        let (authority, keypair) = gen_account_in("wonderland");
        let domain = iroha_data_model::domain::Domain::new(
            DomainId::try_new("wonderland", "universal").expect("domain id"),
        )
        .build(&authority);
        let account = build_wonderland_account(&authority);
        let state = State::new_with_chain(
            crate::state::World::with([domain], [account], []),
            crate::kura::Kura::blank_kura_for_testing(),
            crate::query::store::LiveQueryStore::start_test(),
            ChainId::from("generic-overlay"),
        );
        let metadata = Metadata::default();
        let transaction = TransactionBuilder::new(
            ChainId::from("generic-overlay"),
            authority,
            test_fee_payment(),
        )
        .with_metadata(metadata)
        .with_executable(Executable::Ivm(IvmBytecode::from_compiled(
            minimal_generic_program(),
        )))
        .sign(keypair.private_key());

        let overlay = build_overlay_for_transaction(&transaction, &state.view())
            .expect("generic HALT overlay");
        assert_eq!(overlay.instruction_count(), 0);
        assert!(overlay.ivm_gas_used().is_some());
    }

    #[test]
    fn generic_overlay_rejects_contract_dispatch_metadata() {
        let (authority, keypair) = gen_account_in("wonderland");
        let domain = iroha_data_model::domain::Domain::new(
            DomainId::try_new("wonderland", "universal").expect("domain id"),
        )
        .build(&authority);
        let account = build_wonderland_account(&authority);
        let state = State::new_with_chain(
            crate::state::World::with([domain], [account], []),
            crate::kura::Kura::blank_kura_for_testing(),
            crate::query::store::LiveQueryStore::start_test(),
            ChainId::from("generic-overlay-metadata"),
        );
        let mut metadata = Metadata::default();
        metadata.insert(
            "contract_entrypoint".parse().expect("metadata key"),
            Json::new("main"),
        );
        let transaction = TransactionBuilder::new(
            ChainId::from("generic-overlay-metadata"),
            authority,
            test_fee_payment(),
        )
        .with_metadata(metadata)
        .with_executable(Executable::Ivm(IvmBytecode::from_compiled(
            minimal_generic_program(),
        )))
        .sign(keypair.private_key());

        let error = build_overlay_for_transaction(&transaction, &state.view())
            .expect_err("generic program must not impersonate a contract dispatch");
        assert!(matches!(
            error,
            OverlayBuildError::ContractCall(message)
                if message.contains("generic IVM programs cannot carry")
        ));
    }

    #[test]
    fn self_describing_raw_contract_requires_explicit_entrypoint_in_every_parser() {
        let (artifact, _) = minimal_contract_artifact_with_permission(1, Some("CanInvoke"));
        let metadata = Metadata::default();
        let bytecode_err =
            parse_raw_contract_call_execution_context(&metadata, &artifact, TEST_GAS_LIMIT)
                .expect_err("raw self-describing artifact must not fall through to pc zero");
        assert!(
            matches!(
                &bytecode_err,
                OverlayBuildError::ContractCall(message)
                    if message.contains("require explicit contract_entrypoint")
            ),
            "unexpected bytecode parser error: {bytecode_err:?}"
        );

        let mut cache = IvmCache::new();
        let summary = cache
            .summarize_program(&artifact)
            .expect("prepare self-describing artifact");
        let prepared_err = parse_prepared_contract_call_execution_context(
            &metadata,
            summary.prepared_contract(),
            TEST_GAS_LIMIT,
            None,
        )
        .expect_err("prepared self-describing artifact must not fall through to pc zero");
        assert!(
            matches!(
                &prepared_err,
                OverlayBuildError::ContractCall(message)
                    if message.contains("require explicit contract_entrypoint")
            ),
            "unexpected prepared parser error: {prepared_err:?}"
        );
    }

    #[test]
    fn selective_rebuild_reuses_the_prepared_argument_plan_without_redecoding() {
        let ParameterizedArtifactFixture {
            prepared,
            arguments,
            ..
        } = parameterized_artifact_fixture(
            r#"
seiyaku RebuildArguments {
  kotoage fn inspect(int value) -> int authorize("CanInspectRebuildArguments") {
    return value;
  }
}
"#,
            "inspect",
        );
        let (authority, _) = gen_account_in("wonderland");
        let contract_address = ContractAddress::derive(
            iroha_data_model::account::address::chain_discriminant(),
            &authority,
            91,
            DataSpaceId::UNIVERSAL,
        )
        .expect("derive rebuild contract address");
        let invocation = ContractInvocation {
            contract_address,
            expected_code_hash: Hash::new(b"rebuild-contract-code"),
            entrypoint: "inspect".to_owned(),
            arguments: Some(arguments),
        };

        ivm::reset_argument_record_decode_count();
        let first = parse_prepared_contract_invocation_execution_context(
            &invocation,
            &prepared,
            TEST_GAS_LIMIT,
            None,
        )
        .expect("prepare the initial argument plan");
        assert_eq!(ivm::argument_record_decode_count(), 1);
        let reused = first
            .argument_record
            .as_ref()
            .expect("prepared argument record");

        let rebuilt = {
            let alternate_flags =
                norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
            let _ambient = norito::core::DecodeFlagsGuard::enter(alternate_flags);
            parse_prepared_contract_invocation_execution_context(
                &invocation,
                &prepared,
                TEST_GAS_LIMIT,
                Some(reused),
            )
            .expect("reuse the argument plan for a selective rebuild")
        };
        assert_eq!(
            ivm::argument_record_decode_count(),
            1,
            "the access-prepass/live-state rebuild boundary must not decode the signed payload twice"
        );
        assert_eq!(
            rebuilt
                .argument_record
                .as_ref()
                .expect("rebuilt argument record")
                .canonical_bytes(),
            reused.canonical_bytes()
        );
    }

    #[test]
    fn raw_rebuild_does_not_reuse_a_plan_for_different_signed_arguments() {
        let artifact = ivm::KotodamaCompiler::new()
            .compile_source(
                r#"
seiyaku RawRebuildArguments {
  kotoage fn inspect(int value) authorize("CanInspectRawRebuild") {
    let _value = value;
  }
}
"#,
            )
            .expect("compile raw rebuild binding fixture");
        let prepared = ivm::prepare_contract(Arc::from(artifact))
            .expect("prepare raw rebuild binding fixture");
        let mut metadata = Metadata::default();
        metadata.insert(
            "contract_entrypoint".parse().expect("metadata key"),
            Json::new("inspect"),
        );
        metadata.insert(
            "contract_payload".parse().expect("metadata key"),
            Json::from(norito::json!({ "value": "7" })),
        );

        ivm::reset_argument_record_decode_count();
        let first = parse_prepared_contract_call_execution_context(
            &metadata,
            &prepared,
            TEST_GAS_LIMIT,
            None,
        )
        .expect("prepare the first raw argument plan")
        .expect("raw entrypoint context");
        let first = first
            .argument_record
            .expect("first raw prepared argument record");
        assert_eq!(ivm::argument_record_decode_count(), 1);

        let exact = {
            let alternate_flags =
                norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
            let _ambient = norito::core::DecodeFlagsGuard::enter(alternate_flags);
            parse_prepared_contract_call_execution_context(
                &metadata,
                &prepared,
                TEST_GAS_LIMIT,
                Some(&first),
            )
            .expect("reuse exact raw arguments under an ambient Norito layout")
            .expect("exact raw entrypoint context")
            .argument_record
            .expect("exact raw prepared argument record")
        };
        assert_eq!(
            ivm::argument_record_decode_count(),
            1,
            "an ambient Norito layout must not force the exact raw plan to be decoded again"
        );
        assert_eq!(exact.canonical_bytes(), first.canonical_bytes());
        assert_eq!(exact.schema_bytes(), first.schema_bytes());

        metadata.insert(
            "contract_payload".parse().expect("metadata key"),
            Json::from(norito::json!({ "value": "8" })),
        );
        let changed = parse_prepared_contract_call_execution_context(
            &metadata,
            &prepared,
            TEST_GAS_LIMIT,
            Some(&first),
        )
        .expect("prepare changed signed raw arguments")
        .expect("changed raw entrypoint context")
        .argument_record
        .expect("changed raw prepared argument record");
        assert_eq!(
            ivm::argument_record_decode_count(),
            2,
            "a retained plan must never authenticate different signed argument bytes"
        );
        assert_ne!(changed.canonical_bytes(), first.canonical_bytes());
        assert_eq!(changed.schema_bytes(), first.schema_bytes());
    }

    fn parameterized_quarantine_fixture() -> (State, SignedTransaction, SignedTransaction) {
        let ParameterizedArtifactFixture {
            bytes: program,
            verified,
            arguments: bounded_arguments,
            ..
        } = parameterized_artifact_fixture(
            r#"
seiyaku QuarantineArguments {
  kotoage fn inspect(int value) authorize("CanInspectQuarantine") {
    let _value = value;
  }
}
"#,
            "inspect",
        );

        let (authority, keypair) = gen_account_in("wonderland");
        let domain = iroha_data_model::domain::Domain::new(
            DomainId::try_new("wonderland", "universal").expect("domain id"),
        )
        .build(&authority);
        let account = build_wonderland_account(&authority);
        let contract_address = ContractAddress::derive(
            iroha_data_model::account::address::chain_discriminant(),
            &authority,
            95,
            DataSpaceId::UNIVERSAL,
        )
        .expect("derive quarantine contract address");
        let mut world = crate::state::World::with([domain], [account], []);
        world
            .contract_code
            .insert(verified.code_hash, program.clone());
        world
            .contract_manifests
            .insert(verified.code_hash, verified.manifest);
        world
            .contract_instances
            .insert(contract_address.clone(), verified.code_hash);
        let mut permissions = iroha_data_model::permission::Permissions::new();
        assert!(
            permissions.insert(iroha_data_model::permission::Permission::new(
                "CanInspectQuarantine".to_owned(),
                Json::new(()),
            ))
        );
        world
            .account_permissions_mut_for_testing()
            .insert(authority.clone(), permissions);
        let chain_id = ChainId::from("parameterized-quarantine-overlay");
        let state = State::new_with_chain(
            world,
            crate::kura::Kura::blank_kura_for_testing(),
            crate::query::store::LiveQueryStore::start_test(),
            chain_id.clone(),
        );

        let contract_call_metadata = Metadata::default();
        let contract_call =
            TransactionBuilder::new(chain_id.clone(), authority.clone(), test_fee_payment())
                .with_metadata(contract_call_metadata)
                .with_executable(Executable::ContractCall(ContractInvocation {
                    contract_address: contract_address.clone(),
                    expected_code_hash: verified.code_hash,
                    entrypoint: "inspect".to_owned(),
                    arguments: Some(bounded_arguments),
                }))
                .sign(keypair.private_key());

        let mut raw_metadata = Metadata::default();
        raw_metadata.insert(
            "contract_entrypoint".parse().expect("metadata key"),
            Json::new("inspect"),
        );
        raw_metadata.insert(
            "contract_payload".parse().expect("metadata key"),
            Json::from(norito::json!({ "value": "7" })),
        );
        raw_metadata.insert(
            "contract_address".parse().expect("metadata key"),
            Json::new(contract_address.to_string()),
        );
        let raw_ivm = TransactionBuilder::new(chain_id, authority, test_fee_payment())
            .with_metadata(raw_metadata)
            .with_executable(Executable::Ivm(IvmBytecode::from_compiled(program)))
            .sign(keypair.private_key());

        (state, contract_call, raw_ivm)
    }

    fn assert_quarantine_rebuild_decodes_arguments_once(
        state: &State,
        transaction: &SignedTransaction,
    ) {
        let view = state.view();
        let accounts = view.accounts_snapshot();
        let upper_bound = nonzero!(1_000_000_u64);
        let mut cache = IvmCache::new();

        ivm::reset_argument_record_decode_count();
        let prepared = build_overlay_for_transaction_quarantine(
            transaction,
            Arc::clone(&accounts),
            &view,
            0,
            upper_bound,
            StreamingOverlayMetadata::default(),
            &mut cache,
            None,
        )
        .expect("prepare quarantined parameterized invocation");
        assert_eq!(
            ivm::argument_record_decode_count(),
            1,
            "quarantine preparation must decode the canonical signed record once"
        );
        let retained = prepared
            .prepared_argument_record
            .expect("quarantine must retain its validated argument plan");

        let rebuilt = build_overlay_for_transaction_quarantine(
            transaction,
            accounts,
            &view,
            0,
            upper_bound,
            StreamingOverlayMetadata::default(),
            &mut cache,
            Some(retained.clone()),
        )
        .expect("rebuild quarantined invocation against live state");
        assert_eq!(
            ivm::argument_record_decode_count(),
            1,
            "the live-state rebuild must materialize, not decode, the retained argument plan"
        );
        let rebuilt = rebuilt
            .prepared_argument_record
            .expect("rebuilt quarantine overlay must keep its argument plan");
        assert_eq!(rebuilt.canonical_bytes(), retained.canonical_bytes());
        assert_eq!(rebuilt.schema_bytes(), retained.schema_bytes());
    }

    #[test]
    fn quarantined_contract_call_rebuild_decodes_arguments_exactly_once() {
        let (state, contract_call, _) = parameterized_quarantine_fixture();
        assert_quarantine_rebuild_decodes_arguments_once(&state, &contract_call);
    }

    #[test]
    fn quarantined_raw_ivm_rebuild_decodes_arguments_exactly_once() {
        let (state, _, raw_ivm) = parameterized_quarantine_fixture();
        assert_quarantine_rebuild_decodes_arguments_once(&state, &raw_ivm);
    }

    #[test]
    fn state_free_raw_builder_rejects_protected_entrypoint_before_argument_decode() {
        let program = ivm::KotodamaCompiler::new()
            .compile_source(
                r#"
seiyaku ProtectedStateFreeOverlay {
  kotoage fn write(int value) authorize("CanWriteStateFreeOverlay") {
    let _value = value;
  }
}
"#,
            )
            .expect("compile protected state-free overlay fixture");
        let (authority, keypair) = gen_account_in("wonderland");
        let chain_id = ChainId::from("protected-state-free-overlay");
        let mut metadata = Metadata::default();
        metadata.insert(
            "contract_entrypoint".parse().expect("metadata key"),
            Json::new("write"),
        );
        metadata.insert(
            "contract_payload".parse().expect("metadata key"),
            Json::from(norito::json!({ "value": "7" })),
        );
        let transaction = TransactionBuilder::new(chain_id, authority, test_fee_payment())
            .with_metadata(metadata)
            .with_executable(Executable::Ivm(IvmBytecode::from_compiled(program)))
            .sign(keypair.private_key());

        ivm::reset_argument_record_decode_count();
        let error = build_overlay_for_transaction_with_accounts(&transaction, &[])
            .expect_err("state-free builder must reject protected entrypoints");
        assert!(
            matches!(
                &error,
                OverlayBuildError::ContractCall(message)
                    if message.contains("requires a full state view")
            ),
            "unexpected protected state-free overlay error: {error:?}"
        );
        assert_eq!(
            ivm::argument_record_decode_count(),
            0,
            "state-free permission rejection must precede canonical record decoding"
        );
    }

    #[test]
    fn state_free_raw_builder_rejects_permissionless_entrypoint_before_argument_decode() {
        let program = ivm::KotodamaCompiler::new()
            .compile_source(
                r#"
seiyaku PermissionlessStateFreeOverlay {
  view fn write(int value) -> int {
    return value;
  }
}
"#,
            )
            .expect("compile permissionless state-free overlay fixture");
        let (authority, keypair) = gen_account_in("wonderland");
        let mut metadata = Metadata::default();
        metadata.insert(
            "contract_entrypoint".parse().expect("metadata key"),
            Json::new("write"),
        );
        metadata.insert(
            "contract_payload".parse().expect("metadata key"),
            Json::from(norito::json!({ "value": "7" })),
        );
        let transaction = TransactionBuilder::new(
            ChainId::from("permissionless-state-free-overlay"),
            authority,
            test_fee_payment(),
        )
        .with_metadata(metadata)
        .with_executable(Executable::Ivm(IvmBytecode::from_compiled(program)))
        .sign(keypair.private_key());

        ivm::reset_argument_record_decode_count();
        let error = build_overlay_for_transaction_with_accounts(&transaction, &[])
            .expect_err("state-free builder must reject every selected contract entrypoint");
        assert!(
            matches!(
                &error,
                OverlayBuildError::ContractCall(message)
                    if message.contains("full state view")
                        && message.contains("live contract binding")
            ),
            "unexpected permissionless state-free overlay error: {error:?}"
        );
        assert_eq!(
            ivm::argument_record_decode_count(),
            0,
            "state-free identity rejection must precede canonical record decoding"
        );
    }

    #[test]
    fn parameterized_contract_call_denial_precedes_argument_record_decode() {
        use iroha_data_model::transaction::executable::ContractInvocation;

        const REQUIRED_PERMISSION: &str = "CanWriteParameterizedOverlay";
        let ParameterizedArtifactFixture {
            bytes: program,
            verified,
            arguments,
            ..
        } = parameterized_artifact_fixture(
            r#"
seiyaku ProtectedParameterizedOverlay {
  kotoage fn write(int value) authorize("CanWriteParameterizedOverlay") {
    let _value = value;
  }
}
"#,
            "write",
        );

        let (authority, keypair) = gen_account_in("wonderland");
        let domain = iroha_data_model::domain::Domain::new(
            DomainId::try_new("wonderland", "universal").expect("valid domain"),
        )
        .build(&authority);
        let account = build_wonderland_account(&authority);
        let contract_address = ContractAddress::derive(
            iroha_data_model::account::address::chain_discriminant(),
            &authority,
            93,
            DataSpaceId::UNIVERSAL,
        )
        .expect("derive parameterized contract address");
        let code_hash = verified.code_hash;
        let mut world = crate::state::World::with([domain], [account], []);
        world.contract_code.insert(code_hash, program);
        world
            .contract_manifests
            .insert(code_hash, verified.manifest);
        world
            .contract_instances
            .insert(contract_address.clone(), code_hash);
        let chain_id = ChainId::from("parameterized-authorization-overlay");
        let state = State::new_with_chain(
            world,
            crate::kura::Kura::blank_kura_for_testing(),
            crate::query::store::LiveQueryStore::start_test(),
            chain_id.clone(),
        );

        let metadata = Metadata::default();
        let transaction = TransactionBuilder::new(chain_id, authority, test_fee_payment())
            .with_metadata(metadata)
            .with_executable(Executable::ContractCall(ContractInvocation {
                contract_address,
                expected_code_hash: code_hash,
                entrypoint: "write".to_owned(),
                arguments: Some(arguments),
            }))
            .sign(keypair.private_key());

        ivm::reset_argument_record_decode_count();
        let error = build_overlay_for_transaction(&transaction, &state.view())
            .expect_err("missing permission must reject the parameterized call");
        assert!(
            matches!(
                &error,
                OverlayBuildError::ContractCall(message)
                    if message.contains(REQUIRED_PERMISSION) && message.contains("write")
            ),
            "unexpected parameterized authorization error: {error:?}"
        );
        assert_eq!(
            ivm::argument_record_decode_count(),
            0,
            "ordinary ContractCall permission denial must precede canonical record decoding"
        );
    }

    #[test]
    fn protected_contract_call_is_checked_before_vm_and_again_before_overlay_apply() {
        use iroha_data_model::{
            permission::{Permission, Permissions},
            transaction::executable::ContractInvocation,
        };

        const REQUIRED_PERMISSION: &str = "CanInvokeContractEntrypoint";
        let (authority, keypair) = gen_account_in("wonderland");
        let contract_address = ContractAddress::derive(
            iroha_data_model::account::address::chain_discriminant(),
            &authority,
            92,
            DataSpaceId::UNIVERSAL,
        )
        .expect("derive guarded contract address");
        let ParameterizedArtifactFixture {
            bytes: artifact,
            verified,
            arguments,
            ..
        } = parameterized_artifact_fixture(
            r#"
seiyaku GuardedOverlay {
  kotoage fn main(int value) authorize("CanInvokeContractEntrypoint") {
    let _value = value;
  }
}
"#,
            "main",
        );
        let manifest = verified.manifest;
        let code_hash = manifest.code_hash.expect("verified code hash");
        let contract_alias = iroha_data_model::smart_contract::ContractAlias::from_components(
            "guarded",
            Some("wonderland"),
            "universal",
        )
        .expect("valid contract alias");
        let entrypoint_permission = Permission::from(
            iroha_executor_data_model::permission::smart_contract::CanInvokeContractEntrypoint {
                contract: contract_address.clone(),
                entrypoint: "main".to_owned(),
            },
        );

        let make_state = |authorized: bool| {
            let domain = iroha_data_model::domain::Domain::new(
                DomainId::try_new("wonderland", "universal").expect("valid domain"),
            )
            .build(&authority);
            let account = build_wonderland_account(&authority);
            let mut world = crate::state::World::with([domain], [account], []);
            world.contract_code.insert(code_hash, artifact.clone());
            world.contract_manifests.insert(code_hash, manifest.clone());
            world
                .contract_instances
                .insert(contract_address.clone(), code_hash);
            world
                .bind_contract_alias(&contract_address, contract_alias.clone(), None, None, 0)
                .expect("bind guarded contract alias");
            if authorized {
                let mut permissions = Permissions::new();
                assert!(permissions.insert(entrypoint_permission.clone()));
                world
                    .account_permissions_mut_for_testing()
                    .insert(authority.clone(), permissions);
            }
            State::new_with_chain(
                world,
                crate::kura::Kura::blank_kura_for_testing(),
                crate::query::store::LiveQueryStore::start_test(),
                ChainId::from("authorization-overlay"),
            )
        };

        let metadata = iroha_data_model::metadata::Metadata::default();
        let transaction = TransactionBuilder::new(
            ChainId::from("authorization-overlay"),
            authority.clone(),
            test_fee_payment(),
        )
        .with_metadata(metadata)
        .with_executable(Executable::ContractCall(ContractInvocation {
            contract_address: contract_address.clone(),
            expected_code_hash: code_hash,
            entrypoint: "main".to_owned(),
            arguments: Some(arguments),
        }))
        .sign(keypair.private_key());

        let unauthorized_state = make_state(false);
        let denied = build_overlay_for_transaction(&transaction, &unauthorized_state.view())
            .expect_err("missing named permission must reject before the VM runs");
        assert!(
            matches!(
                &denied,
                OverlayBuildError::ContractCall(message)
                    if message.contains(REQUIRED_PERMISSION) && message.contains("main")
            ),
            "unexpected authorization error: {denied:?}"
        );

        let (rebound_artifact, rebound_manifest) = ivm::KotodamaCompiler::new()
            .compile_source_with_manifest(
                r#"
seiyaku GuardedOverlayRebound {
  kotoage fn main(int value) authorize("CanInvokeContractEntrypoint") {
    let _value = value + 1;
  }
}
"#,
            )
            .expect("compile parameterized rebound overlay contract");
        let rebound_code_hash = rebound_manifest.code_hash.expect("rebound code hash");
        assert_ne!(rebound_code_hash, code_hash);
        let mut rebound_state = make_state(true);
        rebound_state
            .world
            .contract_code
            .insert(rebound_code_hash, rebound_artifact);
        rebound_state
            .world
            .contract_manifests
            .insert(rebound_code_hash, rebound_manifest);
        rebound_state
            .world
            .contract_instances
            .insert(contract_address.clone(), rebound_code_hash);
        ivm::reset_argument_record_decode_count();
        let rebound_error = build_overlay_for_transaction(&transaction, &rebound_state.view())
            .expect_err("a signed call must not execute after its address is rebound");
        assert!(
            matches!(
                &rebound_error,
                OverlayBuildError::ContractCall(message)
                    if message.contains(&contract_address.to_string())
                        && message.contains(&code_hash.to_string())
                        && message.contains(&rebound_code_hash.to_string())
            ),
            "unexpected code-binding error: {rebound_error:?}"
        );
        assert_eq!(
            ivm::argument_record_decode_count(),
            0,
            "code-hash drift must reject before argument decoding"
        );

        let authorized_state = make_state(true);
        let mut overlay = build_overlay_for_transaction(&transaction, &authorized_state.view())
            .expect("granted caller may prepare the protected call");
        let contract_state_digest =
            hex::encode(Hash::new(contract_address.to_string().as_bytes()).as_ref());
        let guarded_path: StatePath = format!("sc/{contract_state_digest}/guarded/write")
            .parse()
            .expect("valid scoped contract state path");
        let queued_key: Name = "guarded_queued".parse().expect("valid metadata key");
        overlay.instructions.push(
            iroha_data_model::isi::SetKeyValue::account(
                authority.clone(),
                queued_key.clone(),
                Json::new("queued"),
            )
            .into(),
        );
        overlay
            .execution_contexts
            .get_or_insert_with(Vec::new)
            .push(OverlayInstructionExecutionContext {
                authority: contract_address.subject_id(),
                contract_runtime_context: Some(crate::executor::ContractRuntimeExecutionContext {
                    contract_subject: contract_address.subject_id(),
                    contract_address: contract_address.clone(),
                    contract_alias: Some(contract_alias.clone()),
                    entrypoint: "main".to_owned(),
                }),
                entrypoint_authorization: overlay.entrypoint_authorization.clone(),
            });
        overlay
            .durable_state_overlay
            .insert(guarded_path.clone(), Some(vec![0xA5]));
        overlay.durable_state_authorizations.insert(
            guarded_path.clone(),
            overlay.entrypoint_authorization.clone(),
        );
        let proved_overlay = TxOverlay::from_ivm_proved_instructions(
            overlay.instructions.clone(),
            &authority,
            crate::executor::ContractRuntimeExecutionContext {
                contract_subject: contract_address.subject_id(),
                contract_address: contract_address.clone(),
                contract_alias: Some(contract_alias.clone()),
                entrypoint: "main".to_owned(),
            },
            overlay
                .entrypoint_authorization
                .clone()
                .expect("protected overlay authorization"),
        );
        let mut context_only_overlay = overlay.clone();
        context_only_overlay.entrypoint_authorization = None;

        let mut missing_durable_authorization = overlay.clone();
        missing_durable_authorization
            .durable_state_authorizations
            .remove(&guarded_path);
        let changed_code_hash = Hash::new(b"changed-guarded-code");
        let replacement_alias = iroha_data_model::smart_contract::ContractAlias::from_components(
            "guarded2",
            Some("wonderland"),
            "universal",
        )
        .expect("valid replacement alias");
        let mut revoking_overlay = overlay.clone();
        revoking_overlay.instructions =
            vec![Revoke::account_permission(entrypoint_permission, authority.clone()).into()];
        revoking_overlay.execution_contexts = Some(vec![
            overlay
                .execution_contexts
                .as_ref()
                .and_then(|contexts| contexts.first())
                .expect("guarded overlay instruction context")
                .clone(),
        ]);

        #[derive(Clone, Copy, Debug)]
        enum GuardedOverlayCase {
            MissingDurableAuthorization,
            Revoked,
            RevokedProved,
            DeactivatedProved,
            AuthorizedProved,
            ContextOnlyRevoked,
            Deactivated,
            Rebound,
            Realias,
            Revoking,
            Authorized,
        }
        use GuardedOverlayCase as Case;

        let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
        for case in [
            Case::MissingDurableAuthorization,
            Case::Revoked,
            Case::RevokedProved,
            Case::DeactivatedProved,
            Case::AuthorizedProved,
            Case::ContextOnlyRevoked,
            Case::Deactivated,
            Case::Rebound,
            Case::Realias,
            Case::Revoking,
            Case::Authorized,
        ] {
            let state = if matches!(
                case,
                Case::Revoked | Case::RevokedProved | Case::ContextOnlyRevoked
            ) {
                &unauthorized_state
            } else {
                &authorized_state
            };
            let mut block = state.block(header.clone());
            let mut state_tx = block.transaction();
            match case {
                Case::Deactivated | Case::DeactivatedProved => {
                    state_tx
                        .world
                        .contract_instances
                        .remove(contract_address.clone());
                }
                Case::Rebound => {
                    state_tx
                        .world
                        .contract_instances
                        .insert(contract_address.clone(), changed_code_hash);
                }
                Case::Realias => state_tx
                    .world
                    .bind_contract_alias(
                        &contract_address,
                        replacement_alias.clone(),
                        None,
                        None,
                        1,
                    )
                    .expect("replace guarded contract alias"),
                _ => {}
            }
            let selected = match case {
                Case::MissingDurableAuthorization => &missing_durable_authorization,
                Case::RevokedProved | Case::DeactivatedProved | Case::AuthorizedProved => {
                    &proved_overlay
                }
                Case::ContextOnlyRevoked => &context_only_overlay,
                Case::Revoking => &revoking_overlay,
                _ => &overlay,
            };
            let result = selected.apply(&mut state_tx, &authority);
            if matches!(case, Case::Authorized | Case::AuthorizedProved) {
                result.expect("live permission and binding must allow the prepared overlay");
            } else {
                let error = result.expect_err("stale authorization must reject the overlay");
                let expected = match case {
                    Case::MissingDurableAuthorization => matches!(
                        &error,
                        ValidationFail::InternalError(message)
                            if message.contains("structurally inconsistent")
                    ),
                    Case::Revoked => matches!(error, ValidationFail::NotPermitted(_)),
                    Case::Deactivated => matches!(
                        &error,
                        ValidationFail::NotPermitted(message)
                            if message.contains("no longer active")
                    ),
                    Case::Rebound => matches!(
                        &error,
                        ValidationFail::NotPermitted(message)
                            if message.contains("changed code binding")
                                && message.contains(&contract_address.to_string())
                                && message.contains(&code_hash.to_string())
                                && message.contains(&changed_code_hash.to_string())
                    ),
                    Case::Realias => matches!(
                        &error,
                        ValidationFail::NotPermitted(message)
                            if message.contains("changed alias binding")
                    ),
                    Case::Revoking => matches!(
                        &error,
                        ValidationFail::NotPermitted(message)
                            if message.contains(REQUIRED_PERMISSION)
                    ),
                    _ => true,
                };
                assert!(expected, "unexpected {case:?} error: {error:?}");
            }

            let queued = state_tx
                .world
                .account(&authority)
                .expect("authority account")
                .metadata()
                .get(&queued_key)
                .is_some();
            let durable = state_tx
                .world
                .smart_contract_state
                .get(&guarded_path)
                .map(Vec::as_slice);
            assert_eq!(
                queued,
                matches!(case, Case::Authorized | Case::AuthorizedProved),
                "{case:?} queued-effect mismatch"
            );
            assert_eq!(
                durable,
                matches!(case, Case::Authorized).then_some([0xA5].as_slice()),
                "{case:?} durable-effect mismatch"
            );
        }
    }

    #[test]
    fn nested_overlay_effects_retain_and_revalidate_the_complete_authorization_chain() {
        use iroha_data_model::permission::{Permission, Permissions};

        const ROOT_PERMISSION: &str = "CanInvokeRoot";
        const CHILD_PERMISSION: &str = "CanInvokeContractEntrypoint";
        let (authority, _) = gen_account_in("wonderland");
        let root_address = ContractAddress::derive(
            iroha_data_model::account::address::chain_discriminant(),
            &authority,
            82,
            DataSpaceId::UNIVERSAL,
        )
        .expect("derive root contract address");
        let child_address = ContractAddress::derive(
            iroha_data_model::account::address::chain_discriminant(),
            &authority,
            83,
            DataSpaceId::UNIVERSAL,
        )
        .expect("derive child contract address");
        let root_alias = iroha_data_model::smart_contract::ContractAlias::from_components(
            "root",
            Some("wonderland"),
            "universal",
        )
        .expect("root alias");
        let child_alias = iroha_data_model::smart_contract::ContractAlias::from_components(
            "child",
            Some("wonderland"),
            "universal",
        )
        .expect("child alias");
        let root_code_hash = Hash::new(b"root-authorization-code");
        let child_code_hash = Hash::new(b"child-authorization-code");
        let root_contract_subject = root_address.subject_id();
        let child_contract_subject = child_address.subject_id();
        let child_entrypoint_permission = Permission::from(
            iroha_executor_data_model::permission::smart_contract::CanInvokeContractEntrypoint {
                contract: child_address.clone(),
                entrypoint: "child".to_owned(),
            },
        );

        let make_state = |grant_root: bool, grant_child: bool, child_active: bool| {
            let domain = iroha_data_model::domain::Domain::new(
                DomainId::try_new("wonderland", "universal").expect("domain id"),
            )
            .build(&authority);
            let account = build_wonderland_account(&authority);
            let root_contract_account = build_wonderland_account(&root_contract_subject);
            let child_contract_account = build_wonderland_account(&child_contract_subject);
            let mut world = crate::state::World::with(
                [domain],
                [account, root_contract_account, child_contract_account],
                [],
            );
            world
                .contract_instances
                .insert(root_address.clone(), root_code_hash);
            if child_active {
                world
                    .contract_instances
                    .insert(child_address.clone(), child_code_hash);
            }
            world
                .bind_contract_alias(&root_address, root_alias.clone(), None, None, 0)
                .expect("bind root alias");
            if child_active {
                world
                    .bind_contract_alias(&child_address, child_alias.clone(), None, None, 0)
                    .expect("bind child alias");
            }
            let mut root_permissions = Permissions::new();
            if grant_root {
                assert!(
                    root_permissions
                        .insert(Permission::new(ROOT_PERMISSION.to_owned(), Json::new(()),))
                );
            }
            let mut root_contract_permissions = Permissions::new();
            if grant_child {
                assert!(root_contract_permissions.insert(child_entrypoint_permission.clone()));
            }
            let mut child_contract_permissions = Permissions::new();
            assert!(child_contract_permissions.insert(Permission::from(
                iroha_executor_data_model::permission::smart_contract::CanRegisterSmartContractCode,
            )));
            world
                .account_permissions_mut_for_testing()
                .insert(authority.clone(), root_permissions);
            world
                .account_permissions_mut_for_testing()
                .insert(root_contract_subject.clone(), root_contract_permissions);
            world
                .account_permissions_mut_for_testing()
                .insert(child_contract_subject.clone(), child_contract_permissions);
            State::new_for_testing(
                world,
                crate::kura::Kura::blank_kura_for_testing(),
                crate::query::store::LiveQueryStore::start_test(),
            )
        };

        let authorization = |caller: &AccountId,
                             entrypoint: &str,
                             permission: &str,
                             address: &ContractAddress,
                             alias: &iroha_data_model::smart_contract::ContractAlias,
                             code_hash: Hash| {
            ContractEntrypointAuthorizationSnapshot::new(
                caller.clone(),
                entrypoint.to_owned(),
                Some(permission.to_owned()),
                &code::BoundContractIdentity {
                    contract_address: address.clone(),
                    contract_alias: Some(alias.clone()),
                    contract_alias_binding: Some(crate::state::ContractAliasBindingRecord {
                        alias: alias.clone(),
                        lease_expiry_ms: None,
                        grace_until_ms: None,
                        bound_at_ms: 0,
                    }),
                    code_hash,
                },
            )
        };
        let root_authorization = authorization(
            &authority,
            "root",
            ROOT_PERMISSION,
            &root_address,
            &root_alias,
            root_code_hash,
        );
        let child_leaf = authorization(
            &root_contract_subject,
            "child",
            CHILD_PERMISSION,
            &child_address,
            &child_alias,
            child_code_hash,
        );
        let child_authorization = child_leaf
            .clone()
            .with_parent(Some(root_authorization.clone()));
        let metadata_key: Name = "nested_authorization_applied"
            .parse()
            .expect("metadata key");
        let durable_path: StatePath = format!(
            "sc/{}/nested",
            hex::encode(Hash::new(child_address.to_string().as_bytes()).as_ref())
        )
        .parse()
        .expect("scoped durable path");
        let instruction: InstructionBox = iroha_data_model::isi::SetKeyValue::account(
            root_contract_subject.clone(),
            metadata_key.clone(),
            Json::new("applied"),
        )
        .into();
        let build_overlay = |instruction: InstructionBox,
                             effect_authorization: ContractEntrypointAuthorizationSnapshot,
                             durable_value: Option<u8>| {
            let (durable_state, durable_authorization) = durable_value.map_or_else(
                || (BTreeMap::new(), BTreeMap::new()),
                |value| {
                    (
                        BTreeMap::from([(durable_path.clone(), Some(vec![value]))]),
                        BTreeMap::from([(
                            durable_path.clone(),
                            Some(effect_authorization.clone()),
                        )]),
                    )
                },
            );
            TxOverlay::from_host_execution(
                vec![instruction],
                vec![OverlayInstructionExecutionContext {
                    authority: child_contract_subject.clone(),
                    contract_runtime_context: Some(
                        crate::executor::ContractRuntimeExecutionContext {
                            contract_subject: child_address.subject_id(),
                            contract_address: child_address.clone(),
                            contract_alias: Some(child_alias.clone()),
                            entrypoint: "child".to_owned(),
                        },
                    ),
                    entrypoint_authorization: Some(effect_authorization.clone()),
                }],
                0,
                Vec::new(),
                durable_state,
                durable_authorization,
            )
            .with_entrypoint_authorization(Some(root_authorization.clone()))
        };
        let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);

        let authorized_state = make_state(true, true, true);
        let mut authorized_block = authorized_state.block(header.clone());
        let mut authorized_tx = authorized_block.transaction();
        build_overlay(instruction.clone(), child_authorization.clone(), Some(0xC1))
            .apply(&mut authorized_tx, &authority)
            .expect("complete live authorization chain permits nested effects");
        assert!(
            authorized_tx
                .world
                .account(&root_contract_subject)
                .expect("root contract account")
                .metadata()
                .get(&metadata_key)
                .is_some()
        );
        assert_eq!(
            authorized_tx
                .world
                .smart_contract_state
                .get(&durable_path)
                .map(Vec::as_slice),
            Some([0xC1].as_slice())
        );
        drop(authorized_tx);
        drop(authorized_block);

        for (label, state) in [
            ("revoked root", make_state(false, true, true)),
            ("revoked child", make_state(true, false, true)),
            ("deactivated child", make_state(true, true, false)),
        ] {
            let mut block = state.block(header.clone());
            let mut tx = block.transaction();
            build_overlay(instruction.clone(), child_authorization.clone(), Some(0xC1))
                .apply(&mut tx, &authority)
                .expect_err(label);
            assert!(
                tx.world
                    .account(&root_contract_subject)
                    .expect("root contract account")
                    .metadata()
                    .get(&metadata_key)
                    .is_none()
                    && tx.world.smart_contract_state.get(&durable_path).is_none(),
                "{label} must reject before every nested effect"
            );
        }

        let mut missing_parent_block = authorized_state.block(header);
        let mut missing_parent_tx = missing_parent_block.transaction();
        let error = build_overlay(instruction.clone(), child_leaf, Some(0xC1))
            .apply(&mut missing_parent_tx, &authority)
            .expect_err("detached child snapshot must not shed the root authorization");
        assert!(matches!(
            error,
            ValidationFail::NotPermitted(message) if message.contains("root invocation chain")
        ));
        assert!(
            missing_parent_tx
                .world
                .account(&root_contract_subject)
                .expect("root contract account")
                .metadata()
                .get(&metadata_key)
                .is_none()
                && missing_parent_tx
                    .world
                    .smart_contract_state
                    .get(&durable_path)
                    .is_none()
        );

        let forged_child = authorization(
            &authority,
            "child",
            CHILD_PERMISSION,
            &child_address,
            &child_alias,
            child_code_hash,
        )
        .with_parent(Some(root_authorization.clone()));
        let forged_state = make_state(true, true, true);
        let mut forged_block =
            forged_state.block(BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0));
        let mut forged_tx = forged_block.transaction();
        let forged_overlay = build_overlay(instruction.clone(), forged_child, None);
        let error = forged_overlay
            .apply(&mut forged_tx, &authority)
            .expect_err("nested caller must be the immediate parent contract subject");
        assert!(matches!(
            error,
            ValidationFail::NotPermitted(message)
                if message.contains("immediate parent contract")
        ));

        #[derive(Clone, Copy, Debug)]
        enum SelfInvalidation {
            RevokePermission,
            DeactivateContract,
        }
        for invalidation in [
            SelfInvalidation::RevokePermission,
            SelfInvalidation::DeactivateContract,
        ] {
            let state = make_state(true, true, true);
            let mut block = state.block(header.clone());
            let mut state_tx = block.transaction();
            let instruction = match invalidation {
                SelfInvalidation::RevokePermission => Revoke::account_permission(
                    child_entrypoint_permission.clone(),
                    root_contract_subject.clone(),
                )
                .into(),
                SelfInvalidation::DeactivateContract => {
                    iroha_data_model::isi::smart_contract_code::DeactivateContractInstance {
                        contract_address: child_address.clone(),
                        reason: Some("nested authorization regression".to_owned()),
                    }
                    .into()
                }
            };
            let error = build_overlay(instruction, child_authorization.clone(), Some(0xD1))
                .apply(&mut state_tx, &authority)
                .expect_err("the final nested effect must not invalidate its own authorization");
            let expected = match invalidation {
                SelfInvalidation::RevokePermission => matches!(
                    &error,
                    ValidationFail::NotPermitted(message)
                        if message.contains(CHILD_PERMISSION)
                ),
                SelfInvalidation::DeactivateContract => matches!(
                    &error,
                    ValidationFail::NotPermitted(message)
                        if message.contains("no longer active")
                ),
            };
            assert!(expected, "unexpected {invalidation:?} error: {error:?}");
            assert!(
                state_tx
                    .world
                    .smart_contract_state
                    .get(&durable_path)
                    .is_none()
            );
            drop(state_tx);
            drop(block);

            let view = state.view();
            match invalidation {
                SelfInvalidation::RevokePermission => assert!(
                    view.world
                        .account_permissions()
                        .get(&root_contract_subject)
                        .is_some_and(|permissions| {
                            permissions.contains(&child_entrypoint_permission)
                        })
                ),
                SelfInvalidation::DeactivateContract => assert_eq!(
                    view.world.contract_instances().get(&child_address),
                    Some(&child_code_hash)
                ),
            }
            assert!(
                view.world
                    .smart_contract_state()
                    .get(&durable_path)
                    .is_none(),
                "rejected {invalidation:?} must persist no guarded durable write"
            );
        }
    }

    #[test]
    fn policyless_transaction_entrypoint_artifact_is_rejected() {
        let artifact = minimal_contract_artifact_bytes(1, None);
        let error = ivm::verify_contract_artifact(&artifact)
            .expect_err("ABI V1 must reject a kotoage entrypoint without caller authorization");
        assert!(
            error.to_string().contains("missing caller authorization"),
            "unexpected policyless-artifact error: {error}"
        );
    }

    #[test]
    fn overlay_appends_manifest_only_when_missing() {
        // Build state with a domain/account and optionally pre-seeded manifest
        let (authority_id, kp) = gen_account_in("wonderland");
        let domain: iroha_data_model::domain::Domain = iroha_data_model::domain::Domain::new(
            DomainId::try_new("wonderland", "universal").unwrap(),
        )
        .build(&authority_id);
        let account = build_wonderland_account(&authority_id);
        let world = crate::state::World::with([domain], [account], []);
        let kura = crate::kura::Kura::blank_kura_for_testing();
        let query_handle = crate::query::store::LiveQueryStore::start_test();
        let state = State::new_with_chain(world, kura, query_handle, ChainId::from("chain"));

        // Create a minimal contract artifact and attach its verified manifest to tx metadata.
        let (prog, verified_manifest) = minimal_contract_artifact(1);
        let code_hash = verified_manifest
            .code_hash
            .expect("verified manifest code hash");
        let manifest = verified_manifest.signed(&kp);
        let mut md = iroha_data_model::metadata::Metadata::default();
        md.insert(
            "contract_entrypoint".parse().expect("metadata key"),
            Json::new("main"),
        );
        md.insert(
            iroha_data_model::smart_contract::manifest::MANIFEST_METADATA_KEY
                .parse::<iroha_data_model::name::Name>()
                .unwrap(),
            Json::new(manifest.clone()),
        );
        let tx = iroha_data_model::transaction::TransactionBuilder::new(
            ChainId::from("chain"),
            authority_id.clone(),
            test_fee_payment(),
        )
        .with_metadata(md)
        .with_executable(Executable::Ivm(IvmBytecode::from_compiled(prog.clone())))
        .sign(kp.private_key());
        let mut cache = IvmCache::new();
        let summary = cache
            .summarize_program(&prog)
            .expect("prepare self-describing contract artifact");

        // Case 1: WSV doesn't have the artifact yet → append both registrations. Exercise the
        // append step directly: dispatching a self-describing artifact also requires a live
        // contract identity, which intentionally cannot exist before its artifact is registered.
        let mut registrations = Vec::new();
        append_verified_contract_metadata_registration(
            &state.view(),
            &tx,
            &summary,
            &prog,
            &mut registrations,
        )
        .expect("append missing contract registrations");
        assert_eq!(
            registrations.len(),
            2,
            "expected bytecode and manifest registration ISIs"
        );

        // Seed only the bytecode into WSV.
        let header =
            iroha_data_model::block::BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
        let mut block = state.block(header);
        let mut stx = block.transaction();
        stx.world.contract_code.insert(code_hash, prog.clone());
        stx.apply();
        block.commit().expect("commit registered contract bytecode");

        // Case 2: only the manifest is missing → append exactly its registration.
        let mut registrations = Vec::new();
        append_verified_contract_metadata_registration(
            &state.view(),
            &tx,
            &summary,
            &prog,
            &mut registrations,
        )
        .expect("append missing contract manifest");
        assert_eq!(registrations.len(), 1);
        assert!(
            registrations[0]
                .as_any()
                .downcast_ref::<RegisterSmartContractCode>()
                .is_some(),
            "the sole missing registration must be the manifest"
        );

        // Seed the manifest as well.
        let header =
            iroha_data_model::block::BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0);
        let mut block = state.block(header);
        let mut stx = block.transaction();
        stx.world
            .contract_manifests
            .insert(code_hash, manifest.clone());
        stx.apply();
        block.commit().expect("commit registered contract manifest");

        // Case 3: WSV already has both records → append no registration.
        let mut registrations = Vec::new();
        append_verified_contract_metadata_registration(
            &state.view(),
            &tx,
            &summary,
            &prog,
            &mut registrations,
        )
        .expect("skip existing contract registrations");
        assert!(
            registrations.is_empty(),
            "no registration when artifact records exist"
        );
    }
}

/// Validate IVM header policy and return a structured admission error.
pub(crate) fn validate_header_policy(meta: &ivm::ProgramMetadata) -> Result<(), IvmAdmissionError> {
    // Version: first release accepts the canonical 1.0 and 1.1 layouts.
    if meta.version_major != 1 || !matches!(meta.version_minor, 0 | 1) {
        return Err(IvmAdmissionError::UnsupportedVersion(
            iroha_data_model::executor::UnsupportedVersionInfo {
                major: meta.version_major,
                minor: meta.version_minor,
            },
        ));
    }
    // Mode feature bits
    let known = ivm::ivm_mode::ZK | ivm::ivm_mode::VECTOR | ivm::ivm_mode::HTM;
    if meta.mode & !known != 0 {
        return Err(IvmAdmissionError::UnsupportedFeatureBits(
            meta.mode & !known,
        ));
    }
    // ABI version: first release supports only v1.
    if meta.abi_version != 1 {
        return Err(IvmAdmissionError::UnsupportedAbiVersion(meta.abi_version));
    }
    // Vector length sanity
    if meta.vector_length != 0 && meta.vector_length > ivm::VECTOR_LENGTH_MAX {
        return Err(IvmAdmissionError::VectorLengthTooLarge(
            iroha_data_model::executor::VectorLengthTooLargeInfo {
                vector_length: meta.vector_length,
                max_allowed: ivm::VECTOR_LENGTH_MAX,
            },
        ));
    }
    if meta.max_cycles == 0 {
        return Err(IvmAdmissionError::MissingMaxCycles);
    }
    Ok(())
}

// (Chunking and limit enforcement driven by caller: see block.rs)

#[cfg(test)]
mod tests;

fn extract_amx_budget_violation(vm: &mut ivm::IVM) -> Option<AmxBudgetViolation> {
    let host_any = vm.host_mut_any()?;
    host_any
        .downcast_mut::<crate::smartcontracts::ivm::host::CoreHost>()
        .and_then(crate::smartcontracts::ivm::host::CoreHost::take_amx_budget_violation)
}

fn clear_axt_reject(vm: &mut ivm::IVM) {
    if let Some(host_any) = vm.host_mut_any() {
        if let Some(host) = host_any.downcast_mut::<crate::smartcontracts::ivm::host::CoreHost>() {
            host.clear_axt_reject();
        }
    }
}

fn extract_axt_reject(vm: &mut ivm::IVM) -> Option<AxtRejectContext> {
    let host_any = vm.host_mut_any()?;
    host_any
        .downcast_mut::<crate::smartcontracts::ivm::host::CoreHost>()
        .and_then(crate::smartcontracts::ivm::host::CoreHost::take_axt_reject)
}

fn run_vm(vm: &mut ivm::IVM) -> Result<(), OverlayBuildError> {
    clear_axt_reject(vm);
    match vm.run() {
        Ok(()) => Ok(()),
        Err(ivm::VMError::AmxBudgetExceeded {
            dataspace,
            stage,
            elapsed_ms,
            budget_ms,
        }) => {
            let violation = AmxBudgetViolation {
                dataspace,
                stage,
                elapsed_ms: u32::try_from(elapsed_ms.min(u64::from(u32::MAX)))
                    .expect("elapsed_ms clamped to u32::MAX"),
                budget_ms: u32::try_from(budget_ms.min(u64::from(u32::MAX)))
                    .expect("budget_ms clamped to u32::MAX"),
            };
            Err(OverlayBuildError::AmxBudgetViolation(violation))
        }
        Err(err) => {
            if matches!(
                err.as_unmetered(),
                ivm::VMError::HostOutputBudgetExceeded { .. }
            ) {
                return Err(OverlayBuildError::IvmRun(err));
            }
            if let Some(reject) = extract_axt_reject(vm) {
                return Err(OverlayBuildError::AxtReject(reject));
            }
            extract_amx_budget_violation(vm)
                .map(OverlayBuildError::AmxBudgetViolation)
                .map_or_else(|| Err(OverlayBuildError::IvmRun(err)), Err)
        }
    }
}

fn run_vm_with_host<QS: crate::smartcontracts::ivm::host::QueryStateAccess + Default>(
    vm: &mut ivm::IVM,
    host: &mut crate::smartcontracts::ivm::host::CoreHostImpl<QS>,
) -> Result<(), OverlayBuildError> {
    host.clear_axt_reject();
    match vm.run_with_host(host) {
        Ok(()) => Ok(()),
        Err(ivm::VMError::AmxBudgetExceeded {
            dataspace,
            stage,
            elapsed_ms,
            budget_ms,
        }) => {
            let violation = AmxBudgetViolation {
                dataspace,
                stage,
                elapsed_ms: u32::try_from(elapsed_ms.min(u64::from(u32::MAX)))
                    .expect("elapsed_ms clamped to u32::MAX"),
                budget_ms: u32::try_from(budget_ms.min(u64::from(u32::MAX)))
                    .expect("budget_ms clamped to u32::MAX"),
            };
            Err(OverlayBuildError::AmxBudgetViolation(violation))
        }
        Err(err) => {
            if matches!(
                err.as_unmetered(),
                ivm::VMError::HostOutputBudgetExceeded { .. }
            ) {
                return Err(OverlayBuildError::IvmRun(err));
            }
            if let Some(reject) = host.take_axt_reject() {
                return Err(OverlayBuildError::AxtReject(reject));
            }
            host.take_amx_budget_violation()
                .map(OverlayBuildError::AmxBudgetViolation)
                .map_or_else(|| Err(OverlayBuildError::IvmRun(err)), Err)
        }
    }
}

pub(crate) fn amx_timeout_message(violation: &AmxBudgetViolation) -> String {
    match violation.as_canonical() {
        CanonicalErrorKind::AmxTimeout(detail) => format!(
            "AMX_TIMEOUT dataspace={} stage={:?} elapsed_ms={} budget_ms={}",
            detail.dataspace.as_u64(),
            detail.stage,
            detail.elapsed_ms,
            detail.budget_ms
        ),
        _ => "AMX_TIMEOUT".to_owned(),
    }
}

/// Structured error type for overlay construction failures.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverlayBuildError {
    /// Failed to parse IVM header metadata.
    IvmHeaderParse,
    /// IVM header violated node policy (structured admission error).
    HeaderPolicy(IvmAdmissionError),
    /// Contract-call metadata was malformed or could not be applied.
    ContractCall(String),
    /// Missing or invalid gas bound in the typed fee-payment intent.
    GasLimit(String),
    /// Loading the program into the VM failed.
    IvmLoad(IvmError),
    /// Running the VM to collect queued ISIs failed.
    IvmRun(IvmError),
    /// A syscall requiring coherent live world state appeared in a state-free run.
    StateRequiredSyscall(u32),
    /// The replicated AXT policy snapshot is not canonical.
    InvalidAxtPolicySnapshot(iroha_data_model::nexus::AxtPolicySnapshotValidationError),
    /// AXT policy rejected the envelope with structured context.
    AxtReject(AxtRejectContext),
    /// AMX budget violation during overlay execution.
    AmxBudgetViolation(AmxBudgetViolation),
    /// Transaction classified into quarantine but exceeded per-block cap.
    QuarantineOverflow,
    /// ZK proof-related rejection (missing/invalid/unsupported).
    ZkProof(String),
    /// A cryptographically valid IVM proof no longer matches deterministic
    /// replay against the current state view.
    IvmProvedReplay(String),
}

impl OverlayBuildError {
    /// Return whether rebuilding against a later serial state may change the
    /// result. Structural, policy, gas, cryptographic-proof, and quarantine
    /// failures are invariant and must remain rejected without another
    /// execution attempt. A proved replay mismatch is state-dependent because
    /// an earlier transaction in the block can change the replayed trace.
    #[must_use]
    pub(crate) const fn may_change_with_live_state(&self) -> bool {
        matches!(
            self,
            Self::ContractCall(_) | Self::IvmRun(_) | Self::AxtReject(_) | Self::IvmProvedReplay(_)
        )
    }
}

impl core::fmt::Display for OverlayBuildError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            OverlayBuildError::IvmHeaderParse => write!(f, "IVM header parse error"),
            OverlayBuildError::HeaderPolicy(e) => write!(f, "header policy: {e:?}"),
            OverlayBuildError::ContractCall(msg) => write!(f, "{msg}"),
            OverlayBuildError::GasLimit(msg) => write!(f, "{msg}"),
            OverlayBuildError::IvmLoad(e) => write!(f, "ivm.load_program: {e}"),
            OverlayBuildError::IvmRun(e) => write!(f, "ivm.run: {e}"),
            OverlayBuildError::StateRequiredSyscall(syscall) => write!(
                f,
                "IVM syscall 0x{syscall:06x} requires a coherent live state view"
            ),
            OverlayBuildError::InvalidAxtPolicySnapshot(e) => {
                write!(f, "invalid AXT policy snapshot: {e}")
            }
            OverlayBuildError::AxtReject(ctx) => write!(f, "axt_reject: {ctx}"),
            OverlayBuildError::AmxBudgetViolation(v) => write!(f, "{}", amx_timeout_message(v)),
            OverlayBuildError::QuarantineOverflow => write!(f, "quarantine overflow"),
            OverlayBuildError::ZkProof(msg) => write!(f, "zk_proof: {msg}"),
            OverlayBuildError::IvmProvedReplay(msg) => write!(f, "zk_proof: {msg}"),
        }
    }
}

impl From<iroha_data_model::nexus::AxtPolicySnapshotValidationError> for OverlayBuildError {
    fn from(error: iroha_data_model::nexus::AxtPolicySnapshotValidationError) -> Self {
        Self::InvalidAxtPolicySnapshot(error)
    }
}

pub(crate) fn enforce_manifest_is_pre_registered<R: StateReadOnly>(
    state_ro: &R,
    tx: &SignedTransaction,
    code_hash: Hash,
) -> Result<(), OverlayBuildError> {
    if metadata_contract_manifest(tx)?.is_none() {
        return Ok(());
    }
    if state_ro
        .world()
        .contract_manifests()
        .get(&code_hash)
        .is_some()
    {
        return Ok(());
    }
    Err(OverlayBuildError::ZkProof(
        "manifest metadata present but contract manifest is not registered in WSV; proved executions do not support implicit manifest append"
            .to_owned(),
    ))
}

fn circuit_id_matches(backend: &str, record_id: &str, env_id: &str) -> bool {
    if backend == crate::zk::ZK_BACKEND_HALO2_IPA {
        match (
            crate::zk::normalize_halo2_ipa_circuit_id(record_id),
            crate::zk::normalize_halo2_ipa_circuit_id(env_id),
        ) {
            (Some(rec), Some(env)) => rec == env,
            _ => false,
        }
    } else if crate::zk::is_stark_fri_v1_backend(backend) {
        match (
            crate::zk::normalize_stark_fri_circuit_id_for_backend(backend, record_id),
            crate::zk::normalize_stark_fri_circuit_id_for_backend(backend, env_id),
        ) {
            (Some(rec), Some(env)) => rec == env,
            _ => false,
        }
    } else {
        record_id == env_id
    }
}

#[cfg(test)]
mod circuit_id_match_tests {
    use super::circuit_id_matches;

    #[test]
    fn circuit_id_matching_uses_the_verifier_canonicalizers_and_fails_closed() {
        assert!(circuit_id_matches(
            crate::zk::ZK_BACKEND_HALO2_IPA,
            "halo2/ipa:tiny-add",
            "halo2/pasta/ipa/tiny-add",
        ));
        assert!(!circuit_id_matches(
            crate::zk::ZK_BACKEND_HALO2_IPA,
            crate::zk::ZK_BACKEND_HALO2_IPA,
            crate::zk::ZK_BACKEND_HALO2_IPA,
        ));
        assert!(!circuit_id_matches(
            crate::zk::ZK_BACKEND_HALO2_IPA,
            "INVALID",
            "INVALID",
        ));

        let stark_backend = "stark/fri/sha256-goldilocks";
        assert!(circuit_id_matches(
            stark_backend,
            "ivm-execution-v1",
            "stark/fri/sha256-goldilocks:ivm-execution-v1",
        ));
        assert!(!circuit_id_matches(
            stark_backend,
            stark_backend,
            stark_backend,
        ));
    }
}

fn hash_to_u64_limbs_le(hash: &Hash) -> [u64; 4] {
    let bytes: &[u8; 32] = hash.as_ref();
    let mut limbs = [0u64; 4];
    for (i, limb) in limbs.iter_mut().enumerate() {
        let start = i * 8;
        let end = start + 8;
        *limb = u64::from_le_bytes(bytes[start..end].try_into().expect("slice len = 8"));
    }
    limbs
}

fn limb_as_instance_bytes(limb: u64) -> [u8; 32] {
    let mut out = [0u8; 32];
    out[..8].copy_from_slice(&limb.to_le_bytes());
    out
}

fn expected_ivm_exec_public_inputs(
    code_hash: Hash,
    overlay_hash: Hash,
    events_commitment: Hash,
    gas_policy_commitment: Hash,
) -> Vec<[u8; 32]> {
    let code_limbs = hash_to_u64_limbs_le(&code_hash);
    let overlay_limbs = hash_to_u64_limbs_le(&overlay_hash);
    let events_limbs = hash_to_u64_limbs_le(&events_commitment);
    let gas_limbs = hash_to_u64_limbs_le(&gas_policy_commitment);
    code_limbs
        .into_iter()
        .chain(overlay_limbs)
        .chain(events_limbs)
        .chain(gas_limbs)
        .map(limb_as_instance_bytes)
        .collect()
}

const IVM_EVENTS_COMMITMENT_DOMAIN: &[u8] = b"iroha.ivm_proved.events_commitment.v3";
const IVM_GAS_POLICY_COMMITMENT_DOMAIN: &[u8] = b"iroha.ivm_proved.gas_policy_commitment.v3";

fn sha256_to_hash(bytes: &[u8]) -> Hash {
    let digest = Sha256::digest(bytes);
    let mut arr = [0u8; 32];
    arr.copy_from_slice(&digest);
    Hash::prehashed(arr)
}

#[derive(
    Debug, Clone, PartialEq, Eq, norito::derive::NoritoSerialize, norito::derive::NoritoDeserialize,
)]
struct IvmTraceBundleV1 {
    register_trace: Vec<IvmRegisterStateV1>,
    constraints: Vec<IvmConstraintV1>,
    memory_log: Vec<IvmMemEventV1>,
    register_log: Vec<IvmRegEventV1>,
    step_log: Vec<IvmStepEntryV1>,
}

#[derive(
    Debug, Clone, PartialEq, Eq, norito::derive::NoritoSerialize, norito::derive::NoritoDeserialize,
)]
struct IvmRegisterStateV1 {
    pc: u64,
    gpr: Vec<u64>,
    tags: Vec<u8>,
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
)]
enum IvmConstraintV1 {
    Zero { reg: u16, cycle: u64 },
    Eq { reg1: u16, reg2: u16, cycle: u64 },
    Range { reg: u16, bits: u8, cycle: u64 },
}

#[derive(
    Debug, Clone, PartialEq, Eq, norito::derive::NoritoSerialize, norito::derive::NoritoDeserialize,
)]
enum IvmMemEventV1 {
    Load {
        addr: u64,
        value: u128,
        size: u8,
        path: Vec<[u8; 32]>,
        root: [u8; 32],
    },
    Store {
        addr: u64,
        value: u128,
        size: u8,
        path: Vec<[u8; 32]>,
        root: [u8; 32],
    },
}

#[derive(
    Debug, Clone, PartialEq, Eq, norito::derive::NoritoSerialize, norito::derive::NoritoDeserialize,
)]
enum IvmRegEventV1 {
    Read {
        index: u16,
        value: u64,
        tag: bool,
        path: Vec<[u8; 32]>,
        root: [u8; 32],
    },
    Write {
        index: u16,
        value: u64,
        tag: bool,
        path: Vec<[u8; 32]>,
        root: [u8; 32],
    },
}

#[derive(
    Debug, Clone, PartialEq, Eq, norito::derive::NoritoSerialize, norito::derive::NoritoDeserialize,
)]
struct IvmStepEntryV1 {
    pc: u64,
    reg_root: [u8; 32],
    mem_root: [u8; 32],
}

fn build_ivm_trace_bundle(vm: &ivm::IVM) -> IvmTraceBundleV1 {
    let register_trace = vm
        .register_trace()
        .into_iter()
        .map(|state| IvmRegisterStateV1 {
            pc: state.pc,
            gpr: state.gpr.to_vec(),
            tags: state
                .tags
                .iter()
                .map(|tag| u8::from(*tag))
                .collect::<Vec<_>>(),
        })
        .collect::<Vec<_>>();

    let constraints = vm
        .constraints()
        .iter()
        .map(|c| match *c {
            ivm::zk::Constraint::Zero { reg, cycle } => IvmConstraintV1::Zero {
                reg: u16::try_from(reg).unwrap_or(u16::MAX),
                cycle,
            },
            ivm::zk::Constraint::Eq { reg1, reg2, cycle } => IvmConstraintV1::Eq {
                reg1: u16::try_from(reg1).unwrap_or(u16::MAX),
                reg2: u16::try_from(reg2).unwrap_or(u16::MAX),
                cycle,
            },
            ivm::zk::Constraint::Range { reg, bits, cycle } => IvmConstraintV1::Range {
                reg: u16::try_from(reg).unwrap_or(u16::MAX),
                bits,
                cycle,
            },
        })
        .collect::<Vec<_>>();

    let memory_log = vm
        .memory_log()
        .iter()
        .map(|e| match e {
            ivm::zk::MemEvent::Load {
                addr,
                value,
                size,
                path,
                root,
            } => IvmMemEventV1::Load {
                addr: *addr,
                value: *value,
                size: *size,
                path: path.clone(),
                root: *root.as_ref(),
            },
            ivm::zk::MemEvent::Store {
                addr,
                value,
                size,
                path,
                root,
            } => IvmMemEventV1::Store {
                addr: *addr,
                value: *value,
                size: *size,
                path: path.clone(),
                root: *root.as_ref(),
            },
        })
        .collect::<Vec<_>>();

    let register_log = vm
        .register_log()
        .iter()
        .map(|e| match e {
            ivm::zk::RegEvent::Read {
                index,
                value,
                tag,
                path,
                root,
            } => IvmRegEventV1::Read {
                index: u16::try_from(*index).unwrap_or(u16::MAX),
                value: *value,
                tag: *tag,
                path: path.clone(),
                root: *root.as_ref(),
            },
            ivm::zk::RegEvent::Write {
                index,
                value,
                tag,
                path,
                root,
            } => IvmRegEventV1::Write {
                index: u16::try_from(*index).unwrap_or(u16::MAX),
                value: *value,
                tag: *tag,
                path: path.clone(),
                root: *root.as_ref(),
            },
        })
        .collect::<Vec<_>>();

    let step_log = vm
        .step_log()
        .iter()
        .map(|entry| IvmStepEntryV1 {
            pc: entry.pc,
            reg_root: *entry.reg_root.as_ref(),
            mem_root: *entry.mem_root.as_ref(),
        })
        .collect::<Vec<_>>();

    IvmTraceBundleV1 {
        register_trace,
        constraints,
        memory_log,
        register_log,
        step_log,
    }
}

fn append_len_prefixed_str(out: &mut Vec<u8>, value: &str) {
    let len = u64::try_from(value.len()).unwrap_or(u64::MAX);
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(value.as_bytes());
}

fn expected_ivm_trace_hash(trace_bundle: &IvmTraceBundleV1) -> Result<Hash, OverlayBuildError> {
    let trace_bytes = norito::encode_canonical(trace_bundle)
        .map_err(|_| OverlayBuildError::ZkProof("failed to encode IVM trace bundle".to_owned()))?;
    Ok(sha256_to_hash(&trace_bytes))
}

fn expected_ivm_events_commitment(code_hash: Hash, overlay_hash: Hash, trace_hash: Hash) -> Hash {
    let mut preimage = Vec::with_capacity(
        IVM_EVENTS_COMMITMENT_DOMAIN.len()
            + code_hash.as_ref().len() * 2
            + trace_hash.as_ref().len(),
    );
    preimage.extend_from_slice(IVM_EVENTS_COMMITMENT_DOMAIN);
    preimage.extend_from_slice(code_hash.as_ref());
    preimage.extend_from_slice(overlay_hash.as_ref());
    preimage.extend_from_slice(trace_hash.as_ref());
    sha256_to_hash(&preimage)
}

fn expected_ivm_gas_policy_commitment(
    code_hash: Hash,
    overlay_hash: Hash,
    circuit_id: &str,
    circuit_version: u32,
    gas_schedule_id: &str,
    tx_gas_limit: u64,
    gas_used: u64,
    trace_hash: Hash,
) -> Hash {
    let mut preimage = Vec::new();
    preimage.extend_from_slice(IVM_GAS_POLICY_COMMITMENT_DOMAIN);
    preimage.extend_from_slice(code_hash.as_ref());
    preimage.extend_from_slice(overlay_hash.as_ref());
    preimage.extend_from_slice(crate::smartcontracts::limits::ivm_gas_schedule_hash().as_ref());
    preimage.extend_from_slice(&circuit_version.to_le_bytes());
    preimage.extend_from_slice(&tx_gas_limit.to_le_bytes());
    preimage.extend_from_slice(&gas_used.to_le_bytes());
    // Include a commitment to the execution trace hash so that `gas_used` cannot be
    // brute-forced from the commitment without reproducing the VM trace.
    preimage.extend_from_slice(trace_hash.as_ref());
    append_len_prefixed_str(&mut preimage, circuit_id);
    append_len_prefixed_str(&mut preimage, gas_schedule_id);
    sha256_to_hash(&preimage)
}

fn extract_expected_single_row_columns(columns: Vec<Vec<[u8; 32]>>) -> Option<Vec<[u8; 32]>> {
    let mut out = Vec::with_capacity(columns.len());
    for mut col in columns {
        if col.len() != 1 {
            return None;
        }
        out.push(col.pop()?);
    }
    Some(out)
}

const IVM_OVERLAY_BIND_CIRCUIT_CANONICAL: &str = "halo2/pasta/ipa/ivm-overlay-bind";

fn is_legacy_ivm_overlay_bind_circuit(backend: &str, circuit_id: &str) -> bool {
    backend == crate::zk::ZK_BACKEND_HALO2_IPA
        && crate::zk::normalize_halo2_ipa_circuit_id(circuit_id)
            .as_deref()
            .is_some_and(|normalized| normalized == IVM_OVERLAY_BIND_CIRCUIT_CANONICAL)
}

fn validate_ivm_proved_queued_authorization(
    queued: &[crate::smartcontracts::ivm::host::QueuedInstruction],
    authority: &AccountId,
    runtime_context: &crate::executor::ContractRuntimeExecutionContext,
    authorization: &ContractEntrypointAuthorizationSnapshot,
) -> Result<(), OverlayBuildError> {
    let invalid = !authorization.is_root()
        || authorization.authority != *authority
        || queued.iter().any(|queued| {
            queued.authority != runtime_context.contract_subject
                || queued.entrypoint_authorization.as_ref() != Some(authorization)
                || queued
                    .contract_runtime_context
                    .as_ref()
                    .is_none_or(|context| {
                        context.contract_subject != runtime_context.contract_subject
                            || context.contract_address != runtime_context.contract_address
                            || context.contract_alias != runtime_context.contract_alias
                            || context.entrypoint != runtime_context.entrypoint
                    })
        });
    if invalid {
        return Err(OverlayBuildError::ZkProof(
            "Executable::IvmProved ABI V1 can preserve only exact top-level authorization for queued host writes; nested or mismatched contexts are forbidden"
                .to_owned(),
        ));
    }
    Ok(())
}

pub(crate) fn validate_ivm_proved_durable_authorizations(
    world: &impl WorldReadOnly,
    durable_state_overlay: &BTreeMap<StatePath, Option<Vec<u8>>>,
    durable_state_authorizations: &BTreeMap<
        StatePath,
        Option<ContractEntrypointAuthorizationSnapshot>,
    >,
    root_authorization: &ContractEntrypointAuthorizationSnapshot,
) -> Result<(), ValidationFail> {
    if durable_state_overlay.len() != durable_state_authorizations.len()
        || !durable_state_overlay
            .keys()
            .eq(durable_state_authorizations.keys())
    {
        return Err(ValidationFail::InternalError(
            "Executable::IvmProved replay produced structurally inconsistent durable-state authorization metadata"
                .to_owned(),
        ));
    }
    for (path, authorization) in durable_state_authorizations {
        let authorization = authorization.as_ref().ok_or_else(|| {
            ValidationFail::NotPermitted(format!(
                "Executable::IvmProved durable state path `{path}` is missing its contract authorization snapshot"
            ))
        })?;
        if !authorization.descends_from(root_authorization) {
            return Err(ValidationFail::NotPermitted(format!(
                "Executable::IvmProved durable state path `{path}` does not retain the root invocation chain"
            )));
        }
        if !authorization.owns_durable_state_path(path) {
            return Err(ValidationFail::NotPermitted(format!(
                "Executable::IvmProved durable state path `{path}` does not belong to its contract authorization snapshot"
            )));
        }
        authorization.validate(world)?;
    }
    Ok(())
}

fn replay_ivm_proved_overlay<R>(
    state_ro: &R,
    tx: &SignedTransaction,
    summary: &ProgramSummary,
    gas_limit: u64,
    overlay_hash: Hash,
) -> Result<IvmProvedReplay, OverlayBuildError>
where
    R: StateReadOnly + QueryStateSource,
{
    let (contract_call_context, contract_runtime_context, entrypoint_authorization) =
        authorize_and_prepare_raw_contract_dispatch(state_ro, tx, summary, gas_limit)?;
    let mut vm = summary
        .checkout_runtime(gas_limit, smart_contract_heap_limit(state_ro))
        .map_err(OverlayBuildError::IvmLoad)?;
    vm.set_zk_trace_enabled(true);
    let accounts = state_ro.accounts_snapshot();
    let mut host =
        crate::smartcontracts::ivm::host::CoreHostImpl::with_accounts_and_argument_record(
            tx.authority().clone(),
            Arc::clone(&accounts),
            contract_call_context.argument_record.clone(),
        );
    let amx_analysis = ivm::analysis::analyze_prepared(summary.prepared_contract());
    host.set_output_limits_from_parameters(state_ro.world().parameters().smart_contract());
    host.set_prepared_contract_cache(summary.prepared_contract_cache());
    host.set_amx_analysis(amx_analysis);
    let amx_limits =
        crate::smartcontracts::ivm::host::CoreHost::amx_limits_from_config(state_ro.pipeline());
    host.set_amx_limits(amx_limits);
    host.hydrate_axt_state(state_ro)?;
    host.set_public_inputs_from_parameters(state_ro.world().parameters());
    host.set_vrf_epoch_seeds_from_world(state_ro.world());
    host.set_query_state(state_ro);
    host.set_contract_runtime_context(Some(contract_runtime_context.clone()));
    host.set_contract_entrypoint_authorization(Some(entrypoint_authorization.clone()));
    host.enable_sccp_recording_for_ivm_proved_execution()
        .map_err(OverlayBuildError::IvmRun)?;
    host.set_bound_contract_records_by_subject_snapshot(
        code::snapshot_bound_contract_records_by_subject(state_ro),
    );
    apply_streaming_metadata(
        &mut host,
        resolve_streaming_metadata(state_ro, tx.authority()),
    );
    #[cfg(feature = "telemetry")]
    host.set_telemetry(state_ro.metrics().clone());
    host.set_crypto_config(state_ro.crypto());
    host.set_zk_config(state_ro.zk());
    host.set_chain_id(state_ro.chain_id());
    host.set_zk_snapshots_from_world(state_ro.world(), state_ro.zk())
        .map_err(OverlayBuildError::IvmRun)?;
    host = host.with_access_logging();
    begin_overlay_access_log(&mut host, true)?;
    vm.set_gas_limit(gas_limit);
    apply_contract_call_execution_context(&mut vm, Some(&contract_call_context))?;
    run_vm_with_host(&mut vm, &mut host)?;
    let access_log = finish_overlay_access_log(&mut host, true)?;
    let gas_used = gas_limit.saturating_sub(vm.remaining_gas());
    let trace_bundle = build_ivm_trace_bundle(&vm);
    let trace_hash = expected_ivm_trace_hash(&trace_bundle)?;
    let events_commitment =
        expected_ivm_events_commitment(summary.code_hash, overlay_hash, trace_hash);
    let queued = host.drain_queued_instructions_with_contract_runtime_context(Some(
        contract_runtime_context.clone(),
    ));
    let (durable_state_overlay, durable_state_authorizations) =
        host.drain_durable_state_overlay_with_authorizations();
    let completed_axt = host.drain_completed_axt_states();
    validate_ivm_proved_durable_authorizations(
        state_ro.world(),
        &durable_state_overlay,
        &durable_state_authorizations,
        &entrypoint_authorization,
    )
    .map_err(|error| {
        OverlayBuildError::ZkProof(format!(
            "Executable::IvmProved replay produced invalid durable-state authorization metadata: {error}"
        ))
    })?;
    validate_ivm_proved_queued_authorization(
        &queued,
        tx.authority(),
        &contract_runtime_context,
        &entrypoint_authorization,
    )?;
    let mut queued_instructions = queued
        .iter()
        .map(|queued| queued.instruction.clone())
        .collect::<Vec<_>>();
    let mut execution_contexts = queued
        .into_iter()
        .map(|queued| OverlayInstructionExecutionContext {
            authority: queued.authority,
            contract_runtime_context: queued.contract_runtime_context,
            entrypoint_authorization: queued.entrypoint_authorization,
        })
        .collect::<Vec<_>>();
    prune_redundant_contract_ops_with_metadata(
        state_ro,
        &mut queued_instructions,
        Some(&mut execution_contexts),
    );
    let queued = queued_instructions
        .into_iter()
        .zip(execution_contexts)
        .map(
            |(instruction, context)| crate::smartcontracts::ivm::host::QueuedInstruction {
                instruction,
                authority: context.authority,
                contract_runtime_context: context.contract_runtime_context,
                entrypoint_authorization: context.entrypoint_authorization,
            },
        )
        .collect();
    Ok(IvmProvedReplay {
        queued,
        completed_axt,
        durable_state_overlay,
        durable_state_authorizations,
        access_log,
        events_commitment,
        gas_used,
        trace_hash,
    })
}

#[derive(Debug)]
pub(crate) struct IvmProvedReplay {
    pub(crate) queued: Vec<crate::smartcontracts::ivm::host::QueuedInstruction>,
    pub(crate) completed_axt: Vec<ivm::axt::HostAxtState>,
    pub(crate) durable_state_overlay: BTreeMap<StatePath, Option<Vec<u8>>>,
    pub(crate) durable_state_authorizations:
        BTreeMap<StatePath, Option<ContractEntrypointAuthorizationSnapshot>>,
    pub(crate) access_log: Option<ivm::host::AccessLog>,
    pub(crate) events_commitment: Hash,
    pub(crate) gas_used: u64,
    pub(crate) trace_hash: Hash,
}

fn decode_ivm_proved_open_envelope(
    bytes: &[u8],
) -> Result<ZkOpenVerifyEnvelope, OverlayBuildError> {
    norito::decode_canonical(bytes)
        .map_err(|_| OverlayBuildError::ZkProof("malformed OpenVerifyEnvelope".to_owned()))
}

fn decode_ivm_proved_stark_open_proof(
    bytes: &[u8],
) -> Result<StarkFriOpenProofV1, OverlayBuildError> {
    norito::decode_canonical(bytes)
        .map_err(|_| OverlayBuildError::ZkProof("malformed STARK open proof".to_owned()))
}

pub(crate) fn verify_ivm_proved_execution<R>(
    state_ro: &R,
    tx: &SignedTransaction,
    proved: &iroha_data_model::transaction::IvmProved,
    summary: &ProgramSummary,
) -> Result<IvmProvedReplay, OverlayBuildError>
where
    R: StateReadOnly + QueryStateSource,
{
    if summary.metadata.mode & ivm::ivm_mode::ZK == 0 {
        return Err(OverlayBuildError::ZkProof(
            "Executable::IvmProved requires IVM ZK mode bit (mode & ZK != 0)".to_owned(),
        ));
    }
    let tx_gas_limit = require_tx_gas_limit(tx)?;
    let _ = authorize_and_prepare_raw_contract_dispatch(state_ro, tx, summary, tx_gas_limit)?;

    let attachments = tx
        .attachments()
        .ok_or_else(|| OverlayBuildError::ZkProof("missing proof attachments".to_owned()))?;
    let list = attachments.as_slice();
    if list.len() != 1 {
        return Err(OverlayBuildError::ZkProof(
            "Executable::IvmProved expects exactly one proof attachment".to_owned(),
        ));
    }
    let attachment = &list[0];
    if attachment.backend != attachment.proof.backend {
        return Err(OverlayBuildError::ZkProof(
            "proof attachment backend mismatch".to_owned(),
        ));
    }
    if attachment.backend != attachment.vk_ref.backend {
        return Err(OverlayBuildError::ZkProof(
            "proof attachment verifier-key backend mismatch".to_owned(),
        ));
    }
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum IvmProvedBackendKind {
        Halo2Ipa,
        StarkFriV1,
    }
    let backend_kind = if attachment.backend.as_str() == crate::zk::ZK_BACKEND_HALO2_IPA {
        IvmProvedBackendKind::Halo2Ipa
    } else if crate::zk::is_stark_fri_v1_backend(attachment.backend.as_str()) {
        IvmProvedBackendKind::StarkFriV1
    } else {
        return Err(OverlayBuildError::ZkProof(
            "unsupported backend for Executable::IvmProved (expected halo2/ipa or stark/fri)"
                .to_owned(),
        ));
    };

    // Require VK references for governance-controlled circuit selection.
    let vk_id: &VerifyingKeyId = &attachment.vk_ref;

    let vk_record = state_ro
        .world()
        .verifying_keys()
        .get(vk_id)
        .ok_or_else(|| {
            OverlayBuildError::ZkProof(format!(
                "verifying key not found: {}::{}",
                vk_id.backend, vk_id.name
            ))
        })?;

    let execution_height = u64::try_from(state_ro.height())
        .ok()
        .and_then(|height| height.checked_add(1))
        .ok_or_else(|| {
            OverlayBuildError::ZkProof(
                "execution height overflow while resolving verifier-key policy".to_owned(),
            )
        })?;
    if !vk_record.is_active_at(execution_height) {
        return Err(OverlayBuildError::ZkProof(
            "verifying key is not active at the execution height".to_owned(),
        ));
    }
    let expected_record_backend = crate::zk::verifier_backend_registry_tag_v1(
        attachment.backend.as_str(),
    )
    .ok_or_else(|| {
        OverlayBuildError::ZkProof(
            "proof attachment backend is not admitted by the native verifier registry".to_owned(),
        )
    })?;
    if vk_record.backend != expected_record_backend {
        return Err(OverlayBuildError::ZkProof(
            "verifying key backend tag mismatch".to_owned(),
        ));
    }
    let gas_schedule_id = vk_record.gas_schedule_id.as_deref().ok_or_else(|| {
        OverlayBuildError::ZkProof("verifying key missing gas_schedule_id".to_owned())
    })?;
    let governed_max_proof_bytes = usize::try_from(vk_record.max_proof_bytes).unwrap_or(usize::MAX);
    if governed_max_proof_bytes == 0 {
        return Err(OverlayBuildError::ZkProof(
            "verifying key missing a governed max_proof_bytes limit".to_owned(),
        ));
    }
    let proof_len = attachment.proof.bytes.len();
    if proof_len > governed_max_proof_bytes {
        return Err(OverlayBuildError::ZkProof(
            "proof exceeds verifying key max_proof_bytes".to_owned(),
        ));
    }
    let circuit_key = (vk_record.circuit_id.clone(), vk_record.version);
    match state_ro
        .world()
        .verifying_keys_by_circuit()
        .get(&circuit_key)
    {
        Some(mapped) if mapped == vk_id => {}
        _ => {
            return Err(OverlayBuildError::ZkProof(
                "verifying key circuit/version not active".to_owned(),
            ));
        }
    }

    let vk_box = vk_record
        .key
        .as_ref()
        .ok_or_else(|| OverlayBuildError::ZkProof("verifying key bytes missing".to_owned()))?;
    let computed_commitment = crate::zk::hash_vk(vk_box);
    if vk_record.commitment != computed_commitment {
        return Err(OverlayBuildError::ZkProof(
            "verifying key commitment mismatch".to_owned(),
        ));
    }
    if vk_box.backend != attachment.backend {
        return Err(OverlayBuildError::ZkProof(
            "verifying key backend mismatch".to_owned(),
        ));
    }

    // Decode and sanity-check the OpenVerifyEnvelope carried in the proof box.
    let env = decode_ivm_proved_open_envelope(&attachment.proof.bytes)?;
    env.validate_with_bounds(ZkOpenVerifyEnvelopeBounds {
        max_proof_bytes: governed_max_proof_bytes,
        ..ZkOpenVerifyEnvelopeBounds::default()
    })
    .map_err(|err| OverlayBuildError::ZkProof(format!("invalid OpenVerifyEnvelope: {err}")))?;
    match backend_kind {
        IvmProvedBackendKind::Halo2Ipa => {
            if env.backend != ZkBackendTag::Halo2IpaPasta {
                return Err(OverlayBuildError::ZkProof(
                    "unsupported OpenVerifyEnvelope backend tag for IvmProved".to_owned(),
                ));
            }
        }
        IvmProvedBackendKind::StarkFriV1 => {
            if env.backend != ZkBackendTag::Stark {
                return Err(OverlayBuildError::ZkProof(
                    "unsupported OpenVerifyEnvelope backend tag for IvmProved".to_owned(),
                ));
            }
        }
    }
    if !circuit_id_matches(
        attachment.backend.as_str(),
        &vk_record.circuit_id,
        &env.circuit_id,
    ) {
        return Err(OverlayBuildError::ZkProof(
            "verifying key circuit mismatch".to_owned(),
        ));
    }
    if is_legacy_ivm_overlay_bind_circuit(attachment.backend.as_str(), &vk_record.circuit_id)
        || is_legacy_ivm_overlay_bind_circuit(attachment.backend.as_str(), &env.circuit_id)
    {
        return Err(OverlayBuildError::ZkProof(
            "Executable::IvmProved rejects `halo2/ipa:ivm-overlay-bind`: the binding-only stand-in circuit is no longer accepted; `ivm-execution-v1` proof attachments are required"
                .to_owned(),
        ));
    }
    if !circuit_id_matches(
        attachment.backend.as_str(),
        &vk_record.circuit_id,
        crate::zk::IVM_EXECUTION_V1_CIRCUIT_ID,
    ) {
        return Err(OverlayBuildError::ZkProof(
            "active verifying key is not governed for the canonical ivm-execution-v1 circuit"
                .to_owned(),
        ));
    }
    let expected_schema_hash = crate::zk::ivm_execution_public_inputs_schema_hash();
    if vk_record.public_inputs_schema_hash != expected_schema_hash {
        return Err(OverlayBuildError::ZkProof(
            "verifying key schema hash mismatch for ivm-execution-v1".to_owned(),
        ));
    }
    let observed_schema_hash: [u8; 32] = *Hash::new(&env.public_inputs).as_ref();
    if observed_schema_hash != expected_schema_hash {
        return Err(OverlayBuildError::ZkProof(
            "proof public input schema hash mismatch".to_owned(),
        ));
    }
    if env.vk_hash != vk_record.commitment {
        return Err(OverlayBuildError::ZkProof(
            "verifying key commitment mismatch".to_owned(),
        ));
    }
    let overlay_hash = {
        let bytes = norito::encode_canonical(&proved.overlay).map_err(|_| {
            OverlayBuildError::ZkProof("failed to encode proved overlay".to_owned())
        })?;
        Hash::new(&bytes)
    };
    let expected = expected_ivm_exec_public_inputs(
        summary.code_hash,
        overlay_hash,
        proved.events_commitment,
        proved.gas_policy_commitment,
    );
    let observed = match backend_kind {
        IvmProvedBackendKind::Halo2Ipa => {
            let instance_cols = crate::zk::extract_pasta_instance_columns_bytes(&env.proof_bytes)
                .ok_or_else(|| {
                OverlayBuildError::ZkProof("missing proof instances".to_owned())
            })?;
            extract_expected_single_row_columns(instance_cols).ok_or_else(|| {
                OverlayBuildError::ZkProof(
                    "expected instance columns layout: 1 row per column".to_owned(),
                )
            })?
        }
        IvmProvedBackendKind::StarkFriV1 => {
            let open = decode_ivm_proved_stark_open_proof(&env.proof_bytes)?;
            if open.version != 1 {
                return Err(OverlayBuildError::ZkProof(
                    "unsupported STARK open proof version".to_owned(),
                ));
            }
            extract_expected_single_row_columns(open.public_inputs).ok_or_else(|| {
                OverlayBuildError::ZkProof(
                    "expected instance columns layout: 1 row per column".to_owned(),
                )
            })?
        }
    };
    if observed != expected {
        return Err(OverlayBuildError::ZkProof(
            "proof public inputs do not match (code_hash, overlay_hash, events_commitment, gas_policy_commitment)"
                .to_owned(),
        ));
    }
    let verifier_guardrails = match backend_kind {
        IvmProvedBackendKind::Halo2Ipa => crate::zk::ZkVerifyGuardrails {
            halo2_enabled: true,
            halo2_max_envelope_bytes: governed_max_proof_bytes,
            halo2_max_proof_bytes: governed_max_proof_bytes,
            stark_enabled: false,
            stark_max_envelope_bytes: governed_max_proof_bytes,
            stark_max_proof_bytes: governed_max_proof_bytes,
        },
        IvmProvedBackendKind::StarkFriV1 => crate::zk::ZkVerifyGuardrails {
            halo2_enabled: false,
            halo2_max_envelope_bytes: governed_max_proof_bytes,
            halo2_max_proof_bytes: governed_max_proof_bytes,
            stark_enabled: true,
            stark_max_envelope_bytes: governed_max_proof_bytes,
            stark_max_proof_bytes: governed_max_proof_bytes,
        },
    };
    let report = crate::zk::verify_backend_with_timing_guardrails(
        attachment.backend.as_str(),
        &attachment.proof,
        Some(vk_box),
        verifier_guardrails,
    );
    if !report.ok {
        return Err(OverlayBuildError::ZkProof("proof rejected".to_owned()));
    }
    // ABI V1 replay is consensus validation; no node-local setting may bypass it.
    let replay = replay_ivm_proved_overlay(state_ro, tx, summary, tx_gas_limit, overlay_hash)?;
    if proved.events_commitment != replay.events_commitment {
        return Err(OverlayBuildError::IvmProvedReplay(
            "events commitment mismatch".to_owned(),
        ));
    }
    let expected_gas_policy_commitment = expected_ivm_gas_policy_commitment(
        summary.code_hash,
        overlay_hash,
        &vk_record.circuit_id,
        vk_record.version,
        gas_schedule_id,
        tx_gas_limit,
        replay.gas_used,
        replay.trace_hash,
    );
    if proved.gas_policy_commitment != expected_gas_policy_commitment {
        return Err(OverlayBuildError::IvmProvedReplay(
            "gas policy commitment mismatch".to_owned(),
        ));
    }

    let replay_overlay: Vec<_> = replay
        .queued
        .iter()
        .map(|queued| queued.instruction.clone())
        .collect();
    let mut provided_overlay: Vec<InstructionBox> = proved.overlay.iter().cloned().collect();
    prune_redundant_contract_ops(state_ro, &mut provided_overlay);
    if replay_overlay != provided_overlay {
        return Err(OverlayBuildError::IvmProvedReplay(
            "proved overlay does not match deterministic IVM replay".to_owned(),
        ));
    }

    Ok(replay)
}

struct BoundedSeekBuffer {
    cursor: Cursor<Vec<u8>>,
    max_bytes: usize,
}

impl BoundedSeekBuffer {
    fn new(max_bytes: usize) -> Self {
        Self {
            cursor: Cursor::new(Vec::new()),
            max_bytes,
        }
    }

    fn into_inner(self) -> Vec<u8> {
        self.cursor.into_inner()
    }
}

impl Write for BoundedSeekBuffer {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let position = usize::try_from(self.cursor.position()).unwrap_or(usize::MAX);
        let end = position
            .checked_add(bytes.len())
            .ok_or_else(|| std::io::Error::other("proved overlay length overflow"))?;
        if end > self.max_bytes {
            return Err(std::io::Error::other(
                "proved overlay exceeds transport limit",
            ));
        }
        self.cursor.write(bytes)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.cursor.flush()
    }
}

impl Seek for BoundedSeekBuffer {
    fn seek(&mut self, position: SeekFrom) -> std::io::Result<u64> {
        let next = self.cursor.seek(position)?;
        if usize::try_from(next).unwrap_or(usize::MAX) > self.max_bytes {
            return Err(std::io::Error::other(
                "proved overlay seek exceeds transport limit",
            ));
        }
        Ok(next)
    }
}

fn encode_proved_overlay_bounded<T: norito::NoritoSerialize>(
    value: &T,
    max_bytes: usize,
) -> Result<Vec<u8>, OverlayBuildError> {
    let mut writer = BoundedSeekBuffer::new(max_bytes);
    let _canonical_flags =
        norito::core::DecodeFlagsGuard::enter(norito::core::default_encode_flags());
    norito::core::to_writer_seek(&mut writer, value).map_err(|_| {
        OverlayBuildError::ZkProof(format!(
            "proved overlay exceeds the {max_bytes}-byte tooling transport limit"
        ))
    })?;
    Ok(writer.into_inner())
}

/// Execute an `Executable::Ivm` transaction in the local state view and derive the corresponding
/// [`iroha_data_model::transaction::IvmProved`] payload.
///
/// This helper is intended for Torii/operator tooling to construct the proved payload in a way
/// that matches node-side admission replay verification (`verify_ivm_proved_execution`).
///
/// Note: callers should treat `gas_used` as private; this function returns commitments only.
pub fn derive_ivm_proved_payload_from_ivm_execution<R>(
    state_ro: &R,
    tx: &SignedTransaction,
    vk_record: &iroha_data_model::proof::VerifyingKeyRecord,
) -> Result<iroha_data_model::transaction::IvmProved, OverlayBuildError>
where
    R: StateReadOnly + QueryStateSource,
{
    derive_ivm_proved_payload_from_ivm_execution_inner(
        state_ro,
        tx,
        &vk_record.circuit_id,
        vk_record.version,
        vk_record.gas_schedule_id.as_deref(),
        None,
    )
}

/// Bounded Torii/operator variant of [`derive_ivm_proved_payload_from_ivm_execution`].
///
/// Retained items and bytes remain bounded by the live on-chain smart-contract
/// parameters. `max_output_bytes` adds a stricter tooling transport cap and can
/// never widen the consensus budget.
pub fn derive_ivm_proved_payload_from_ivm_execution_bounded<R>(
    state_ro: &R,
    tx: &SignedTransaction,
    vk_record: &iroha_data_model::proof::VerifyingKeyRecord,
    max_output_bytes: usize,
) -> Result<iroha_data_model::transaction::IvmProved, OverlayBuildError>
where
    R: StateReadOnly + QueryStateSource,
{
    derive_ivm_proved_payload_from_ivm_execution_inner(
        state_ro,
        tx,
        &vk_record.circuit_id,
        vk_record.version,
        vk_record.gas_schedule_id.as_deref(),
        Some(max_output_bytes),
    )
}

/// Bounded tooling derivation using only the lightweight verifier policy
/// fields required to construct the gas-policy commitment.
///
/// This variant lets request handlers avoid cloning an optional multi-megabyte
/// inline verifying key merely to execute and derive an overlay.
pub fn derive_ivm_proved_payload_from_ivm_execution_bounded_with_vk_context<R>(
    state_ro: &R,
    tx: &SignedTransaction,
    circuit_id: &str,
    version: u32,
    gas_schedule_id: Option<&str>,
    max_output_bytes: usize,
) -> Result<iroha_data_model::transaction::IvmProved, OverlayBuildError>
where
    R: StateReadOnly + QueryStateSource,
{
    derive_ivm_proved_payload_from_ivm_execution_inner(
        state_ro,
        tx,
        circuit_id,
        version,
        gas_schedule_id,
        Some(max_output_bytes),
    )
}

fn derive_ivm_proved_payload_from_ivm_execution_inner<R>(
    state_ro: &R,
    tx: &SignedTransaction,
    circuit_id: &str,
    version: u32,
    gas_schedule_id: Option<&str>,
    max_output_bytes: Option<usize>,
) -> Result<iroha_data_model::transaction::IvmProved, OverlayBuildError>
where
    R: StateReadOnly + QueryStateSource,
{
    let bytecode = match tx.instructions() {
        Executable::Ivm(bytecode) => bytecode.clone(),
        other => {
            return Err(OverlayBuildError::ZkProof(format!(
                "expected Executable::Ivm for proved derivation, got {other:?}"
            )));
        }
    };

    let gas_limit = require_tx_gas_limit(tx)?;

    let mut ivm_cache = crate::smartcontracts::ivm::cache::IvmCache::new();
    let summary = ivm_cache
        .summarize_program(bytecode.as_ref())
        .map_err(map_program_summary_error)?;
    let meta = summary.metadata.clone();
    validate_header_policy(&meta).map_err(OverlayBuildError::HeaderPolicy)?;

    let wants_zk = meta.mode & ivm::ivm_mode::ZK != 0;
    if !wants_zk {
        return Err(OverlayBuildError::ZkProof(
            "ivm proved derivation requires IVM ZK mode bit (mode & ZK != 0)".to_owned(),
        ));
    }
    if wants_zk && !(state_ro.zk().halo2.enabled || state_ro.zk().stark.enabled) {
        return Err(OverlayBuildError::HeaderPolicy(
            IvmAdmissionError::UnsupportedFeatureBits(ivm::ivm_mode::ZK),
        ));
    }

    enforce_pre_execution_policy(state_ro.pipeline().ivm_max_cycles_upper_bound, &meta)?;
    validate_contract_binding(state_ro, tx, &summary)?;
    // Proved executions do not support implicit manifest registration append.
    enforce_manifest_is_pre_registered(state_ro, tx, summary.code_hash)?;

    let gas_schedule_id = gas_schedule_id.ok_or_else(|| {
        OverlayBuildError::ZkProof("verifying key missing gas_schedule_id".to_owned())
    })?;

    let amx_analysis = ivm_cache
        .analyze_program(&summary, bytecode.as_ref())
        .map_err(map_program_analysis_error)?;
    let (contract_call_context, contract_runtime_context, entrypoint_authorization) =
        authorize_and_prepare_raw_contract_dispatch(state_ro, tx, &summary, gas_limit)?;
    let mut vm = summary
        .checkout_runtime(gas_limit, smart_contract_heap_limit(state_ro))
        .map_err(OverlayBuildError::IvmLoad)?;
    vm.set_zk_trace_enabled(true);

    let accounts = state_ro.accounts_snapshot();
    let streaming_meta = resolve_streaming_metadata(state_ro, tx.authority());
    let mut host =
        crate::smartcontracts::ivm::host::CoreHostImpl::with_accounts_and_argument_record(
            tx.authority().clone(),
            Arc::clone(&accounts),
            contract_call_context.argument_record.clone(),
        );
    host.set_output_limits_from_parameters(state_ro.world().parameters().smart_contract());
    host.set_prepared_contract_cache(summary.prepared_contract_cache());
    if let Some(max_output_bytes) = max_output_bytes {
        host.restrict_output_limits(HostOutputLimits::new(
            u64::MAX,
            u64::try_from(max_output_bytes).unwrap_or(u64::MAX),
        ));
    }
    host.set_amx_analysis(amx_analysis);
    let amx_limits =
        crate::smartcontracts::ivm::host::CoreHost::amx_limits_from_config(state_ro.pipeline());
    host.set_amx_limits(amx_limits);
    host.hydrate_axt_state(state_ro)?;
    host.set_public_inputs_from_parameters(state_ro.world().parameters());
    host.set_vrf_epoch_seeds_from_world(state_ro.world());
    host.set_query_state(state_ro);
    host.set_contract_runtime_context(Some(contract_runtime_context.clone()));
    host.set_contract_entrypoint_authorization(Some(entrypoint_authorization.clone()));
    host.enable_sccp_recording_for_ivm_proved_execution()
        .map_err(OverlayBuildError::IvmRun)?;
    host.set_bound_contract_records_by_subject_snapshot(
        code::snapshot_bound_contract_records_by_subject(state_ro),
    );
    apply_streaming_metadata(&mut host, streaming_meta);
    #[cfg(feature = "telemetry")]
    host.set_telemetry(state_ro.metrics().clone());
    host.set_crypto_config(state_ro.crypto());
    host.set_zk_config(state_ro.zk());
    host.set_chain_id(state_ro.chain_id());
    host.set_zk_snapshots_from_world(state_ro.world(), state_ro.zk())
        .map_err(OverlayBuildError::IvmRun)?;

    vm.set_gas_limit(gas_limit);
    vm.set_zk_trace_enabled(true);
    apply_contract_call_execution_context(&mut vm, Some(&contract_call_context))?;
    let run_result = run_vm_with_host(&mut vm, &mut host);
    if let Some(violation) = host.output_budget_violation() {
        return Err(OverlayBuildError::ZkProof(format!(
            "IVM tooling output budget exceeded before retention: {violation:?}"
        )));
    }
    run_result?;

    let gas_used = gas_limit.saturating_sub(vm.remaining_gas());
    let trace_bundle = build_ivm_trace_bundle(&vm);
    let trace_hash = expected_ivm_trace_hash(&trace_bundle)?;

    let queued = host.drain_queued_instructions_with_contract_runtime_context(Some(
        contract_runtime_context.clone(),
    ));
    let (durable_state_overlay, durable_state_authorizations) =
        host.drain_durable_state_overlay_with_authorizations();
    validate_ivm_proved_durable_authorizations(
        state_ro.world(),
        &durable_state_overlay,
        &durable_state_authorizations,
        &entrypoint_authorization,
    )
    .map_err(|error| {
        OverlayBuildError::ZkProof(format!(
            "proved payload derivation produced invalid durable-state authorization metadata: {error}"
        ))
    })?;
    validate_ivm_proved_queued_authorization(
        &queued,
        tx.authority(),
        &contract_runtime_context,
        &entrypoint_authorization,
    )?;
    let mut queued = queued
        .into_iter()
        .map(|queued| queued.instruction)
        .collect::<Vec<_>>();
    prune_redundant_contract_ops(state_ro, &mut queued);
    let overlay: iroha_primitives::const_vec::ConstVec<InstructionBox> = queued.into();

    let overlay_hash = {
        let bytes = if let Some(max_output_bytes) = max_output_bytes {
            encode_proved_overlay_bounded(&overlay, max_output_bytes)?
        } else {
            norito::encode_canonical(&overlay).map_err(|_| {
                OverlayBuildError::ZkProof("failed to encode proved overlay".to_owned())
            })?
        };
        Hash::new(&bytes)
    };

    let events_commitment =
        expected_ivm_events_commitment(summary.code_hash, overlay_hash, trace_hash);
    let gas_policy_commitment = expected_ivm_gas_policy_commitment(
        summary.code_hash,
        overlay_hash,
        circuit_id,
        version,
        gas_schedule_id,
        gas_limit,
        gas_used,
        trace_hash,
    );

    Ok(iroha_data_model::transaction::IvmProved {
        bytecode,
        overlay,
        events_commitment,
        gas_policy_commitment,
    })
}
