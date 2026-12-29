//! Minimal core host shim validating pointer-ABI TLVs for representative syscalls.
//!
//! This host does not execute real ISI. It only validates the pointer-ABI
//! arguments and returns success. It is intended for end-to-end tests that
//! exercise TLV validation from VM bytecode through host dispatch.

use std::{collections::BTreeMap, num::NonZeroU64, sync::Arc};

#[cfg(test)]
use std::str::FromStr;

#[cfg(test)]
use std::sync::atomic::{AtomicU64, Ordering};

use iroha_crypto::{
    Hash as IrohaHash, Sm3Digest,
    blake2::{
        Blake2bVar,
        digest::{Update as Blake2Update, VariableOutput},
    },
};
use iroha_data_model::{
    account::AccountId,
    isi::transfer::TransferAssetBatch,
    nexus::{AxtPolicyEntry, AxtPolicySnapshot, AxtPolicySnapshotValidationError, DataSpaceId},
    prelude::Name,
    state_path::StatePath,
};
#[cfg(test)]
use iroha_primitives::numeric::{Numeric, Quantity};
use iroha_primitives::{json::Json, numeric_abi::QuantityValueV1};
use ivm_abi::codec::{decode_canonical_norito, encode_canonical_norito};
use norito::{decode_from_bytes, json as njson};
use sha2::{Digest as Sha2Digest, Sha256};
use sha3_hash::{Digest as Sha3Digest, Keccak256, Sha3_256};

use crate::{
    VMError,
    axt::{self, AxtPolicy},
    gas,
    host::{
        AccessLog, IVMHost, TLV_ENVELOPE_OVERHEAD, canonical_state_map_key_at,
        canonical_typed_state_map_path, checked_state_keys_limit, common_syscall_gas_quote,
        conservative_syscall_gas_quote, debug_log_gas, is_sm_syscall,
        preflight_reserved_state_keys_page, preflight_reserved_syscall_gas,
        quote_canonical_state_map_path_lengths, quote_tlv_payload_len_at,
        require_host_syscall_metering_spec, reserve_available_syscall_gas_at_least,
        validate_declared_state_map_base, validate_declared_state_map_key,
    },
    ivm::IVM,
    memory::Memory,
    mock_wsv::{MockWorldStateView, SpaceDirectoryAxtPolicy},
    parallel::StateUpdate,
    pointer_abi::{self, PointerType},
    schema_registry::{DefaultRegistry, SchemaRegistry},
    state_overlay::{DurableStateOverlay, DurableStateSnapshot},
    syscalls,
};

const HASH_GAS_BASE: u64 = gas::HOST_BYTE_GAS_BASE;
const HASH_GAS_PER_BYTE: u64 = gas::SYSCALL_GAS_PER_BYTE;
const AXT_GAS_BASE: u64 = gas::HOST_BYTE_GAS_BASE;
const AXT_GAS_PER_BYTE: u64 = gas::SYSCALL_GAS_PER_BYTE;
const DEBUG_GAS: u64 = gas::HOST_DEBUG_GAS_BASE;
const JSON_GAS_BASE: u64 = gas::HOST_BYTE_GAS_BASE;
const JSON_GAS_PER_BYTE: u64 = gas::SYSCALL_GAS_PER_BYTE;
const INPUT_PUBLISH_GAS_BASE: u64 = gas::HOST_BYTE_GAS_BASE;
const INPUT_PUBLISH_GAS_PER_BYTE: u64 = gas::SYSCALL_GAS_PER_BYTE;
const MUTATION_GAS: u64 = gas::HOST_BYTE_GAS_BASE;
const MUTATION_GAS_PER_BYTE: u64 = gas::SYSCALL_GAS_PER_BYTE;
const NAME_DECODE_GAS_BASE: u64 = gas::HOST_BYTE_GAS_BASE;
const NAME_DECODE_GAS_PER_BYTE: u64 = gas::SYSCALL_GAS_PER_BYTE;
const NUMERIC_GAS: u64 = gas::HOST_BYTE_GAS_BASE;
const PATH_GAS_BASE: u64 = gas::HOST_BYTE_GAS_BASE;
const PATH_GAS_PER_BYTE: u64 = gas::SYSCALL_GAS_PER_BYTE;
const POINTER_GAS_BASE: u64 = gas::HOST_BYTE_GAS_BASE;
const POINTER_GAS_PER_BYTE: u64 = gas::SYSCALL_GAS_PER_BYTE;
const SCHEMA_GAS_BASE: u64 = gas::HOST_SCHEMA_GAS_BASE;
const SCHEMA_GAS_PER_BYTE: u64 = gas::SYSCALL_GAS_PER_BYTE;
const STATE_QUERY_GAS_BASE: u64 = gas::STATE_QUERY_GAS_BASE;
const SYSVAR_GAS_BASE: u64 = gas::HOST_BYTE_GAS_BASE;
const SYSVAR_GAS_PER_BYTE: u64 = gas::SYSCALL_GAS_PER_BYTE;
const TLV_EQ_GAS_BASE: u64 = gas::HOST_BYTE_GAS_BASE;
const TLV_EQ_GAS_PER_BYTE: u64 = gas::SYSCALL_GAS_PER_BYTE;
const TLV_LEN_GAS_BASE: u64 = gas::HOST_BYTE_GAS_BASE;
const TLV_LEN_GAS_PER_BYTE: u64 = gas::SYSCALL_GAS_PER_BYTE;
const VERIFY_GAS_BASE: u64 = gas::HOST_VERIFY_GAS_BASE;
const VERIFY_GAS_PER_BYTE: u64 = gas::SYSCALL_GAS_PER_BYTE;

#[derive(Clone, Debug, PartialEq, Eq)]
struct CachedProofEntry {
    digest: [u8; 32],
    expiry_slot: Option<u64>,
    verified_slot: u64,
    manifest_root: Option<[u8; 32]>,
    valid: bool,
}

#[allow(dead_code)]
impl CachedProofEntry {
    fn is_applicable_for_slot(&self, slot: Option<u64>, manifest_root: Option<[u8; 32]>) -> bool {
        if manifest_root.is_some() && manifest_root != self.manifest_root {
            return false;
        }
        let slot = slot.unwrap_or(0);
        if let Some(expiry) = self.expiry_slot
            && slot > 0
            && slot > expiry
        {
            return false;
        }
        slot == 0 || self.verified_slot == 0 || self.verified_slot == slot
    }
}

#[derive(Clone)]
pub struct CoreHost {
    // Simple in-memory state for STATE_{GET,SET,DEL} syscalls keyed by path.
    state: DurableStateOverlay,
    schema: Arc<dyn SchemaRegistry + Send + Sync>,
    axt_state: Option<axt::HostAxtState>,
    axt_policy: Arc<dyn AxtPolicy>,
    axt_policy_snapshot: Option<AxtPolicySnapshot>,
    axt_proof_cache: BTreeMap<DataSpaceId, CachedProofEntry>,
    axt_proof_cache_slot: Option<u64>,
    slot_length_ms: NonZeroU64,
    max_clock_skew_ms: u64,
    axt_active: bool,
    fastpq_batch_active: bool,
    fastpq_batch_has_entries: bool,
    sm_enabled: bool,
    current_time_ms: u64,
    access_log: AccessLog,
    #[cfg(test)]
    state_scan_examined: Arc<AtomicU64>,
}

#[derive(Clone)]
struct CoreHostSnapshot {
    state: DurableStateSnapshot,
    axt_state: Option<axt::HostAxtState>,
    axt_policy: Arc<dyn AxtPolicy>,
    axt_policy_snapshot: Option<AxtPolicySnapshot>,
    axt_proof_cache: BTreeMap<DataSpaceId, CachedProofEntry>,
    axt_proof_cache_slot: Option<u64>,
    slot_length_ms: NonZeroU64,
    max_clock_skew_ms: u64,
    axt_active: bool,
    fastpq_batch_active: bool,
    fastpq_batch_has_entries: bool,
    sm_enabled: bool,
    current_time_ms: u64,
    access_log: AccessLog,
}

impl CoreHost {
    pub fn new() -> Self {
        Self {
            state: DurableStateOverlay::in_memory(),
            schema: Arc::new(DefaultRegistry::new()),
            axt_state: None,
            axt_policy: Arc::new(axt::AllowAllAxtPolicy),
            axt_policy_snapshot: None,
            axt_proof_cache: BTreeMap::new(),
            axt_proof_cache_slot: None,
            slot_length_ms: NonZeroU64::new(1).expect("slot length must be non-zero"),
            max_clock_skew_ms: 0,
            axt_active: false,
            fastpq_batch_active: false,
            fastpq_batch_has_entries: false,
            sm_enabled: false,
            current_time_ms: 0,
            access_log: AccessLog::default(),
            #[cfg(test)]
            state_scan_examined: Arc::new(AtomicU64::new(0)),
        }
    }

    /// Construct a CoreHost with a specific schema registry implementation.
    pub fn new_with_registry(reg: Box<dyn SchemaRegistry + Send + Sync>) -> Self {
        Self {
            state: DurableStateOverlay::in_memory(),
            schema: Arc::from(reg),
            axt_state: None,
            axt_policy: Arc::new(axt::AllowAllAxtPolicy),
            axt_policy_snapshot: None,
            axt_proof_cache: BTreeMap::new(),
            axt_proof_cache_slot: None,
            slot_length_ms: NonZeroU64::new(1).expect("slot length must be non-zero"),
            max_clock_skew_ms: 0,
            axt_active: false,
            fastpq_batch_active: false,
            fastpq_batch_has_entries: false,
            sm_enabled: false,
            current_time_ms: 0,
            access_log: AccessLog::default(),
            #[cfg(test)]
            state_scan_examined: Arc::new(AtomicU64::new(0)),
        }
    }

    /// Override the AXT policy used by this host.
    pub fn with_axt_policy(mut self, policy: Arc<dyn AxtPolicy>) -> Self {
        self.axt_policy = policy;
        self.axt_policy_snapshot = None;
        self.axt_proof_cache.clear();
        self.axt_proof_cache_slot = None;
        self
    }

    /// Override the slot length and clock-skew tolerance used for AXT expiry checks.
    ///
    /// # Errors
    ///
    /// Returns [`AxtPolicySnapshotValidationError`] when a previously installed
    /// snapshot is no longer canonical.
    pub fn with_axt_timing(
        mut self,
        slot_length_ms: NonZeroU64,
        max_clock_skew_ms: u64,
    ) -> Result<Self, AxtPolicySnapshotValidationError> {
        let policy = self
            .axt_policy_snapshot
            .as_ref()
            .map(|snapshot| {
                SpaceDirectoryAxtPolicy::from_policy_snapshot_with_timing(
                    snapshot,
                    slot_length_ms,
                    max_clock_skew_ms,
                )
            })
            .transpose()?;
        self.slot_length_ms = slot_length_ms;
        self.max_clock_skew_ms = max_clock_skew_ms;
        if let Some(policy) = policy {
            self.axt_policy = Arc::new(policy);
            self.axt_proof_cache.clear();
            self.axt_proof_cache_slot = None;
        }
        Ok(self)
    }

    /// Install a Space Directory-backed AXT policy from a replicated snapshot.
    ///
    /// # Errors
    ///
    /// Returns [`AxtPolicySnapshotValidationError`] when the snapshot is not
    /// canonically ordered or its version does not bind its exact entries.
    pub fn with_axt_policy_snapshot(
        mut self,
        snapshot: &AxtPolicySnapshot,
    ) -> Result<Self, AxtPolicySnapshotValidationError> {
        self.axt_policy = Arc::new(SpaceDirectoryAxtPolicy::from_policy_snapshot_with_timing(
            snapshot,
            self.slot_length_ms,
            self.max_clock_skew_ms,
        )?);
        self.axt_policy_snapshot = Some(snapshot.clone());
        self.axt_proof_cache.clear();
        self.axt_proof_cache_slot = None;
        Ok(self)
    }

    /// Install an AXT policy derived from a [`MockWorldStateView`] snapshot and current slot.
    pub fn with_wsv_policy(mut self, wsv: &MockWorldStateView) -> Self {
        let slot_length_ms = wsv.slot_length_ms();
        let max_clock_skew_ms = wsv.max_clock_skew_ms();
        self.slot_length_ms = slot_length_ms;
        self.max_clock_skew_ms = max_clock_skew_ms;
        let snapshot = wsv.axt_policy_snapshot();
        let has_explicit_slot = snapshot.values().any(|policy| policy.current_slot != 0);
        let mut policy = SpaceDirectoryAxtPolicy::from_snapshot_with_timing(
            snapshot,
            slot_length_ms,
            max_clock_skew_ms,
        );
        if !has_explicit_slot {
            policy = policy.with_current_slot(wsv.current_slot());
        }
        self.axt_policy = Arc::new(policy);
        self.axt_policy_snapshot = Some(wsv.axt_policy_snapshot_model());
        self.axt_proof_cache.clear();
        self.axt_proof_cache_slot = None;
        self
    }

    pub fn axt_cached_proof_status(&self, dsid: DataSpaceId) -> Option<(bool, Option<[u8; 32]>)> {
        self.axt_proof_cache
            .get(&dsid)
            .map(|entry| (entry.valid, entry.manifest_root))
    }

    pub fn axt_recorded_proof_payload(&self, dsid: DataSpaceId) -> Option<Vec<u8>> {
        self.axt_state
            .as_ref()
            .and_then(|state| state.proofs().get(&dsid))
            .map(|blob| blob.payload.clone())
    }

    /// Insert a raw Norito payload into durable state. Intended for unit tests.
    pub fn insert_state_value<P: AsRef<str>, B: AsRef<[u8]>>(&mut self, path: P, value: B) {
        let path: StatePath = path.as_ref().parse().expect("canonical state path");
        self.state
            .set(&path, value.as_ref().to_vec())
            .expect("insert state value");
    }

    /// Return a copy of all durable state paths currently stored in the host.
    pub fn state_paths(&self) -> Vec<String> {
        let mut keys: Vec<String> = self
            .state
            .keys()
            .map(|path| path.as_ref().to_owned())
            .collect();
        keys.sort();
        keys
    }

    fn state_key_matches_prefix(key: &str, prefix: &str) -> bool {
        key == prefix
            || key
                .strip_prefix(prefix)
                .is_some_and(|suffix| suffix.starts_with('/'))
    }

    fn state_keys_page_with_prefix(
        &self,
        vm: &IVM,
        prefix: &StatePath,
        path_len: usize,
        offset: u64,
        limit: u64,
    ) -> Result<(Vec<StatePath>, u64, u64), VMError> {
        #[cfg(test)]
        self.state_scan_examined.store(0, Ordering::Relaxed);
        let prefix = prefix.as_ref();
        let take = checked_state_keys_limit(limit)?;
        let mut selected = Vec::new();
        let mut selected_element_bytes = 0_usize;
        let mut total = 0_u64;
        let mut scan_work_gas = u64::try_from(path_len).unwrap_or(u64::MAX);
        let mut response_tail_gas = crate::host::state_keys_prepare_minimum(path_len, limit)?
            .saturating_sub(crate::host::state_path_gas(path_len));
        for key in self.state.keys_with_text_prefix(prefix) {
            crate::host::preflight_reserved_state_scan_work_with_tail(
                vm,
                scan_work_gas,
                key.as_ref().len(),
                response_tail_gas,
            )?;
            crate::host::validate_state_path(key)?;
            #[cfg(test)]
            self.state_scan_examined.fetch_add(1, Ordering::Relaxed);
            scan_work_gas = scan_work_gas
                .saturating_add(1)
                .saturating_add(u64::try_from(key.as_ref().len()).unwrap_or(u64::MAX));
            if Self::state_key_matches_prefix(key.as_ref(), prefix) {
                if total >= offset && selected.len() < take {
                    let (next_elements, next_response_tail) =
                        crate::host::state_keys_response_tail_after_item(
                            selected.len(),
                            selected_element_bytes,
                            key.as_ref(),
                        )?;
                    preflight_reserved_syscall_gas(
                        vm,
                        STATE_QUERY_GAS_BASE
                            .saturating_add(scan_work_gas)
                            .saturating_add(u64::try_from(next_response_tail).unwrap_or(u64::MAX)),
                    )?;
                    selected_element_bytes = next_elements;
                    response_tail_gas = u64::try_from(next_response_tail).unwrap_or(u64::MAX);
                    selected.push(key.clone());
                }
                total = total.saturating_add(1);
            }
        }
        Ok((selected, total, scan_work_gas))
    }

    /// Borrow the raw Norito payload stored under `path`, if present.
    pub fn state_bytes(&self, path: &str) -> Option<Vec<u8>> {
        let path: StatePath = path.parse().ok()?;
        self.state
            .value_payload_ref(&path)
            .ok()
            .flatten()
            .map(<[u8]>::to_vec)
    }

    fn log_read_key(&mut self, key: &str) {
        self.access_log.read_keys.insert(key.to_string());
    }

    fn log_write_key(&mut self, key: &str) {
        self.access_log.write_keys.insert(key.to_string());
        self.access_log.state_writes.push(StateUpdate {
            key: key.to_string(),
            value: 1,
        });
    }

    fn decode_name_payload(&self, payload: &[u8]) -> Result<Name, VMError> {
        decode_canonical_norito(payload).map_err(|_| VMError::DecodeError)
    }

    fn decode_state_path_tlv(&self, vm: &IVM, pointer: u64) -> Result<(StatePath, usize), VMError> {
        if pointer == 0 {
            return Err(VMError::NoritoInvalid);
        }
        let tlv = self.decode_tlv(vm, pointer, PointerType::NoritoBytes)?;
        let path_len = tlv.payload.len();
        if path_len > syscalls::STATE_MAX_PATH_FRAME_BYTES {
            return Err(VMError::NoritoInvalid);
        }
        let path: StatePath =
            decode_canonical_norito(tlv.payload).map_err(|_| VMError::DecodeError)?;
        crate::host::validate_state_path(&path)?;
        crate::host::validate_declared_state_path(vm, &path)?;
        Ok((path, path_len))
    }

    fn decode_state_scan_path_tlv(
        &self,
        vm: &IVM,
        pointer: u64,
    ) -> Result<(StatePath, usize), VMError> {
        if pointer == 0 {
            return Err(VMError::NoritoInvalid);
        }
        let tlv = self.decode_tlv(vm, pointer, PointerType::NoritoBytes)?;
        let path_len = tlv.payload.len();
        if path_len > syscalls::STATE_MAX_PATH_FRAME_BYTES {
            return Err(VMError::NoritoInvalid);
        }
        let path: StatePath =
            decode_canonical_norito(tlv.payload).map_err(|_| VMError::DecodeError)?;
        crate::host::validate_state_path(&path)?;
        crate::host::validate_declared_state_scan_path(vm, &path)?;
        Ok((path, path_len))
    }

    fn policy_entry_for(&self, dsid: DataSpaceId) -> Option<AxtPolicyEntry> {
        self.axt_policy_snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.entries.iter().find(|entry| entry.dsid == dsid))
            .map(|binding| binding.policy)
    }

    fn reset_axt_proof_cache_for_slot(&mut self, slot: Option<u64>) {
        let slot = slot.filter(|value| *value > 0);
        let should_clear = match (self.axt_proof_cache_slot, slot) {
            (Some(prev), Some(next)) => prev != next,
            (Some(_), None) => true,
            _ => false,
        };
        if should_clear {
            self.axt_proof_cache.clear();
        }
        self.axt_proof_cache_slot = slot;
    }

    fn axt_expiry_slot_with_skew(&self, expiry_slot: u64, override_ms: Option<u32>) -> u64 {
        axt::expiry_slot_with_skew(
            expiry_slot,
            self.slot_length_ms,
            self.max_clock_skew_ms,
            override_ms,
        )
    }

    fn max_policy_slot(&self) -> Option<u64> {
        self.axt_policy_snapshot.as_ref().and_then(|snapshot| {
            snapshot
                .entries
                .iter()
                .map(|binding| binding.policy.current_slot)
                .filter(|slot| *slot > 0)
                .max()
        })
    }

    fn cache_proof_entry(
        &mut self,
        dsid: DataSpaceId,
        digest: [u8; 32],
        expiry_slot: Option<u64>,
        verified_slot: Option<u64>,
        manifest_root: Option<[u8; 32]>,
        valid: bool,
    ) {
        self.axt_proof_cache.insert(
            dsid,
            CachedProofEntry {
                digest,
                expiry_slot,
                verified_slot: verified_slot.unwrap_or(0),
                manifest_root,
                valid,
            },
        );
        if let Some(slot) = verified_slot.filter(|value| *value > 0) {
            self.axt_proof_cache_slot = Some(slot);
        }
    }

    fn handle_axt_begin(&mut self, vm: &mut IVM) -> Result<u64, VMError> {
        let tlv = vm.validate_tlv(vm.register(10))?;
        if tlv.type_id != PointerType::AxtDescriptor {
            return Err(VMError::NoritoInvalid);
        }
        let gas = Self::axt_gas(tlv.payload.len());
        let descriptor: axt::AxtDescriptor = decode_canonical_norito(tlv.payload)?;
        axt::validate_descriptor(&descriptor)?;
        let binding = axt::compute_binding(&descriptor).map_err(|_| VMError::NoritoInvalid)?;
        self.reset_axt_proof_cache_for_slot(self.max_policy_slot());
        self.axt_state = Some(axt::HostAxtState::new(descriptor, binding));
        self.axt_active = true;
        Ok(gas)
    }

    fn handle_axt_touch(&mut self, vm: &mut IVM) -> Result<u64, VMError> {
        let state = self.axt_state.as_mut().ok_or(VMError::PermissionDenied)?;
        let ds_tlv = vm.validate_tlv(vm.register(10))?;
        if ds_tlv.type_id != PointerType::DataSpaceId {
            return Err(VMError::NoritoInvalid);
        }
        let mut gas_len = ds_tlv.payload.len();
        let dsid: DataSpaceId = decode_canonical_norito(ds_tlv.payload)?;
        if !state.expected_dsids().contains(&dsid) {
            return Err(VMError::PermissionDenied);
        }
        let manifest_ptr = vm.register(11);
        let manifest = if manifest_ptr == 0 {
            axt::TouchManifest {
                read: Vec::new(),
                write: Vec::new(),
            }
        } else {
            let manifest_tlv = vm.validate_tlv(manifest_ptr)?;
            if manifest_tlv.type_id != PointerType::NoritoBytes {
                return Err(VMError::NoritoInvalid);
            }
            gas_len = gas_len.saturating_add(manifest_tlv.payload.len());
            decode_canonical_norito(manifest_tlv.payload)?
        };
        axt::validate_touch_manifest(&manifest)?;
        self.axt_policy.allow_touch(dsid, &manifest)?;
        state.record_touch(dsid, manifest)?;
        Ok(Self::axt_gas(gas_len))
    }

    fn handle_axt_verify_ds_proof(&mut self, vm: &mut IVM) -> Result<u64, VMError> {
        let Some(state_view) = self.axt_state.as_ref() else {
            return Err(VMError::PermissionDenied);
        };
        let ds_tlv = vm.validate_tlv(vm.register(10))?;
        if ds_tlv.type_id != PointerType::DataSpaceId {
            return Err(VMError::NoritoInvalid);
        }
        let dsid: DataSpaceId = decode_canonical_norito(ds_tlv.payload)?;
        if !state_view.expected_dsids().contains(&dsid) {
            return Err(VMError::PermissionDenied);
        }
        let policy = self
            .policy_entry_for(dsid)
            .ok_or(VMError::PermissionDenied)?;
        self.reset_axt_proof_cache_for_slot(Some(policy.current_slot));
        if policy.manifest_root.iter().all(|byte| *byte == 0) {
            self.axt_proof_cache.remove(&dsid);
            return Err(VMError::PermissionDenied);
        }

        let proof_ptr = vm.register(11);
        if proof_ptr == 0 {
            let state = self.axt_state.as_mut().expect("axt_state checked above");
            state.record_proof(dsid, None, None)?;
            self.axt_proof_cache.remove(&dsid);
            return Ok(Self::verify_gas(0));
        }

        let proof_tlv = vm.validate_tlv(proof_ptr)?;
        if proof_tlv.type_id != PointerType::ProofBlob {
            return Err(VMError::NoritoInvalid);
        }
        let proof: axt::ProofBlob = decode_canonical_norito(proof_tlv.payload)?;
        axt::validate_proof_blob(&proof)?;
        let expiry_with_skew = proof
            .expiry_slot
            .map(|slot| self.axt_expiry_slot_with_skew(slot, None));

        let digest: [u8; 32] = IrohaHash::new(&proof.payload).into();
        if let Some(entry) = self.axt_proof_cache.get(&dsid)
            && entry.digest == digest
            && entry.is_applicable_for_slot(Some(policy.current_slot), Some(policy.manifest_root))
        {
            return Err(VMError::PermissionDenied);
        }

        let envelope = match decode_canonical_norito::<axt::AxtProofEnvelope>(&proof.payload) {
            Ok(envelope) => envelope,
            Err(_) => {
                self.cache_proof_entry(
                    dsid,
                    digest,
                    expiry_with_skew,
                    Some(policy.current_slot),
                    Some(policy.manifest_root),
                    false,
                );
                return Err(VMError::NoritoInvalid);
            }
        };
        if let Some(expiry_slot) = expiry_with_skew
            && policy.current_slot > 0
            && policy.current_slot > expiry_slot
        {
            self.cache_proof_entry(
                dsid,
                digest,
                Some(expiry_slot),
                Some(policy.current_slot),
                Some(policy.manifest_root),
                false,
            );
            return Err(VMError::PermissionDenied);
        }

        if let Err(err) = axt::preflight_fastpq_v1_proof_envelope_for_manifest(
            &envelope,
            dsid,
            policy.manifest_root,
        ) {
            self.cache_proof_entry(
                dsid,
                digest,
                expiry_with_skew,
                Some(policy.current_slot),
                Some(envelope.manifest_root),
                false,
            );
            return Err(err);
        }

        self.cache_proof_entry(
            dsid,
            digest,
            expiry_with_skew,
            Some(policy.current_slot),
            Some(envelope.manifest_root),
            false,
        );
        // This standalone shim can preflight AXT FastPQ metadata, but it has no
        // FastPQ verifier callback. Do not turn preflight into acceptance.
        Err(VMError::PermissionDenied)
    }

    fn handle_axt_use_asset_handle(&mut self, vm: &mut IVM) -> Result<u64, VMError> {
        if self.axt_state.is_none() {
            return Err(VMError::PermissionDenied);
        }
        let handle_tlv = vm.validate_tlv(vm.register(10))?;
        if handle_tlv.type_id != PointerType::AssetHandle {
            return Err(VMError::NoritoInvalid);
        }
        let mut gas_len = handle_tlv.payload.len();
        let handle: axt::AssetHandle = decode_canonical_norito(handle_tlv.payload)?;
        axt::validate_asset_handle(&handle)?;

        let intent_tlv = vm.validate_tlv(vm.register(11))?;
        if intent_tlv.type_id != PointerType::NoritoBytes {
            return Err(VMError::NoritoInvalid);
        }
        gas_len = gas_len.saturating_add(intent_tlv.payload.len());
        let intent: axt::RemoteSpendIntent = decode_canonical_norito(intent_tlv.payload)?;
        axt::validate_remote_spend_intent(&intent)?;

        let proof: Option<axt::ProofBlob> = match vm.register(12) {
            0 => None,
            ptr => {
                let proof_tlv = vm.validate_tlv(ptr)?;
                if proof_tlv.type_id != PointerType::ProofBlob {
                    return Err(VMError::NoritoInvalid);
                }
                gas_len = gas_len.saturating_add(proof_tlv.payload.len());
                Some(decode_canonical_norito(proof_tlv.payload)?)
            }
        };
        if let Some(proof) = &proof {
            axt::validate_proof_blob(proof)?;
        }
        let resolved_amount = axt::resolve_handle_amount(&intent, proof.as_ref())
            .map_err(axt::HandleAmountResolutionError::to_vm_error)?;
        if resolved_amount.amount > handle.budget.remaining {
            return Err(VMError::PermissionDenied);
        }
        if let Some(per_use) = handle.budget.per_use.as_ref()
            && &resolved_amount.amount > per_use
        {
            return Err(VMError::PermissionDenied);
        }

        if let Some(proof_blob) = proof.as_ref() {
            let policy = self
                .policy_entry_for(intent.asset_dsid)
                .ok_or(VMError::PermissionDenied)?;
            let expiry_with_skew = proof_blob
                .expiry_slot
                .map(|slot| self.axt_expiry_slot_with_skew(slot, None));
            if let Some(expiry_slot) = expiry_with_skew
                && policy.current_slot > 0
                && policy.current_slot > expiry_slot
            {
                return Err(VMError::PermissionDenied);
            }
            let envelope = decode_canonical_norito::<axt::AxtProofEnvelope>(&proof_blob.payload)?;
            axt::preflight_fastpq_v1_proof_envelope_for_manifest(
                &envelope,
                intent.asset_dsid,
                policy.manifest_root,
            )?;
            // This standalone shim cannot verify FastPQ proof contents.
            return Err(VMError::PermissionDenied);
        }

        let usage = axt::HandleUsage {
            handle,
            intent,
            proof,
            amount: resolved_amount.amount,
            amount_commitment: resolved_amount.amount_commitment,
        };
        self.axt_policy.allow_handle(&usage)?;
        let state = self.axt_state.as_mut().expect("axt_state checked above");
        state.record_handle(usage)?;
        Ok(Self::axt_gas(gas_len))
    }

    fn handle_axt_commit(&mut self, vm: &IVM) -> Result<u64, VMError> {
        let gas = self
            .axt_state
            .as_ref()
            .map(Self::axt_commit_gas)
            .ok_or(VMError::PermissionDenied)?;
        preflight_reserved_syscall_gas(vm, gas)?;
        self.axt_state
            .take()
            .expect("axt_state checked before gas preflight");
        self.axt_active = false;
        Ok(gas)
    }

    /// Attach a schema registry implementation.
    pub fn with_schema_registry(mut self, reg: Box<dyn SchemaRegistry + Send + Sync>) -> Self {
        self.schema = Arc::from(reg);
        self
    }

    /// Enable or disable SM helper syscalls when constructing the host.
    pub fn with_sm_enabled(mut self, enabled: bool) -> Self {
        self.sm_enabled = enabled;
        self
    }

    /// Set the trusted host time returned by `current_time_ms()`.
    pub fn with_current_time_ms(mut self, current_time_ms: u64) -> Self {
        self.current_time_ms = current_time_ms;
        self
    }

    /// Enable or disable SM helper syscalls on this host.
    pub fn set_sm_enabled(&mut self, enabled: bool) {
        self.sm_enabled = enabled;
    }

    fn begin_fastpq_batch(&mut self) -> Result<u64, VMError> {
        if self.fastpq_batch_active {
            return Err(VMError::metered(
                gas::G_FASTPQ_BATCH,
                VMError::PermissionDenied,
            ));
        }
        self.fastpq_batch_active = true;
        self.fastpq_batch_has_entries = false;
        Ok(gas::G_FASTPQ_BATCH)
    }

    fn push_fastpq_batch_entry(&mut self, vm: &IVM) -> Result<u64, VMError> {
        if !self.fastpq_batch_active {
            return Err(VMError::PermissionDenied);
        }
        Self::expect_tlv(vm, 10, PointerType::AccountId)?;
        Self::expect_tlv(vm, 11, PointerType::AccountId)?;
        Self::expect_tlv(vm, 12, PointerType::AssetDefinitionId)?;
        Self::expect_amount(vm, 13)?;
        self.fastpq_batch_has_entries = true;
        Ok(Self::mutation_gas(0))
    }

    fn finish_fastpq_batch(&mut self) -> Result<u64, VMError> {
        if !self.fastpq_batch_active {
            return Err(VMError::metered(
                gas::G_FASTPQ_BATCH,
                VMError::PermissionDenied,
            ));
        }
        if !self.fastpq_batch_has_entries {
            self.fastpq_batch_active = false;
            return Err(VMError::metered(gas::G_FASTPQ_BATCH, VMError::DecodeError));
        }
        self.fastpq_batch_active = false;
        self.fastpq_batch_has_entries = false;
        Ok(gas::G_FASTPQ_BATCH)
    }

    fn apply_fastpq_batch(&mut self, vm: &IVM) -> Result<u64, VMError> {
        if self.fastpq_batch_active {
            return Err(VMError::PermissionDenied);
        }
        let ptr = vm.register(10);
        let tlv = vm.validate_tlv(ptr)?;
        if tlv.type_id != PointerType::NoritoBytes {
            return Err(VMError::NoritoInvalid);
        }
        let batch: TransferAssetBatch =
            decode_canonical_norito(tlv.payload).map_err(|_| VMError::DecodeError)?;
        if batch.entries().is_empty() {
            return Err(VMError::DecodeError);
        }
        Ok(MUTATION_GAS.saturating_mul(u64::try_from(batch.entries().len()).unwrap_or(u64::MAX)))
    }

    fn unsupported_syscall_error(number: u32) -> VMError {
        if syscalls::abi_syscall_list().binary_search(&number).is_ok() {
            VMError::metered_not_implemented(MUTATION_GAS, number)
        } else {
            VMError::UnknownSyscall(number)
        }
    }

    fn resolve_literal_pointer(vm: &IVM, src: usize) -> Option<usize> {
        let address = u64::try_from(src).ok()?;
        vm.is_validated_literal_pointer(address).then_some(src)
    }

    fn expect_tlv(vm: &IVM, reg: usize, ty: PointerType) -> Result<(), VMError> {
        let addr = Self::resolve_code_tlv_addr(vm, vm.register(reg));
        let tlv = vm.validate_tlv(addr)?;
        if crate::dev_env::decode_trace_enabled() {
            eprintln!(
                "[CoreHost] reg r{reg} expect={:?} got={:?} addr=0x{addr:08x}",
                ty, tlv.type_id
            );
        }
        // Enforce exact type match for the syscall argument position
        if tlv.type_id != ty {
            return Err(VMError::NoritoInvalid);
        }
        Ok(())
    }

    fn expect_tlv_payload_len(vm: &IVM, reg: usize, ty: PointerType) -> Result<usize, VMError> {
        let addr = Self::resolve_code_tlv_addr(vm, vm.register(reg));
        Self::expect_tlv(vm, reg, ty)?;
        Ok(vm.validate_tlv(addr)?.payload.len())
    }

    fn expect_amount(vm: &IVM, reg: usize) -> Result<(), VMError> {
        let addr = Self::resolve_code_tlv_addr(vm, vm.register(reg));
        let tlv = vm.validate_tlv(addr)?;
        if tlv.type_id != PointerType::Quantity {
            return Err(VMError::NoritoInvalid);
        }
        QuantityValueV1::decode_frame(tlv.payload)
            .map(drop)
            .map_err(|_| VMError::DecodeError)
    }

    pub(crate) fn resolve_code_tlv_addr(vm: &IVM, addr: u64) -> u64 {
        let input_lo = Memory::INPUT_START;
        let input_hi = Memory::INPUT_START + Memory::INPUT_SIZE;
        if addr >= input_lo && addr < input_hi {
            return addr;
        }
        Self::resolve_literal_pointer(vm, addr as usize)
            .map(|resolved| resolved as u64)
            .unwrap_or(addr)
    }

    fn decode_tlv<'a>(
        &self,
        vm: &'a IVM,
        addr: u64,
        expected: PointerType,
    ) -> Result<pointer_abi::Tlv<'a>, VMError> {
        let resolved = Self::resolve_code_tlv_addr(vm, addr);
        let tlv = vm.validate_tlv(resolved)?;
        if tlv.type_id != expected {
            return Err(VMError::NoritoInvalid);
        }
        Ok(tlv)
    }

    fn norito_bytes_tlv(payload: &[u8]) -> Result<Vec<u8>, VMError> {
        let mut out = Vec::with_capacity(7 + payload.len() + IrohaHash::LENGTH);
        out.extend_from_slice(&(PointerType::NoritoBytes as u16).to_be_bytes());
        out.push(1);
        let len = u32::try_from(payload.len()).map_err(|_| VMError::NoritoInvalid)?;
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(payload);
        let h: [u8; 32] = IrohaHash::new(payload).into();
        out.extend_from_slice(&h);
        Ok(out)
    }

    fn alloc_norito_bytes_tlv(vm: &mut IVM, payload: &[u8]) -> Result<u64, VMError> {
        vm.alloc_host_tlv(&Self::norito_bytes_tlv(payload)?)
    }

    fn alloc_blob_tlv(vm: &mut IVM, payload: &[u8]) -> Result<u64, VMError> {
        let mut out = Vec::with_capacity(7 + payload.len() + IrohaHash::LENGTH);
        out.extend_from_slice(&(PointerType::Blob as u16).to_be_bytes());
        out.push(1);
        let len = u32::try_from(payload.len()).map_err(|_| VMError::NoritoInvalid)?;
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(payload);
        let h: [u8; IrohaHash::LENGTH] = IrohaHash::new(payload).into();
        out.extend_from_slice(&h);
        vm.alloc_host_tlv(&out)
    }

    fn blake2b256(payload: &[u8]) -> [u8; IrohaHash::LENGTH] {
        let mut digest = [0u8; IrohaHash::LENGTH];
        let mut hasher =
            Blake2bVar::new(IrohaHash::LENGTH).expect("32-byte Blake2b output size is supported");
        hasher.update(payload);
        hasher
            .finalize_variable(&mut digest)
            .expect("fixed Blake2b output buffer has the requested length");
        digest
    }

    fn hash_syscall_gas(payload_len: usize) -> u64 {
        let bytes = u64::try_from(payload_len).unwrap_or(u64::MAX);
        HASH_GAS_BASE.saturating_add(HASH_GAS_PER_BYTE.saturating_mul(bytes))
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

    fn pointer_gas(payload_len: usize) -> u64 {
        let bytes = u64::try_from(payload_len).unwrap_or(u64::MAX);
        POINTER_GAS_BASE.saturating_add(POINTER_GAS_PER_BYTE.saturating_mul(bytes))
    }

    fn verify_gas(payload_len: usize) -> u64 {
        let bytes = u64::try_from(payload_len).unwrap_or(u64::MAX);
        VERIFY_GAS_BASE.saturating_add(VERIFY_GAS_PER_BYTE.saturating_mul(bytes))
    }

    fn byte_gas(base: u64, per_byte: u64, input_len: usize, output_len: usize) -> u64 {
        let bytes = u64::try_from(input_len)
            .unwrap_or(u64::MAX)
            .saturating_add(u64::try_from(output_len).unwrap_or(u64::MAX));
        base.saturating_add(per_byte.saturating_mul(bytes))
    }

    fn json_gas(input_len: usize, output_len: usize) -> u64 {
        Self::byte_gas(JSON_GAS_BASE, JSON_GAS_PER_BYTE, input_len, output_len)
    }

    fn name_decode_gas(input_len: usize, output_len: usize) -> u64 {
        Self::byte_gas(
            NAME_DECODE_GAS_BASE,
            NAME_DECODE_GAS_PER_BYTE,
            input_len,
            output_len,
        )
    }

    fn numeric_payload_gas(input_len: usize, output_len: usize) -> u64 {
        Self::byte_gas(NUMERIC_GAS, 1, input_len, output_len)
    }

    fn path_gas(input_len: usize, output_len: usize) -> u64 {
        Self::byte_gas(PATH_GAS_BASE, PATH_GAS_PER_BYTE, input_len, output_len)
    }

    fn schema_gas(input_len: usize, output_len: usize) -> u64 {
        Self::byte_gas(SCHEMA_GAS_BASE, SCHEMA_GAS_PER_BYTE, input_len, output_len)
    }

    fn sysvar_gas(payload_len: usize) -> u64 {
        let bytes = u64::try_from(payload_len).unwrap_or(u64::MAX);
        SYSVAR_GAS_BASE.saturating_add(SYSVAR_GAS_PER_BYTE.saturating_mul(bytes))
    }

    fn tlv_eq_gas(left_len: usize, right_len: usize) -> u64 {
        let bytes = u64::try_from(left_len)
            .unwrap_or(u64::MAX)
            .saturating_add(u64::try_from(right_len).unwrap_or(u64::MAX));
        TLV_EQ_GAS_BASE.saturating_add(TLV_EQ_GAS_PER_BYTE.saturating_mul(bytes))
    }

    fn tlv_len_gas(payload_len: usize) -> u64 {
        let bytes = u64::try_from(payload_len).unwrap_or(u64::MAX);
        TLV_LEN_GAS_BASE.saturating_add(TLV_LEN_GAS_PER_BYTE.saturating_mul(bytes))
    }

    /// Read only a pointer-ABI header and its declared extent for preparation.
    ///
    /// This deliberately does not decode the payload, verify its digest, or
    /// allocate an owned envelope. Full validation remains in the post-debit
    /// syscall path. Literal pointers are resolved without copying code.
    pub(crate) fn quote_codec_tlv_payload_len(
        vm: &IVM,
        register: usize,
        expected: PointerType,
        nullable: bool,
    ) -> Result<usize, VMError> {
        Self::quote_codec_tlv_payload_len_with_limit(
            vm,
            register,
            expected,
            nullable,
            gas::HOST_CODEC_MAX_INPUT_BYTES,
        )
    }

    fn quote_codec_tlv_payload_len_with_limit(
        vm: &IVM,
        register: usize,
        expected: PointerType,
        nullable: bool,
        maximum_payload_len: usize,
    ) -> Result<usize, VMError> {
        let pointer = vm.register(register);
        if pointer == 0 {
            return if nullable {
                Ok(0)
            } else {
                Err(VMError::NoritoInvalid)
            };
        }
        let payload_len = match quote_tlv_payload_len_at(vm, pointer, expected) {
            Ok(payload_len) => payload_len,
            Err(raw_error) => {
                let resolved = Self::resolve_code_tlv_addr(vm, pointer);
                if resolved == pointer {
                    return Err(raw_error);
                } else {
                    quote_tlv_payload_len_at(vm, resolved, expected)?
                }
            }
        };
        if payload_len > maximum_payload_len {
            return Err(VMError::NoritoInvalid);
        }
        Ok(payload_len)
    }

    fn maximum_host_output_payload() -> usize {
        gas::HOST_CODEC_MAX_OUTPUT_BYTES
    }

    fn maximum_host_pointer_output_payload() -> usize {
        usize::try_from(Memory::HEAP_SIZE.max(Memory::INPUT_SIZE))
            .unwrap_or(usize::MAX)
            .saturating_sub(TLV_ENVELOPE_OVERHEAD)
    }

    fn validate_codec_output_payload_len(payload_len: usize) -> Result<(), VMError> {
        if payload_len > gas::HOST_CODEC_MAX_OUTPUT_BYTES {
            return Err(VMError::NoritoInvalid);
        }
        Ok(())
    }

    /// Return a payload-length upper bound for the response-producing codec
    /// helpers without running the helper against a cloned VM.
    pub(crate) fn codec_gas_quote(number: u32, vm: &IVM) -> Result<Option<u64>, VMError> {
        let canonical = syscalls::canonical_helper_syscall(number);
        let maximum_output = Self::maximum_host_output_payload();
        let quote = match canonical {
            syscalls::SYSCALL_DECODE_INT => {
                let input =
                    Self::quote_codec_tlv_payload_len(vm, 10, PointerType::NoritoBytes, true)?;
                Self::numeric_payload_gas(input, 0)
            }
            syscalls::SYSCALL_ENCODE_INT => Self::numeric_payload_gas(0, 64),
            syscalls::SYSCALL_JSON_ENCODE => {
                let input = Self::quote_codec_tlv_payload_len(vm, 10, PointerType::Json, false)?;
                Self::json_gas(input, maximum_output)
            }
            syscalls::SYSCALL_JSON_DECODE => {
                let input =
                    Self::quote_codec_tlv_payload_len(vm, 10, PointerType::NoritoBytes, true)?;
                Self::json_gas(input, maximum_output)
            }
            syscalls::SYSCALL_JSON_OBJECT => Self::json_gas(0, maximum_output),
            syscalls::SYSCALL_JSON_SET_I64 | syscalls::SYSCALL_JSON_SET_ACCOUNT_ID => {
                let json = Self::quote_codec_tlv_payload_len(vm, 10, PointerType::Json, false)?;
                let key = Self::quote_codec_tlv_payload_len(vm, 11, PointerType::Name, false)?;
                let value = if canonical == syscalls::SYSCALL_JSON_SET_ACCOUNT_ID {
                    Self::quote_codec_tlv_payload_len(vm, 12, PointerType::AccountId, false)?
                } else {
                    core::mem::size_of::<i64>()
                };
                Self::json_gas(
                    json.saturating_add(key).saturating_add(value),
                    maximum_output,
                )
            }
            syscalls::SYSCALL_JSON_GET_JSON
            | syscalls::SYSCALL_JSON_GET_NAME
            | syscalls::SYSCALL_JSON_GET_ACCOUNT_ID
            | syscalls::SYSCALL_JSON_GET_NFT_ID
            | syscalls::SYSCALL_JSON_GET_BLOB_HEX
            | syscalls::SYSCALL_JSON_GET_ASSET_DEFINITION_ID
            | syscalls::SYSCALL_JSON_GET_INT
            | syscalls::SYSCALL_JSON_GET_DECIMAL
            | syscalls::SYSCALL_JSON_GET_QUANTITY => {
                let output_bound = if canonical == syscalls::SYSCALL_JSON_GET_JSON {
                    Self::maximum_host_pointer_output_payload()
                } else {
                    maximum_output
                };
                let json = Self::quote_codec_tlv_payload_len_with_limit(
                    vm,
                    10,
                    PointerType::Json,
                    false,
                    if canonical == syscalls::SYSCALL_JSON_GET_JSON {
                        output_bound
                    } else {
                        gas::HOST_CODEC_MAX_INPUT_BYTES
                    },
                )?;
                let key = Self::quote_codec_tlv_payload_len(vm, 11, PointerType::Name, false)?;
                Self::json_gas(json.saturating_add(key), output_bound.saturating_add(16))
            }
            syscalls::SYSCALL_NAME_DECODE => {
                let input =
                    Self::quote_codec_tlv_payload_len(vm, 10, PointerType::NoritoBytes, true)?;
                Self::name_decode_gas(input, maximum_output)
            }
            _ => return Ok(None),
        };
        Ok(Some(quote))
    }

    pub(crate) fn schema_gas_quote(number: u32, vm: &IVM) -> Result<Option<u64>, VMError> {
        let (value_type, has_value) = match number {
            syscalls::SYSCALL_SCHEMA_ENCODE | syscalls::SYSCALL_SCHEMA_ENCODE_DIRECT => {
                (PointerType::Json, true)
            }
            syscalls::SYSCALL_SCHEMA_DECODE | syscalls::SYSCALL_SCHEMA_DECODE_DIRECT => {
                (PointerType::NoritoBytes, true)
            }
            syscalls::SYSCALL_SCHEMA_INFO | syscalls::SYSCALL_SCHEMA_INFO_DIRECT => {
                (PointerType::NoritoBytes, false)
            }
            _ => return Ok(None),
        };
        let schema = Self::quote_codec_tlv_payload_len(vm, 10, PointerType::Name, false)?;
        let value = if has_value {
            Self::quote_codec_tlv_payload_len(vm, 11, value_type, false)?
        } else {
            0
        };
        Ok(Some(Self::schema_gas(
            schema.saturating_add(value),
            Self::maximum_host_output_payload(),
        )))
    }

    fn input_publish_gas(envelope_len: usize) -> u64 {
        let bytes = u64::try_from(envelope_len).unwrap_or(u64::MAX);
        INPUT_PUBLISH_GAS_BASE.saturating_add(INPUT_PUBLISH_GAS_PER_BYTE.saturating_mul(bytes))
    }

    fn mutation_gas(payload_len: usize) -> u64 {
        let bytes = u64::try_from(payload_len).unwrap_or(u64::MAX);
        MUTATION_GAS.saturating_add(MUTATION_GAS_PER_BYTE.saturating_mul(bytes))
    }

    fn quote_canonical_state_map_path(vm: &IVM) -> Result<u64, VMError> {
        let base_len = quote_tlv_payload_len_at(
            vm,
            Self::resolve_code_tlv_addr(vm, vm.register(10)),
            PointerType::Name,
        )?;
        let key_len = quote_tlv_payload_len_at(
            vm,
            Self::resolve_code_tlv_addr(vm, vm.register(11)),
            PointerType::NoritoBytes,
        )?;
        let (input_len, output_bound) = quote_canonical_state_map_path_lengths(base_len, key_len)?;
        Ok(Self::path_gas(input_len, output_bound))
    }

    fn quote_state_map_key_at(vm: &IVM) -> Result<u64, VMError> {
        let page_len = quote_tlv_payload_len_at(
            vm,
            Self::resolve_code_tlv_addr(vm, vm.register(10)),
            PointerType::NoritoBytes,
        )?;
        let base_len = quote_tlv_payload_len_at(
            vm,
            Self::resolve_code_tlv_addr(vm, vm.register(11)),
            PointerType::Name,
        )?;
        if page_len > syscalls::STATE_MAP_MAX_PAGE_BYTES
            || base_len > syscalls::STATE_MAP_MAX_BASE_FRAME_BYTES
        {
            return Err(VMError::NoritoInvalid);
        }
        Ok(Self::path_gas(
            page_len.saturating_add(base_len),
            syscalls::STATE_MAP_MAX_KEY_BYTES,
        ))
    }
}

// Provide a Default impl to satisfy clippy::new_without_default without changing API.
impl Default for CoreHost {
    fn default() -> Self {
        Self::new()
    }
}

impl IVMHost for CoreHost {
    fn prepare_syscall(&self, number: u32, vm: &IVM) -> Result<u64, VMError> {
        let metering = require_host_syscall_metering_spec(vm.syscall_policy(), number)?;
        if metering.metering == crate::syscall_metering::SyscallMetering::Staged {
            return Ok(0);
        }
        if is_sm_syscall(number) && !self.sm_enabled {
            return Ok(0);
        }
        let quote = match number {
            syscalls::SYSCALL_BUILD_PATH_KEY_NORITO
            | syscalls::SYSCALL_BUILD_PATH_KEY_NORITO_DIRECT => {
                Self::quote_canonical_state_map_path(vm)?
            }
            syscalls::SYSCALL_STATE_PATH_FROM_NAME => {
                let input = quote_tlv_payload_len_at(
                    vm,
                    Self::resolve_code_tlv_addr(vm, vm.register(10)),
                    PointerType::Name,
                )?;
                if input > syscalls::STATE_MAP_MAX_BASE_FRAME_BYTES {
                    return Err(VMError::NoritoInvalid);
                }
                Self::path_gas(input, syscalls::STATE_MAP_MAX_BASE_FRAME_BYTES)
            }
            syscalls::SYSCALL_STATE_MAP_KEY_AT => Self::quote_state_map_key_at(vm)?,
            syscalls::SYSCALL_STATE_GET => {
                let path_len = crate::host::quote_state_path_payload_len_at(
                    vm,
                    Self::resolve_code_tlv_addr(vm, vm.register(10)),
                )?;
                crate::host::state_get_gas_quote(path_len)
            }
            syscalls::SYSCALL_STATE_LEN => {
                let path_len = crate::host::quote_state_path_payload_len_at(
                    vm,
                    Self::resolve_code_tlv_addr(vm, vm.register(10)),
                )?;
                crate::host::state_path_gas(path_len)
            }
            syscalls::SYSCALL_STATE_COUNT => {
                let path_len = crate::host::quote_state_path_payload_len_at(
                    vm,
                    Self::resolve_code_tlv_addr(vm, vm.register(10)),
                )?;
                reserve_available_syscall_gas_at_least(vm, crate::host::state_path_gas(path_len))?
            }
            syscalls::SYSCALL_STATE_KEYS => {
                let path_len = crate::host::quote_state_path_payload_len_at(
                    vm,
                    Self::resolve_code_tlv_addr(vm, vm.register(10)),
                )?;
                let minimum = crate::host::state_keys_prepare_minimum(path_len, vm.register(12))?;
                reserve_available_syscall_gas_at_least(vm, minimum)?
            }
            syscalls::SYSCALL_STATE_SET => {
                let path_len = crate::host::quote_state_path_payload_len_at(
                    vm,
                    Self::resolve_code_tlv_addr(vm, vm.register(10)),
                )?;
                let value_len = quote_tlv_payload_len_at(
                    vm,
                    Self::resolve_code_tlv_addr(vm, vm.register(11)),
                    PointerType::NoritoBytes,
                )?;
                crate::host::validate_state_value_payload_len(value_len)?;
                crate::host::state_value_gas(path_len, value_len)
            }
            syscalls::SYSCALL_STATE_DEL | syscalls::SYSCALL_STATE_HAS => {
                let path_len = crate::host::quote_state_path_payload_len_at(
                    vm,
                    Self::resolve_code_tlv_addr(vm, vm.register(10)),
                )?;
                crate::host::state_path_gas(path_len)
            }
            syscalls::SYSCALL_CORE_QUERY_GET | syscalls::SYSCALL_CORE_QUERY_PAGE => {
                STATE_QUERY_GAS_BASE
            }
            syscalls::SYSCALL_JSON_BUILD => {
                reserve_available_syscall_gas_at_least(vm, JSON_GAS_BASE)?
            }
            syscalls::SYSCALL_SCHEMA_ENCODE
            | syscalls::SYSCALL_SCHEMA_ENCODE_DIRECT
            | syscalls::SYSCALL_SCHEMA_DECODE
            | syscalls::SYSCALL_SCHEMA_DECODE_DIRECT
            | syscalls::SYSCALL_SCHEMA_INFO
            | syscalls::SYSCALL_SCHEMA_INFO_DIRECT => {
                Self::schema_gas_quote(number, vm)?.ok_or(VMError::UnknownSyscall(number))?
            }
            syscalls::SYSCALL_ALLOC => crate::host::allocation_gas(vm.register(10)),
            syscalls::SYSCALL_AXT_COMMIT => {
                reserve_available_syscall_gas_at_least(vm, metering.minimum_gas)?
            }
            _ => {
                if let Some(quote) = common_syscall_gas_quote(number, vm)? {
                    quote
                } else if let Some(quote) = Self::codec_gas_quote(number, vm)? {
                    quote
                } else if metering.quote_strategy
                    == crate::host::HostSyscallQuoteStrategy::ReserveAvailable
                {
                    reserve_available_syscall_gas_at_least(vm, metering.minimum_gas)?
                } else {
                    // Stateful policy hooks and proof paths keep the generic
                    // deterministic bound; response-producing codec helpers
                    // above use header-only payload bounds.
                    conservative_syscall_gas_quote(number, vm)
                }
            }
        };
        Ok(quote)
    }

    fn syscall(&mut self, number: u32, vm: &mut IVM) -> Result<u64, VMError> {
        if crate::dev_env::decode_trace_enabled() {
            eprintln!("[CoreHost] syscall number=0x{number:02x}");
        }
        // Enforce both ABI policy and exhaustive metering classification for
        // direct host calls as well as VM-dispatched execution.
        require_host_syscall_metering_spec(vm.syscall_policy(), number)?;
        if crate::syscalls::is_numeric_v1_syscall(number) {
            return crate::numeric_v1::execute(number, vm);
        }
        let canonical = crate::syscalls::canonical_helper_syscall(number);
        if crate::syscalls::is_json_getter_syscall(canonical) {
            let cost = crate::json::typed_getter(vm, number, Self::resolve_code_tlv_addr)?;
            return Ok(crate::json::typed_getter_gas(
                cost.input_bytes,
                cost.output_bytes,
            ));
        }
        if number == crate::syscalls::SYSCALL_JSON_BUILD {
            return crate::json::build_json(vm, Self::resolve_code_tlv_addr);
        }
        match number {
            syscalls::SYSCALL_CORE_QUERY_GET | syscalls::SYSCALL_CORE_QUERY_PAGE => Err(
                VMError::metered_not_implemented(STATE_QUERY_GAS_BASE, number),
            ),
            // Durable state: NoritoBytes(StatePath) paths and NoritoBytes values.
            syscalls::SYSCALL_STATE_GET => {
                // r10 = &NoritoBytes(StatePath); return a host-owned
                // &NoritoBytes value (or 0).
                let (path, path_len) = self.decode_state_path_tlv(vm, vm.register(10))?;
                if let Some(stored) = self.state.value_payload_ref(&path)? {
                    let gas = crate::host::state_value_gas(path_len, stored.len());
                    preflight_reserved_syscall_gas(vm, gas)?;
                    crate::host::validate_declared_state_value_payload(vm, &path, stored)?;
                    let val = stored.to_vec();
                    self.log_read_key(path.as_ref());
                    if crate::dev_env::decode_trace_enabled() {
                        eprintln!(
                            "[CoreHost] STATE_GET path='{}' hit bytes={}",
                            path,
                            val.len()
                        );
                    }
                    let mut buf = Vec::with_capacity(7 + val.len() + 32);
                    buf.extend_from_slice(&(PointerType::NoritoBytes as u16).to_be_bytes());
                    buf.push(1);
                    buf.extend_from_slice(&(val.len() as u32).to_be_bytes());
                    buf.extend_from_slice(&val);
                    let h: [u8; 32] = IrohaHash::new(&val).into();
                    buf.extend_from_slice(&h);
                    let p = vm.alloc_host_tlv(&buf)?;
                    vm.set_register(10, p);
                    if crate::dev_env::decode_trace_enabled() {
                        eprintln!("[CoreHost] STATE_GET returned r10=0x{p:08x}");
                    }
                    Ok(gas)
                } else {
                    let gas = crate::host::state_path_gas(path_len);
                    preflight_reserved_syscall_gas(vm, gas)?;
                    self.log_read_key(path.as_ref());
                    if crate::dev_env::decode_trace_enabled() {
                        eprintln!("[CoreHost] STATE_GET path='{path}' miss");
                    }
                    vm.set_register(10, 0);
                    Ok(gas)
                }
            }
            syscalls::SYSCALL_STATE_SET => {
                // r10 = &NoritoBytes(StatePath); r11 = &NoritoBytes value
                if crate::dev_env::decode_trace_enabled() {
                    eprintln!(
                        "[CoreHost] STATE_SET args r8=0x{a:08x} r9=0x{b:08x} r10=0x{path:08x} r11=0x{val:08x} r12=0x{aux:08x} r13=0x{aux2:08x}",
                        a = vm.register(8),
                        b = vm.register(9),
                        path = vm.register(10),
                        val = vm.register(11),
                        aux = vm.register(12),
                        aux2 = vm.register(13)
                    );
                }
                let path_ptr = vm.register(10);
                let val_ptr = vm.register(11);
                if path_ptr == 0 || val_ptr == 0 {
                    return Err(VMError::NoritoInvalid);
                }
                let (path, path_len) = self.decode_state_path_tlv(vm, path_ptr)?;
                let p_val = self.decode_tlv(vm, val_ptr, PointerType::NoritoBytes)?;
                crate::host::validate_state_value_payload_len(p_val.payload.len())?;
                crate::host::validate_declared_state_value_payload(vm, &path, p_val.payload)?;
                self.state.set(&path, p_val.payload.to_vec())?;
                self.log_write_key(path.as_ref());
                if crate::dev_env::decode_trace_enabled() {
                    eprintln!(
                        "[CoreHost] STATE_SET path='{path}' bytes={}",
                        p_val.payload.len()
                    );
                }
                Ok(crate::host::state_value_gas(path_len, p_val.payload.len()))
            }
            syscalls::SYSCALL_STATE_DEL => {
                // r10 = &NoritoBytes(StatePath)
                let (path, path_len) = self.decode_state_path_tlv(vm, vm.register(10))?;
                let gas = crate::host::state_path_gas(path_len);
                self.state.del(&path)?;
                self.log_write_key(path.as_ref());
                Ok(gas)
            }
            syscalls::SYSCALL_STATE_KEYS => {
                let (prefix, path_len) = self.decode_state_scan_path_tlv(vm, vm.register(10))?;
                let (selected, total, scan_work_gas) = self.state_keys_page_with_prefix(
                    vm,
                    &prefix,
                    path_len,
                    vm.register(11),
                    vm.register(12),
                )?;
                preflight_reserved_state_keys_page(
                    vm,
                    &selected,
                    scan_work_gas,
                    0,
                    u64::try_from(selected.len()).unwrap_or(u64::MAX),
                )?;
                self.log_read_key(prefix.as_ref());
                let payload = encode_canonical_norito(&selected)?;
                let gas = STATE_QUERY_GAS_BASE
                    .saturating_add(scan_work_gas)
                    .saturating_add(u64::try_from(payload.len()).unwrap_or(u64::MAX));
                preflight_reserved_syscall_gas(vm, gas)?;
                let out = Self::alloc_norito_bytes_tlv(vm, &payload)?;
                vm.set_register(10, out);
                vm.set_register(11, total);
                vm.set_register(12, u64::try_from(selected.len()).unwrap_or(u64::MAX));
                Ok(gas)
            }
            syscalls::SYSCALL_STATE_HAS => {
                let (path, path_len) = self.decode_state_path_tlv(vm, vm.register(10))?;
                let present = self.state.get_ref(&path).is_some();
                self.log_read_key(path.as_ref());
                vm.set_register(10, u64::from(present));
                Ok(crate::host::state_path_gas(path_len))
            }
            syscalls::SYSCALL_STATE_LEN => {
                let (path, path_len) = self.decode_state_path_tlv(vm, vm.register(10))?;
                let stored_len = self.state.value_payload_ref(&path)?.map(<[u8]>::len);
                if let Some(stored_len) = stored_len {
                    let gas = crate::host::state_path_gas(path_len);
                    preflight_reserved_syscall_gas(vm, gas)?;
                    self.log_read_key(path.as_ref());
                    vm.set_register(10, u64::try_from(stored_len).unwrap_or(u64::MAX));
                    vm.set_register(11, 1);
                    Ok(gas)
                } else {
                    let gas = crate::host::state_path_gas(path_len);
                    preflight_reserved_syscall_gas(vm, gas)?;
                    self.log_read_key(path.as_ref());
                    vm.set_register(10, 0);
                    vm.set_register(11, 0);
                    Ok(gas)
                }
            }
            syscalls::SYSCALL_STATE_COUNT => {
                let (prefix, path_len) = self.decode_state_scan_path_tlv(vm, vm.register(10))?;
                let (_, total, scan_work_gas) =
                    self.state_keys_page_with_prefix(vm, &prefix, path_len, u64::MAX, 0)?;
                let gas = STATE_QUERY_GAS_BASE.saturating_add(scan_work_gas);
                preflight_reserved_syscall_gas(vm, gas)?;
                self.log_read_key(prefix.as_ref());
                vm.set_register(10, total);
                Ok(gas)
            }
            syscalls::SYSCALL_ALLOC => {
                // r10 = number of bytes to allocate on the VM heap.
                let size = vm.register(10);
                let addr = vm.alloc_heap(size)?;
                vm.set_register(10, addr);
                Ok(crate::host::allocation_gas(size))
            }
            syscalls::SYSCALL_DECODE_INT => {
                // r10 = &NoritoBytes (Norito-framed i64) -> r10 = parsed i64
                let addr = vm.register(10);
                if addr == 0 {
                    if crate::dev_env::decode_trace_enabled() {
                        eprintln!("[CoreHost] DECODE_INT addr=0 (treat as zero)");
                    }
                    vm.set_register(10, 0);
                    return Ok(Self::numeric_payload_gas(0, 0));
                }
                let tlv = vm.validate_tlv(addr)?;
                if tlv.type_id != PointerType::NoritoBytes {
                    return Err(VMError::NoritoInvalid);
                }
                // Enforce ABI policy allows the input pointer type.
                let policy = vm.syscall_policy();
                if !pointer_abi::is_type_allowed_for_policy(policy, tlv.type_id) {
                    return Err(VMError::AbiTypeNotAllowed {
                        abi: vm.abi_version(),
                        type_id: tlv.type_id as u16,
                    });
                }
                let input_len = tlv.payload.len();
                let val: i64 =
                    decode_canonical_norito(tlv.payload).map_err(|_| VMError::DecodeError)?;
                vm.set_register(10, val as u64);
                Ok(Self::numeric_payload_gas(input_len, 0))
            }
            syscalls::SYSCALL_ENCODE_INT => {
                // r10 = value (i64) -> r10 = &NoritoBytes (Norito-framed i64)
                let val = vm.register(10) as i64;
                let body = crate::host::canonical_norito_bytes(&val)?;
                let mut out = Vec::with_capacity(7 + body.len() + 32);
                out.extend_from_slice(&(PointerType::NoritoBytes as u16).to_be_bytes());
                out.push(1);
                out.extend_from_slice(&(body.len() as u32).to_be_bytes());
                out.extend_from_slice(&body);
                let h: [u8; 32] = IrohaHash::new(&body).into();
                out.extend_from_slice(&h);
                let p = vm.alloc_host_tlv(&out)?;
                vm.set_register(10, p);
                Ok(Self::numeric_payload_gas(0, body.len()))
            }
            syscalls::SYSCALL_BUILD_PATH_KEY_NORITO
            | syscalls::SYSCALL_BUILD_PATH_KEY_NORITO_DIRECT => {
                // r10 = &Name base; r11 = &NoritoBytes key
                // -> r10 = &NoritoBytes(StatePath("<base>/<lowercase hex(canonical key)>"))
                let base_tlv = self.decode_tlv(vm, vm.register(10), PointerType::Name)?;
                let key_tlv = self.decode_tlv(vm, vm.register(11), PointerType::NoritoBytes)?;
                let base_name = self.decode_name_payload(base_tlv.payload)?;
                let input_len = base_tlv.payload.len().saturating_add(key_tlv.payload.len());
                let path_name = canonical_typed_state_map_path(vm, &base_name, key_tlv.payload)?;
                let body = encode_canonical_norito(&path_name)?;
                let mut out = Vec::with_capacity(7 + body.len() + 32);
                out.extend_from_slice(&(PointerType::NoritoBytes as u16).to_be_bytes());
                out.push(1);
                out.extend_from_slice(&(body.len() as u32).to_be_bytes());
                out.extend_from_slice(&body);
                let hh: [u8; 32] = IrohaHash::new(&body).into();
                out.extend_from_slice(&hh);
                let p = vm.alloc_host_tlv(&out)?;
                vm.set_register(10, p);
                Ok(Self::path_gas(input_len, body.len()))
            }
            syscalls::SYSCALL_STATE_PATH_FROM_NAME => {
                let name_tlv = self.decode_tlv(vm, vm.register(10), PointerType::Name)?;
                let input_len = name_tlv.payload.len();
                if input_len > syscalls::STATE_MAP_MAX_BASE_FRAME_BYTES {
                    return Err(VMError::NoritoInvalid);
                }
                let name = self.decode_name_payload(name_tlv.payload)?;
                let path = StatePath::from(name);
                crate::host::validate_state_path(&path)?;
                let body = encode_canonical_norito(&path)?;
                let pointer = Self::alloc_norito_bytes_tlv(vm, &body)?;
                vm.set_register(10, pointer);
                Ok(Self::path_gas(input_len, body.len()))
            }
            syscalls::SYSCALL_STATE_MAP_KEY_AT => {
                let page = self.decode_tlv(vm, vm.register(10), PointerType::NoritoBytes)?;
                let base_tlv = self.decode_tlv(vm, vm.register(11), PointerType::Name)?;
                let base = self.decode_name_payload(base_tlv.payload)?;
                validate_declared_state_map_base(vm, &base)?;
                let key = canonical_state_map_key_at(page.payload, &base, vm.register(12))?;
                if let Some(key) = key.as_deref() {
                    validate_declared_state_map_key(vm, &base, key)?;
                }
                let gas = Self::path_gas(
                    page.payload.len().saturating_add(base_tlv.payload.len()),
                    key.as_ref().map_or(0, Vec::len),
                );
                if let Some(key) = key {
                    let ptr = Self::alloc_norito_bytes_tlv(vm, &key)?;
                    vm.set_register(10, ptr);
                } else {
                    vm.set_register(10, 0);
                }
                Ok(gas)
            }
            syscalls::SYSCALL_JSON_ENCODE => {
                // r10 = &Json (Norito-framed) -> r10 = &NoritoBytes (same payload)
                let r10_before = vm.register(10);
                if crate::dev_env::decode_trace_enabled() {
                    eprintln!("[CoreHost] JSON_ENCODE enter r10=0x{r10_before:08x}");
                }
                let tlv = vm.validate_tlv(r10_before)?;
                if tlv.type_id != PointerType::Json {
                    return Err(VMError::NoritoInvalid);
                }
                let policy = vm.syscall_policy();
                if !pointer_abi::is_type_allowed_for_policy(policy, tlv.type_id) {
                    return Err(VMError::AbiTypeNotAllowed {
                        abi: vm.abi_version(),
                        type_id: tlv.type_id as u16,
                    });
                }
                let input_len = tlv.payload.len();
                let json: Json =
                    decode_canonical_norito(tlv.payload).map_err(|_| VMError::DecodeError)?;
                let body = encode_canonical_norito(&json)?;
                Self::validate_codec_output_payload_len(body.len())?;
                let mut out = Vec::with_capacity(7 + body.len() + 32);
                out.extend_from_slice(&(PointerType::NoritoBytes as u16).to_be_bytes());
                out.push(1);
                out.extend_from_slice(&(body.len() as u32).to_be_bytes());
                out.extend_from_slice(&body);
                let h: [u8; 32] = IrohaHash::new(&body).into();
                out.extend_from_slice(&h);
                let p = vm.alloc_host_tlv(&out)?;
                vm.set_register(10, p);
                if crate::dev_env::decode_trace_enabled() {
                    eprintln!("[CoreHost] JSON_ENCODE exit r10=0x{p:08x}");
                }
                Ok(Self::json_gas(input_len, body.len()))
            }
            syscalls::SYSCALL_JSON_DECODE => {
                // r10 = &NoritoBytes(canonical Json frame) -> r10 = &Json
                let r10_before = vm.register(10);
                if crate::dev_env::decode_trace_enabled() {
                    eprintln!("[CoreHost] JSON_DECODE enter r10=0x{r10_before:08x}");
                }
                if r10_before == 0 {
                    vm.set_register(10, 0);
                    return Ok(Self::json_gas(0, 0));
                }
                let tlv = self.decode_tlv(vm, r10_before, PointerType::NoritoBytes)?;
                let input_len = tlv.payload.len();
                let json: Json =
                    decode_canonical_norito(tlv.payload).map_err(|_| VMError::DecodeError)?;
                let body = encode_canonical_norito(&json)?;
                Self::validate_codec_output_payload_len(body.len())?;
                let mut out = Vec::with_capacity(7 + body.len() + 32);
                out.extend_from_slice(&(PointerType::Json as u16).to_be_bytes());
                out.push(1);
                out.extend_from_slice(&(body.len() as u32).to_be_bytes());
                out.extend_from_slice(&body);
                let h: [u8; 32] = IrohaHash::new(&body).into();
                out.extend_from_slice(&h);
                let p = vm.alloc_host_tlv(&out)?;
                vm.set_register(10, p);
                if crate::dev_env::decode_trace_enabled() {
                    eprintln!("[CoreHost] JSON_DECODE exit r10=0x{p:08x}");
                }
                Ok(Self::json_gas(input_len, body.len()))
            }
            syscalls::SYSCALL_JSON_OBJECT => {
                let out_json = Json::from(njson::Value::Object(njson::Map::new()));
                let body = encode_canonical_norito(&out_json)?;
                Self::validate_codec_output_payload_len(body.len())?;
                let mut out = Vec::with_capacity(7 + body.len() + 32);
                out.extend_from_slice(&(PointerType::Json as u16).to_be_bytes());
                out.push(1);
                out.extend_from_slice(&(body.len() as u32).to_be_bytes());
                out.extend_from_slice(&body);
                let h: [u8; 32] = IrohaHash::new(&body).into();
                out.extend_from_slice(&h);
                let p = vm.alloc_host_tlv(&out)?;
                vm.set_register(10, p);
                Ok(Self::json_gas(0, body.len()))
            }
            syscalls::SYSCALL_JSON_SET_I64
            | syscalls::SYSCALL_JSON_SET_ACCOUNT_ID
            | syscalls::SYSCALL_JSON_SET_I64_DIRECT
            | syscalls::SYSCALL_JSON_SET_ACCOUNT_ID_DIRECT => {
                let direct = number != syscalls::canonical_helper_syscall(number);
                let json_tlv = if direct {
                    self.decode_tlv(vm, vm.register(10), PointerType::Json)?
                } else {
                    let json_tlv = vm.validate_tlv(vm.register(10))?;
                    if json_tlv.type_id != PointerType::Json {
                        return Err(VMError::NoritoInvalid);
                    }
                    let policy = vm.syscall_policy();
                    if !pointer_abi::is_type_allowed_for_policy(policy, json_tlv.type_id) {
                        return Err(VMError::AbiTypeNotAllowed {
                            abi: vm.abi_version(),
                            type_id: json_tlv.type_id as u16,
                        });
                    }
                    json_tlv
                };
                let key_tlv = if direct {
                    self.decode_tlv(vm, vm.register(11), PointerType::Name)?
                } else {
                    let key_tlv = vm.validate_tlv(vm.register(11))?;
                    if key_tlv.type_id != PointerType::Name {
                        return Err(VMError::NoritoInvalid);
                    }
                    let policy = vm.syscall_policy();
                    if !pointer_abi::is_type_allowed_for_policy(policy, key_tlv.type_id) {
                        return Err(VMError::AbiTypeNotAllowed {
                            abi: vm.abi_version(),
                            type_id: key_tlv.type_id as u16,
                        });
                    }
                    key_tlv
                };

                let json: Json =
                    decode_canonical_norito(json_tlv.payload).map_err(|_| VMError::DecodeError)?;
                let mut input_len = json_tlv.payload.len().saturating_add(key_tlv.payload.len());
                let value: njson::Value = json
                    .try_into_any_norito()
                    .map_err(|_| VMError::DecodeError)?;
                let mut obj = match value {
                    njson::Value::Object(map) => map,
                    _ => return Err(VMError::DecodeError),
                };
                let key_name: Name =
                    decode_canonical_norito(key_tlv.payload).map_err(|_| VMError::DecodeError)?;

                let field = match syscalls::canonical_helper_syscall(number) {
                    syscalls::SYSCALL_JSON_SET_I64 => {
                        input_len = input_len.saturating_add(core::mem::size_of::<i64>());
                        njson::Value::from(vm.register(12) as i64)
                    }
                    syscalls::SYSCALL_JSON_SET_ACCOUNT_ID => {
                        let value_tlv = if direct {
                            self.decode_tlv(vm, vm.register(12), PointerType::AccountId)?
                        } else {
                            let value_tlv = vm.validate_tlv(vm.register(12))?;
                            if value_tlv.type_id != PointerType::AccountId {
                                return Err(VMError::NoritoInvalid);
                            }
                            let policy = vm.syscall_policy();
                            if !pointer_abi::is_type_allowed_for_policy(policy, value_tlv.type_id) {
                                return Err(VMError::AbiTypeNotAllowed {
                                    abi: vm.abi_version(),
                                    type_id: value_tlv.type_id as u16,
                                });
                            }
                            value_tlv
                        };
                        input_len = input_len.saturating_add(value_tlv.payload.len());
                        let account: AccountId = decode_canonical_norito(value_tlv.payload)
                            .map_err(|_| VMError::DecodeError)?;
                        njson::Value::from(account.to_string())
                    }
                    _ => return Err(VMError::UnknownSyscall(number)),
                };

                obj.insert(key_name.to_string(), field);
                let out_json = Json::from(njson::Value::Object(obj));
                let body = encode_canonical_norito(&out_json)?;
                Self::validate_codec_output_payload_len(body.len())?;
                let mut out = Vec::with_capacity(7 + body.len() + 32);
                out.extend_from_slice(&(PointerType::Json as u16).to_be_bytes());
                out.push(1);
                out.extend_from_slice(&(body.len() as u32).to_be_bytes());
                out.extend_from_slice(&body);
                let h: [u8; 32] = IrohaHash::new(&body).into();
                out.extend_from_slice(&h);
                let p = vm.alloc_host_tlv(&out)?;
                vm.set_register(10, p);
                Ok(Self::json_gas(input_len, body.len()))
            }
            syscalls::SYSCALL_TLV_LEN => {
                // r10 = &TLV -> r10 = payload length
                let addr = vm.register(10);
                if addr == 0 {
                    vm.set_register(10, 0);
                    return Ok(Self::tlv_len_gas(0));
                }
                let tlv = vm.validate_tlv(addr)?;
                let policy = vm.syscall_policy();
                if !pointer_abi::is_type_allowed_for_policy(policy, tlv.type_id) {
                    return Err(VMError::AbiTypeNotAllowed {
                        abi: vm.abi_version(),
                        type_id: tlv.type_id as u16,
                    });
                }
                let payload_len = tlv.payload.len();
                vm.set_register(10, payload_len as u64);
                Ok(Self::tlv_len_gas(payload_len))
            }
            syscalls::SYSCALL_DECODE_ARGUMENT_RECORD => {
                crate::argument_record::decode_argument_record(vm)
            }
            syscalls::SYSCALL_STATE_VALUE_ENCODE => {
                crate::state_value_runtime::encode_state_value(vm, Self::resolve_code_tlv_addr)
            }
            syscalls::SYSCALL_STATE_VALUE_DECODE => {
                crate::state_value_runtime::decode_state_value(vm, Self::resolve_code_tlv_addr)
            }
            syscalls::SYSCALL_NORMALIZE_NORITO_BYTES => crate::host::normalize_norito_bytes(vm),
            syscalls::SYSCALL_SCHEMA_ENCODE | syscalls::SYSCALL_SCHEMA_ENCODE_DIRECT => {
                // r10 = &Name schema; r11 = &Json -> r10 = &NoritoBytes (schema-typed)
                let direct = number == syscalls::SYSCALL_SCHEMA_ENCODE_DIRECT;
                let s_tlv = if direct {
                    self.decode_tlv(vm, vm.register(10), PointerType::Name)?
                } else {
                    let tlv = vm.validate_tlv(vm.register(10))?;
                    if tlv.type_id != PointerType::Name {
                        return Err(VMError::NoritoInvalid);
                    }
                    tlv
                };
                let v_tlv = if direct {
                    self.decode_tlv(vm, vm.register(11), PointerType::Json)?
                } else {
                    let tlv = vm.validate_tlv(vm.register(11))?;
                    if tlv.type_id != PointerType::Json {
                        return Err(VMError::NoritoInvalid);
                    }
                    tlv
                };
                let schema = self.decode_name_payload(s_tlv.payload)?.to_string();
                let json: Json =
                    decode_canonical_norito(v_tlv.payload).map_err(|_| VMError::DecodeError)?;
                let input_len = v_tlv.payload.len();
                if let Some(bytes) = self.schema.encode_json(&schema, json.get().as_bytes()) {
                    if crate::dev_env::decode_trace_enabled() {
                        // Try immediate roundtrip for known schemas to validate encoding
                        let roundtrip_ok = match schema.as_str() {
                            "Order" => {
                                #[derive(norito::Decode, norito::Encode, Clone, Debug)]
                                struct Order {
                                    qty: i64,
                                    side: String,
                                }
                                norito::decode_from_bytes::<Order>(&bytes).is_ok()
                            }
                            "OrderByTime" => {
                                #[derive(norito::Decode, norito::Encode, Clone, Debug)]
                                struct OrderByTime {
                                    qty: i64,
                                    side: String,
                                    tif: u32,
                                }
                                norito::decode_from_bytes::<OrderByTime>(&bytes).is_ok()
                            }
                            _ => true,
                        };
                        eprintln!(
                            "[CoreHost] SCHEMA_ENCODE immediate_roundtrip schema={schema} ok={roundtrip_ok} len={len}",
                            len = bytes.len()
                        );
                    }
                    Self::validate_codec_output_payload_len(bytes.len())?;
                    let gas = Self::schema_gas(input_len, bytes.len());
                    preflight_reserved_syscall_gas(vm, gas)?;
                    let mut out = Vec::with_capacity(7 + bytes.len() + 32);
                    out.extend_from_slice(&(PointerType::NoritoBytes as u16).to_be_bytes());
                    out.push(1);
                    out.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
                    out.extend_from_slice(&bytes);
                    let h: [u8; 32] = IrohaHash::new(&bytes).into();
                    out.extend_from_slice(&h);
                    let p = vm.alloc_host_tlv(&out)?;
                    vm.set_register(10, p);
                    if crate::dev_env::decode_trace_enabled() {
                        eprintln!(
                            "[CoreHost] SCHEMA_ENCODE exit r10=0x{p:08x} bytes={len}",
                            len = bytes.len()
                        );
                    }
                    Ok(gas)
                } else {
                    Err(VMError::NoritoInvalid)
                }
            }
            syscalls::SYSCALL_SCHEMA_DECODE | syscalls::SYSCALL_SCHEMA_DECODE_DIRECT => {
                // r10 = &Name schema; r11 = &NoritoBytes -> r10 = &Json (Norito-framed)
                let direct = number == syscalls::SYSCALL_SCHEMA_DECODE_DIRECT;
                let s_tlv = if direct {
                    self.decode_tlv(vm, vm.register(10), PointerType::Name)?
                } else {
                    let s_tlv = vm.validate_tlv(vm.register(10))?;
                    if s_tlv.type_id != PointerType::Name {
                        return Err(VMError::NoritoInvalid);
                    }
                    let policy = vm.syscall_policy();
                    if !pointer_abi::is_type_allowed_for_policy(policy, s_tlv.type_id) {
                        return Err(VMError::AbiTypeNotAllowed {
                            abi: vm.abi_version(),
                            type_id: s_tlv.type_id as u16,
                        });
                    }
                    s_tlv
                };
                let b_tlv = if direct {
                    self.decode_tlv(vm, vm.register(11), PointerType::NoritoBytes)?
                } else {
                    let b_tlv = vm.validate_tlv(vm.register(11))?;
                    if b_tlv.type_id != PointerType::NoritoBytes {
                        return Err(VMError::NoritoInvalid);
                    }
                    let policy = vm.syscall_policy();
                    if !pointer_abi::is_type_allowed_for_policy(policy, b_tlv.type_id) {
                        return Err(VMError::AbiTypeNotAllowed {
                            abi: vm.abi_version(),
                            type_id: b_tlv.type_id as u16,
                        });
                    }
                    b_tlv
                };
                let schema = self.decode_name_payload(s_tlv.payload)?.to_string();
                let input_len = b_tlv.payload.len();
                if crate::dev_env::decode_trace_enabled() {
                    eprintln!(
                        "[CoreHost] SCHEMA_DECODE enter schema={} b_len={len}",
                        schema,
                        len = input_len
                    );
                }
                if let Some(min) = self.schema.decode_to_json(&schema, b_tlv.payload) {
                    let json_str =
                        core::str::from_utf8(&min).map_err(|_| VMError::NoritoInvalid)?;
                    let json =
                        Json::from_str_norito(json_str).map_err(|_| VMError::NoritoInvalid)?;
                    let body = encode_canonical_norito(&json)?;
                    Self::validate_codec_output_payload_len(body.len())?;
                    let gas = Self::schema_gas(input_len, body.len());
                    preflight_reserved_syscall_gas(vm, gas)?;
                    let mut out = Vec::with_capacity(7 + body.len() + 32);
                    out.extend_from_slice(&(PointerType::Json as u16).to_be_bytes());
                    out.push(1);
                    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
                    out.extend_from_slice(&body);
                    let h: [u8; 32] = IrohaHash::new(&body).into();
                    out.extend_from_slice(&h);
                    let p = vm.alloc_host_tlv(&out)?;
                    vm.set_register(10, p);
                    Ok(gas)
                } else {
                    Err(VMError::NoritoInvalid)
                }
            }
            syscalls::SYSCALL_SCHEMA_INFO | syscalls::SYSCALL_SCHEMA_INFO_DIRECT => {
                // r10 = &Name (base or exact) -> r10 = &Json {current: {name,id,version}, versions:[{name,id,version}...]}
                let tlv = if number == syscalls::SYSCALL_SCHEMA_INFO_DIRECT {
                    self.decode_tlv(vm, vm.register(10), PointerType::Name)?
                } else {
                    let tlv = vm.validate_tlv(vm.register(10))?;
                    if tlv.type_id != PointerType::Name {
                        return Err(VMError::NoritoInvalid);
                    }
                    tlv
                };
                let input_len = tlv.payload.len();
                let name = self.decode_name_payload(tlv.payload)?;
                let raw = name.as_ref();
                let family = self
                    .schema
                    .resolve_family(raw)
                    .ok_or(VMError::NoritoInvalid)?;
                let (cur_name, cur_info) =
                    self.schema.current(&family).ok_or(VMError::NoritoInvalid)?;
                let list = self
                    .schema
                    .list_versions(&family)
                    .ok_or(VMError::NoritoInvalid)?;
                let current = {
                    let mut map = njson::Map::new();
                    map.insert("name".to_owned(), njson::Value::from(cur_name));
                    map.insert(
                        "id".to_owned(),
                        njson::Value::from(hex::encode(cur_info.id)),
                    );
                    map.insert("version".to_owned(), njson::Value::from(cur_info.version));
                    njson::Value::Object(map)
                };
                let mut vers = Vec::new();
                for (n, i) in list {
                    let mut map = njson::Map::new();
                    map.insert("name".to_owned(), njson::Value::from(n));
                    map.insert("id".to_owned(), njson::Value::from(hex::encode(i.id)));
                    map.insert("version".to_owned(), njson::Value::from(i.version));
                    vers.push(njson::Value::Object(map));
                }
                let body_value = {
                    let mut map = njson::Map::new();
                    map.insert("current".to_owned(), current);
                    map.insert("versions".to_owned(), njson::Value::Array(vers));
                    njson::Value::Object(map)
                };
                let json = Json::from(&body_value);
                let body = encode_canonical_norito(&json)?;
                Self::validate_codec_output_payload_len(body.len())?;
                let gas = Self::schema_gas(input_len, body.len());
                preflight_reserved_syscall_gas(vm, gas)?;
                let mut out = Vec::with_capacity(7 + body.len() + 32);
                out.extend_from_slice(&(PointerType::Json as u16).to_be_bytes());
                out.push(1);
                out.extend_from_slice(&(body.len() as u32).to_be_bytes());
                out.extend_from_slice(&body);
                let h: [u8; 32] = IrohaHash::new(&body).into();
                out.extend_from_slice(&h);
                let p = vm.alloc_host_tlv(&out)?;
                vm.set_register(10, p);
                Ok(gas)
            }
            syscalls::SYSCALL_NAME_DECODE => {
                // r10 = &NoritoBytes(canonical Name) -> r10 = &Name
                let r10_before = vm.register(10);
                if r10_before == 0 {
                    vm.set_register(10, 0);
                    return Ok(Self::name_decode_gas(0, 0));
                }
                let tlv = vm.validate_tlv(r10_before)?;
                if tlv.type_id != PointerType::NoritoBytes {
                    return Err(VMError::NoritoInvalid);
                }
                // Enforce ABI policy allows NoritoBytes as input
                let policy = vm.syscall_policy();
                if !pointer_abi::is_type_allowed_for_policy(policy, tlv.type_id) {
                    return Err(VMError::AbiTypeNotAllowed {
                        abi: vm.abi_version(),
                        type_id: tlv.type_id as u16,
                    });
                }
                let input_len = tlv.payload.len();
                let name: Name =
                    decode_canonical_norito(tlv.payload).map_err(|_| VMError::DecodeError)?;
                // Build a host-owned Name TLV using the normalized form.
                let body = encode_canonical_norito(&name)?;
                Self::validate_codec_output_payload_len(body.len())?;
                let mut out = Vec::with_capacity(7 + body.len() + 32);
                out.extend_from_slice(&(PointerType::Name as u16).to_be_bytes());
                out.push(1);
                out.extend_from_slice(&(body.len() as u32).to_be_bytes());
                out.extend_from_slice(&body);
                let h: [u8; 32] = IrohaHash::new(&body).into();
                out.extend_from_slice(&h);
                let p = vm.alloc_host_tlv(&out)?;
                vm.set_register(10, p);
                Ok(Self::name_decode_gas(input_len, body.len()))
            }
            syscalls::SYSCALL_POINTER_TO_NORITO => {
                let original = vm.register(10);
                if original == 0 {
                    return Err(VMError::NoritoInvalid);
                }
                let ptr = Self::resolve_code_tlv_addr(vm, original);
                let tlv = vm.validate_tlv(ptr)?;
                let policy = vm.syscall_policy();
                if !pointer_abi::is_type_allowed_for_policy(policy, tlv.type_id) {
                    return Err(VMError::AbiTypeNotAllowed {
                        abi: vm.abi_version(),
                        type_id: tlv.type_id as u16,
                    });
                }
                let mut body = Vec::with_capacity(2 + 1 + 4 + tlv.payload.len() + 32);
                body.extend_from_slice(&(tlv.type_id_raw().to_be_bytes()));
                body.push(tlv.version);
                body.extend_from_slice(&(tlv.payload.len() as u32).to_be_bytes());
                body.extend_from_slice(tlv.payload);
                let inner_hash: [u8; 32] = iroha_crypto::Hash::new(tlv.payload).into();
                body.extend_from_slice(&inner_hash);
                let mut out = Vec::with_capacity(7 + body.len() + 32);
                out.extend_from_slice(&(PointerType::NoritoBytes as u16).to_be_bytes());
                out.push(1);
                out.extend_from_slice(&(body.len() as u32).to_be_bytes());
                out.extend_from_slice(&body);
                let h: [u8; 32] = iroha_crypto::Hash::new(&body).into();
                out.extend_from_slice(&h);
                let p = vm.alloc_host_tlv(&out)?;
                vm.set_register(10, p);
                Ok(Self::pointer_gas(body.len()))
            }
            syscalls::SYSCALL_POINTER_FROM_NORITO => {
                if vm.register(10) == 0 {
                    vm.set_register(10, 0);
                    return Ok(Self::pointer_gas(0));
                }
                let ptr = vm.register(10);
                let tlv = self.decode_tlv(vm, ptr, PointerType::NoritoBytes)?;
                let encoded_len = tlv.payload.len();
                let policy = vm.syscall_policy();
                let (inner_type, inner_version, inner_payload) = {
                    let inner = pointer_abi::validate_tlv_bytes(tlv.payload)?;
                    (inner.type_id, inner.version, inner.payload.to_vec())
                };
                let expected =
                    u16::try_from(vm.register(11)).map_err(|_| VMError::NoritoInvalid)?;
                if expected != 0 && expected != inner_type as u16 {
                    return Err(VMError::NoritoInvalid);
                }
                if !pointer_abi::is_type_allowed_for_policy(policy, inner_type) {
                    return Err(VMError::AbiTypeNotAllowed {
                        abi: vm.abi_version(),
                        type_id: inner_type as u16,
                    });
                }
                let mut out = Vec::with_capacity(7 + inner_payload.len() + 32);
                out.extend_from_slice(&(inner_type as u16).to_be_bytes());
                out.push(inner_version);
                out.extend_from_slice(&(inner_payload.len() as u32).to_be_bytes());
                out.extend_from_slice(&inner_payload);
                let h: [u8; 32] = iroha_crypto::Hash::new(&inner_payload).into();
                out.extend_from_slice(&h);
                let p = vm.alloc_host_tlv(&out)?;
                vm.set_register(10, p);
                Ok(Self::pointer_gas(encoded_len))
            }
            syscalls::SYSCALL_TLV_EQ => {
                let ptr1 = vm.register(10);
                let ptr2 = vm.register(11);
                if ptr1 == 0 && ptr2 == 0 {
                    vm.set_register(10, 1);
                    return Ok(Self::tlv_eq_gas(0, 0));
                }
                if ptr1 == 0 {
                    let right_len = vm.validate_tlv(ptr2)?.payload.len();
                    vm.set_register(10, 0);
                    return Ok(Self::tlv_eq_gas(0, right_len));
                }
                let tlv1 = vm.validate_tlv(ptr1)?;
                let left_len = tlv1.payload.len();
                if ptr2 == 0 {
                    vm.set_register(10, 0);
                    return Ok(Self::tlv_eq_gas(left_len, 0));
                }
                if ptr1 == ptr2 {
                    vm.set_register(10, 1);
                    return Ok(Self::tlv_eq_gas(left_len, 0));
                }
                let tlv2 = vm.validate_tlv(ptr2)?;
                let right_len = tlv2.payload.len();
                let eq = tlv1.type_id == tlv2.type_id
                    && tlv1.version == tlv2.version
                    && tlv1.payload == tlv2.payload;
                vm.set_register(10, if eq { 1 } else { 0 });
                Ok(Self::tlv_eq_gas(left_len, right_len))
            }
            syscalls::SYSCALL_DEBUG_PRINT => {
                let value = vm.register(10);
                if cfg!(any(test, debug_assertions)) {
                    eprintln!("[IVM] debug_print r10={value}");
                }
                Ok(DEBUG_GAS)
            }
            syscalls::SYSCALL_EXIT => {
                let status = vm.register(10);
                vm.request_exit();
                vm.set_register(10, status);
                Ok(DEBUG_GAS)
            }
            syscalls::SYSCALL_ABORT => {
                vm.request_abort();
                Ok(DEBUG_GAS)
            }
            syscalls::SYSCALL_CONTRACT_ABORT => {
                vm.request_contract_abort(vm.register(10));
                Ok(DEBUG_GAS)
            }
            syscalls::SYSCALL_DEBUG_LOG => {
                let ptr = vm.register(10);
                if ptr == 0 {
                    return Ok(DEBUG_GAS);
                }
                let tlv = vm.validate_tlv(Self::resolve_code_tlv_addr(vm, ptr))?;
                let policy = vm.syscall_policy();
                if !pointer_abi::is_type_allowed_for_policy(policy, tlv.type_id) {
                    return Err(VMError::AbiTypeNotAllowed {
                        abi: vm.abi_version(),
                        type_id: tlv.type_id as u16,
                    });
                }
                match tlv.type_id {
                    PointerType::Blob | PointerType::NoritoBytes | PointerType::Json => {
                        if cfg!(any(test, debug_assertions)) {
                            let msg = if tlv.type_id == PointerType::Json {
                                decode_from_bytes::<Json>(tlv.payload)
                                    .map(|json| json.to_string())
                                    .unwrap_or_else(|_| {
                                        core::str::from_utf8(tlv.payload)
                                            .unwrap_or("<non-utf8>")
                                            .to_string()
                                    })
                            } else {
                                core::str::from_utf8(tlv.payload)
                                    .unwrap_or("<non-utf8>")
                                    .to_string()
                            };
                            eprintln!("[IVM] {msg}");
                        }
                        Ok(debug_log_gas(tlv.payload.len()))
                    }
                    _ => Err(VMError::NoritoInvalid),
                }
            }
            syscalls::SYSCALL_SM3_HASH => {
                if !self.sm_enabled {
                    return Err(VMError::PermissionDenied);
                }
                let ptr = vm.register(10);
                if ptr == 0 {
                    return Err(VMError::NoritoInvalid);
                }
                let tlv = self.decode_tlv(vm, ptr, PointerType::Blob)?;
                let payload_len = tlv.payload.len();
                let digest = Sm3Digest::hash(tlv.payload);
                let bytes = digest.as_bytes();
                let addr = Self::alloc_blob_tlv(vm, bytes)?;
                vm.set_register(10, addr);
                Ok(Self::hash_syscall_gas(payload_len))
            }
            syscalls::SYSCALL_SHA256_HASH => {
                let ptr = vm.register(10);
                if ptr == 0 {
                    return Err(VMError::NoritoInvalid);
                }
                let tlv = self.decode_tlv(vm, ptr, PointerType::Blob)?;
                let payload_len = tlv.payload.len();
                let digest = <Sha256 as Sha2Digest>::digest(tlv.payload);
                let addr = Self::alloc_blob_tlv(vm, digest.as_slice())?;
                vm.set_register(10, addr);
                Ok(Self::hash_syscall_gas(payload_len))
            }
            syscalls::SYSCALL_SHA3_HASH => {
                let ptr = vm.register(10);
                if ptr == 0 {
                    return Err(VMError::NoritoInvalid);
                }
                let tlv = self.decode_tlv(vm, ptr, PointerType::Blob)?;
                let payload_len = tlv.payload.len();
                let digest = <Sha3_256 as Sha3Digest>::digest(tlv.payload);
                let addr = Self::alloc_blob_tlv(vm, digest.as_slice())?;
                vm.set_register(10, addr);
                Ok(Self::hash_syscall_gas(payload_len))
            }
            syscalls::SYSCALL_BLAKE2B256_HASH => {
                let ptr = vm.register(10);
                if ptr == 0 {
                    return Err(VMError::NoritoInvalid);
                }
                let tlv = self.decode_tlv(vm, ptr, PointerType::Blob)?;
                let payload_len = tlv.payload.len();
                let digest = Self::blake2b256(tlv.payload);
                let addr = Self::alloc_blob_tlv(vm, &digest)?;
                vm.set_register(10, addr);
                Ok(Self::hash_syscall_gas(payload_len))
            }
            syscalls::SYSCALL_KECCAK256_HASH => {
                let ptr = vm.register(10);
                if ptr == 0 {
                    return Err(VMError::NoritoInvalid);
                }
                let tlv = self.decode_tlv(vm, ptr, PointerType::Blob)?;
                let payload_len = tlv.payload.len();
                let digest = <Keccak256 as Sha3Digest>::digest(tlv.payload);
                let addr = Self::alloc_blob_tlv(vm, digest.as_slice())?;
                vm.set_register(10, addr);
                Ok(Self::hash_syscall_gas(payload_len))
            }
            syscalls::SYSCALL_IROHA_HASH => {
                let ptr = vm.register(10);
                if ptr == 0 {
                    return Err(VMError::NoritoInvalid);
                }
                let tlv = self.decode_tlv(vm, ptr, PointerType::Blob)?;
                let payload_len = tlv.payload.len();
                let digest: [u8; IrohaHash::LENGTH] = IrohaHash::new(tlv.payload).into();
                let addr = Self::alloc_blob_tlv(vm, &digest)?;
                vm.set_register(10, addr);
                Ok(Self::hash_syscall_gas(payload_len))
            }
            syscalls::SYSCALL_SM2_VERIFY
            | syscalls::SYSCALL_SM4_GCM_SEAL
            | syscalls::SYSCALL_SM4_GCM_OPEN
            | syscalls::SYSCALL_SM4_CCM_SEAL
            | syscalls::SYSCALL_SM4_CCM_OPEN => {
                if !self.sm_enabled {
                    return Err(VMError::PermissionDenied);
                }
                let mut default = crate::host::DefaultHost::new().with_sm_enabled(true);
                default.syscall(number, vm)
            }
            syscalls::SYSCALL_UNREGISTER_DOMAIN => {
                // r10 = &DomainId
                Self::expect_tlv(vm, 10, PointerType::DomainId)?;
                Ok(Self::mutation_gas(0))
            }
            syscalls::SYSCALL_TRANSFER_DOMAIN => {
                // r10 = &DomainId, r11 = &AccountId(to)
                Self::expect_tlv(vm, 10, PointerType::DomainId)?;
                Self::expect_tlv(vm, 11, PointerType::AccountId)?;
                Ok(Self::mutation_gas(0))
            }
            syscalls::SYSCALL_SET_ACCOUNT_DETAIL => {
                // r10=&AccountId, r11=&Name, r12=&Json
                Self::expect_tlv(vm, 10, PointerType::AccountId)?;
                Self::expect_tlv(vm, 11, PointerType::Name)?;
                let value_len = Self::expect_tlv_payload_len(vm, 12, PointerType::Json)?;
                Ok(Self::mutation_gas(value_len))
            }
            syscalls::SYSCALL_NFT_MINT_ASSET => {
                // r10=&NftId, r11=&AccountId
                Self::expect_tlv(vm, 10, PointerType::NftId)?;
                Self::expect_tlv(vm, 11, PointerType::AccountId)?;
                Ok(Self::mutation_gas(0))
            }
            syscalls::SYSCALL_NFT_TRANSFER_ASSET => {
                // r10=&AccountId(from), r11=&NftId, r12=&AccountId(to)
                Self::expect_tlv(vm, 10, PointerType::AccountId)?;
                Self::expect_tlv(vm, 11, PointerType::NftId)?;
                Self::expect_tlv(vm, 12, PointerType::AccountId)?;
                Ok(Self::mutation_gas(0))
            }
            syscalls::SYSCALL_TRANSFER_V1 => {
                if self.fastpq_batch_active {
                    self.push_fastpq_batch_entry(vm)
                } else {
                    Err(VMError::PermissionDenied)
                }
            }
            syscalls::SYSCALL_TRANSFER_ASSET_SCOPED => {
                // r10=&AccountId(from), r11=&AccountId(to), r12=&AssetDefinitionId,
                // r13=&Quantity, r14=&DataSpaceId
                Self::expect_tlv(vm, 10, PointerType::AccountId)?;
                Self::expect_tlv(vm, 11, PointerType::AccountId)?;
                Self::expect_tlv(vm, 12, PointerType::AssetDefinitionId)?;
                Self::expect_amount(vm, 13)?;
                Self::expect_tlv(vm, 14, PointerType::DataSpaceId)?;
                Ok(Self::mutation_gas(0))
            }
            syscalls::SYSCALL_TRANSFER_V1_BATCH_BEGIN => self.begin_fastpq_batch(),
            syscalls::SYSCALL_TRANSFER_V1_BATCH_END => self.finish_fastpq_batch(),
            syscalls::SYSCALL_TRANSFER_V1_BATCH_APPLY => self.apply_fastpq_batch(vm),
            syscalls::SYSCALL_NFT_SET_METADATA => {
                // r10=&NftId, r11=&Name, r12=&Json
                Self::expect_tlv(vm, 10, PointerType::NftId)?;
                Self::expect_tlv(vm, 11, PointerType::Name)?;
                Self::expect_tlv(vm, 12, PointerType::Json)?;
                Ok(Self::mutation_gas(0))
            }
            syscalls::SYSCALL_NFT_BURN_ASSET => {
                // r10=&NftId
                Self::expect_tlv(vm, 10, PointerType::NftId)?;
                Ok(Self::mutation_gas(0))
            }
            syscalls::SYSCALL_INPUT_PUBLISH_TLV => {
                // Validate host-owned public TLVs in place; materialize immutable
                // literals into the host arena.
                let original = vm.register(10);
                if original == 0 {
                    vm.set_register(10, 0);
                    return Ok(Self::input_publish_gas(0));
                }
                if original >= Memory::HEAP_START {
                    let tlv = vm.validate_tlv(original)?;
                    let envelope_len = 7usize.saturating_add(tlv.payload.len()).saturating_add(32);
                    return Ok(Self::input_publish_gas(envelope_len));
                }
                let resolved = Self::resolve_literal_pointer(vm, original as usize)
                    .ok_or(VMError::NoritoInvalid)? as u64;
                let bytes_vec = vm.clone_tlv(resolved)?;
                let total = bytes_vec.len();
                let dst = vm.alloc_host_tlv(&bytes_vec)?;
                vm.set_register(10, dst);
                Ok(Self::input_publish_gas(total))
            }
            syscalls::SYSCALL_GET_AUTHORITY | syscalls::SYSCALL_SYSVAR_AUTHORITY => {
                // Return the domainless account subject so contracts can compare
                // authority() against AccountId literals and stored AccountId state.
                const ACCOUNT: &str = "sorauﾛ1PﾉｳﾇmEｴWｵebHﾑ6ﾔﾙｲヰiwuCWErJ7uｽoPGｱﾔnjﾑKﾋTCW2PV";
                let authority = AccountId::parse_encoded(ACCOUNT)
                    .map(iroha_data_model::account::ParsedAccountId::into_account_id)
                    .map_err(|_| VMError::NoritoInvalid)?;
                let payload = encode_canonical_norito(&authority)?;
                let mut tlv = Vec::with_capacity(7 + payload.len() + 32);
                tlv.extend_from_slice(&(PointerType::AccountId as u16).to_be_bytes());
                tlv.push(1);
                tlv.extend_from_slice(&(payload.len() as u32).to_be_bytes());
                tlv.extend_from_slice(&payload);
                let h: [u8; 32] = IrohaHash::new(&payload).into();
                tlv.extend_from_slice(&h);
                let ptr = vm.alloc_host_tlv(&tlv)?;
                vm.set_register(10, ptr);
                Ok(Self::sysvar_gas(payload.len()))
            }
            syscalls::SYSCALL_CURRENT_TIME_MS | syscalls::SYSCALL_SYSVAR_BLOCK_TIME_MS => {
                vm.set_register(10, self.current_time_ms);
                Ok(Self::sysvar_gas(0))
            }
            syscalls::SYSCALL_SYSVAR_BLOCK_HEIGHT => {
                vm.set_register(10, 0);
                Ok(Self::sysvar_gas(0))
            }
            syscalls::SYSCALL_SYSVAR_CHAIN_ID
            | syscalls::SYSCALL_SYSVAR_CONTRACT_ADDRESS
            | syscalls::SYSCALL_SYSVAR_ENTRYPOINT => {
                vm.set_register(10, 0);
                Ok(Self::sysvar_gas(0))
            }
            syscalls::SYSCALL_AXT_BEGIN => self.handle_axt_begin(vm),
            syscalls::SYSCALL_AXT_TOUCH => self.handle_axt_touch(vm),
            syscalls::SYSCALL_VERIFY_DS_PROOF => self.handle_axt_verify_ds_proof(vm),
            syscalls::SYSCALL_USE_ASSET_HANDLE => self.handle_axt_use_asset_handle(vm),
            syscalls::SYSCALL_AXT_COMMIT => self.handle_axt_commit(vm),
            _ => Err(Self::unsupported_syscall_error(number)),
        }
    }

    fn as_any(&mut self) -> &mut dyn core::any::Any
    where
        Self: 'static,
    {
        self
    }

    fn begin_tx(&mut self, _declared: &crate::parallel::StateAccessSet) -> Result<(), VMError> {
        self.access_log.read_keys.clear();
        self.access_log.write_keys.clear();
        self.access_log.reg_tags.clear();
        self.access_log.state_writes.clear();
        Ok(())
    }

    fn checkpoint(&self) -> Option<Box<dyn core::any::Any + Send>> {
        Some(Box::new(CoreHostSnapshot {
            state: self.state.checkpoint(),
            axt_state: self.axt_state.clone(),
            axt_policy: Arc::clone(&self.axt_policy),
            axt_policy_snapshot: self.axt_policy_snapshot.clone(),
            axt_proof_cache: self.axt_proof_cache.clone(),
            axt_proof_cache_slot: self.axt_proof_cache_slot,
            slot_length_ms: self.slot_length_ms,
            max_clock_skew_ms: self.max_clock_skew_ms,
            axt_active: self.axt_active,
            fastpq_batch_active: self.fastpq_batch_active,
            fastpq_batch_has_entries: self.fastpq_batch_has_entries,
            sm_enabled: self.sm_enabled,
            current_time_ms: self.current_time_ms,
            access_log: self.access_log.clone(),
        }))
    }

    fn restore(&mut self, snapshot: &dyn core::any::Any) -> bool {
        if let Some(saved) = snapshot.downcast_ref::<CoreHostSnapshot>() {
            let _ = self.state.restore(&saved.state);
            self.axt_state = saved.axt_state.clone();
            self.axt_policy = Arc::clone(&saved.axt_policy);
            self.axt_policy_snapshot = saved.axt_policy_snapshot.clone();
            self.axt_proof_cache = saved.axt_proof_cache.clone();
            self.axt_proof_cache_slot = saved.axt_proof_cache_slot;
            self.slot_length_ms = saved.slot_length_ms;
            self.max_clock_skew_ms = saved.max_clock_skew_ms;
            self.axt_active = saved.axt_active;
            self.fastpq_batch_active = saved.fastpq_batch_active;
            self.fastpq_batch_has_entries = saved.fastpq_batch_has_entries;
            self.sm_enabled = saved.sm_enabled;
            self.current_time_ms = saved.current_time_ms;
            self.access_log = saved.access_log.clone();
            return true;
        }
        false
    }

    fn access_logging_supported(&self) -> bool {
        true
    }

    fn finish_tx(&mut self) -> Result<crate::host::AccessLog, VMError> {
        Ok(self.access_log.clone())
    }
}

#[cfg(test)]
mod tests;
