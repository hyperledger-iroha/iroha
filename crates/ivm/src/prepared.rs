//! Immutable, validated contract programs prepared for repeated IVM execution.
use crate::error::VmTrap;
use crate::{
    ProgramMetadata, VMError,
    cache_memory::{MemoryReservation, SharedValue},
    ivm::{DecodedLiteralTable, PreparedProgram},
    metadata::{EmbeddedContractInterfaceV1, EmbeddedEntrypointDescriptor},
};
use iroha_crypto::Hash;
use iroha_data_model::{
    events::EventFilterBox,
    smart_contract::manifest::{ContractManifest, TriggerDescriptor},
};
use std::fmt;
mod control_flow;
pub(crate) use control_flow::PreparedControlFlow;
use control_flow::PreparedControlFlowNode;
mod entrypoints;
use entrypoints::Entrypoints;
mod owner;
mod scalar_literal;
use owner::{PreparedOwner, PreparedShell};

pub(crate) struct PreparedContractParts {
    pub(crate) artifact: crate::cache_memory::SharedAllocation<u8>,
    pub(crate) metadata: ProgramMetadata,
    pub(crate) profile: crate::IvmProfileId,
    pub(crate) manifest: ContractManifest,
    pub(crate) header_len: usize,
    pub(crate) code_offset: usize,
    pub(crate) code_hash: Hash,
    pub(crate) contract_interface: SharedValue<EmbeddedContractInterfaceV1>,
    pub(crate) literal_table: DecodedLiteralTable,
    pub(crate) prepared_program: PreparedProgram,
    pub(crate) control_flow: PreparedControlFlow,
}
struct PreparedContractInner {
    artifact: crate::cache_memory::SharedAllocation<u8>,
    metadata: ProgramMetadata,
    profile: crate::IvmProfileId,
    manifest: SharedValue<ContractManifest>,
    header_len: usize,
    code_offset: usize,
    instruction_entry_pc: u64,
    code_hash: Hash,
    contract_interface: SharedValue<EmbeddedContractInterfaceV1>,
    entrypoints: Entrypoints,
    literal_table: DecodedLiteralTable,
    prepared_program: PreparedProgram,
    control_flow: PreparedControlFlow,
    reservation: MemoryReservation,
}
/// Immutable validated contract artifact ready for repeated IVM loading.
///
/// Cloning this value shares one immutable allocation owner. The complete deployable image,
/// decoded interface, literal index, prepared instruction stream, and validated
/// control-flow boundaries are shared by every runtime instance.
#[derive(Clone)]
pub struct PreparedContract {
    inner: PreparedOwner,
}
/// Direct, exclusively owned allocations even when nested metadata can be
/// shared independently. These disjoint backings fit in the address space.
pub(crate) trait DirectMetadataBytes {
    fn direct_bytes(&self) -> usize;
    fn triggers_mut(&mut self) -> impl Iterator<Item = &mut TriggerDescriptor>;
}

fn vector_bytes<T>(values: &Vec<T>) -> usize {
    values.capacity() * size_of::<T>()
}

impl DirectMetadataBytes for EmbeddedContractInterfaceV1 {
    fn triggers_mut(&mut self) -> impl Iterator<Item = &mut TriggerDescriptor> {
        self.entrypoints
            .iter_mut()
            .flat_map(|entry| &mut entry.triggers)
    }

    fn direct_bytes(&self) -> usize {
        self.seiyaku_name.capacity()
            + self.compiler_fingerprint.capacity()
            + vector_bytes(&self.permissions)
            + vector_bytes(&self.events)
            + vector_bytes(&self.kotoba)
            + vector_bytes(&self.entrypoints)
            + vector_bytes(&self.callables)
            + vector_bytes(&self.states)
            + vector_bytes(&self.error_types)
            + vector_bytes(&self.enum_types)
            + vector_bytes(&self.error_messages)
    }
}

impl DirectMetadataBytes for ContractManifest {
    fn triggers_mut(&mut self) -> impl Iterator<Item = &mut TriggerDescriptor> {
        self.entrypoints
            .iter_mut()
            .flatten()
            .flat_map(|entry| &mut entry.triggers)
    }

    fn direct_bytes(&self) -> usize {
        self.seiyaku_name.as_ref().map_or(0, String::capacity)
            + self
                .compiler_fingerprint
                .as_ref()
                .map_or(0, String::capacity)
            + vector_bytes(&self.permissions)
            + vector_bytes(&self.events)
            + vector_bytes(&self.enum_types)
            + self.entrypoints.as_ref().map_or(0, vector_bytes)
            + self.states.as_ref().map_or(0, vector_bytes)
            + self.error_types.as_ref().map_or(0, vector_bytes)
            + self.error_messages.as_ref().map_or(0, vector_bytes)
            + self.kotoba.as_ref().map_or(0, vector_bytes)
    }
}

fn cold_metadata<T: DirectMetadataBytes>(value: T) -> SharedValue<T> {
    let direct_bytes = value.direct_bytes();
    SharedValue::new_partial(value, direct_bytes)
}

/// Normalize native metadata into a measured, immutable allocation owner.
///
/// Norito reports cumulative allocator requests, including temporary decode
/// storage. Keeping that conservative charge until the last owner drops avoids
/// estimating native metadata from encoded byte lengths. A local normalization
/// failure makes the original admitted value uncacheable; it cannot invalidate it.
pub(crate) fn shared_metadata<T>(mut value: T) -> SharedValue<T>
where
    T: norito::NoritoSerialize + PartialEq + DirectMetadataBytes,
    for<'de> T: norito::NoritoDeserialize<'de>,
{
    // Time filters are Copy. Other filters and explicit authorities may
    // independently share allocations outside this aggregate reservation.
    if !value.triggers_mut().all(|trigger| {
        trigger.authority.is_none() && matches!(trigger.filter, EventFilterBox::Time(_))
    }) {
        return cold_metadata(value);
    }
    let limits =
        norito::core::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, usize::MAX);
    let measured = norito::to_bytes(&value).ok().and_then(|bytes| {
        let (decoded, usage) = norito::core::with_decode_limits_measured(limits, || {
            norito::decode_from_bytes_with_limits::<T>(&bytes, limits)
        });
        decoded
            .ok()
            .map(|decoded| (decoded, usage.total_allocated_bytes()))
    });
    // Only the fresh, measured decode can be isolated. Its tree nodes,
    // names, text and shared control blocks are covered by the decode charge.
    // On any failure discard the entire candidate, including any isolated
    // prefix, and keep the original admitted value untouched and cold.
    if let Some((mut decoded, heap_bytes)) = measured
        && decoded == value
        && decoded
            .triggers_mut()
            .all(|trigger| trigger.metadata.try_isolate_for_aggregate())
    {
        return SharedValue::new(decoded, Some(heap_bytes));
    }
    cold_metadata(value)
}
impl PreparedContract {
    pub(crate) fn from_parts(
        parts: PreparedContractParts,
        budget: Option<&iroha_allocation::AllocationBudget>,
    ) -> Result<Self, VMError> {
        let instruction_entry_pc = parts
            .code_offset
            .checked_sub(parts.header_len)
            .and_then(|offset| u64::try_from(offset).ok())
            .ok_or(VMError::Trap(VmTrap::DecodeError))?;
        let (shell, reservation) = PreparedShell::reserve(budget)?;
        let entrypoints = Entrypoints::prepare(
            &parts.contract_interface.entrypoints,
            crate::ivm_cache::ValidatedInstructions::from_admitted(
                parts
                    .artifact
                    .get(parts.code_offset..)
                    .ok_or(VMError::Trap(VmTrap::DecodeError))?,
            ),
            &parts.control_flow,
            instruction_entry_pc,
            budget,
        )?;
        Ok(Self {
            inner: shell.initialize(PreparedContractInner {
                artifact: parts.artifact,
                metadata: parts.metadata,
                profile: parts.profile,
                manifest: shared_metadata(parts.manifest),
                header_len: parts.header_len,
                code_offset: parts.code_offset,
                instruction_entry_pc,
                code_hash: parts.code_hash,
                contract_interface: parts.contract_interface,
                entrypoints,
                literal_table: parts.literal_table,
                prepared_program: parts.prepared_program,
                control_flow: parts.control_flow,
                reservation,
            }),
        })
    }
    /// Whether two prepared handles share the same immutable allocation owner.
    #[must_use]
    pub fn ptr_eq(this: &Self, other: &Self) -> bool {
        PreparedOwner::ptr_eq(&this.inner, &other.inner)
    }
    /// Whether both immutable metadata owners have complete allocation measurements.
    ///
    /// A cache cannot retain an unmeasured owner, even after evicting other entries.
    /// Measured metadata still requires ordinary retention admission.
    #[must_use]
    pub fn has_measured_metadata(&self) -> bool {
        self.inner.contract_interface.allocation_bytes().is_some()
            && self.inner.manifest.allocation_bytes().is_some()
    }
    /// Attempt nonblocking retention of the prepared program's shared allocations.
    ///
    /// A false result only disables caching; the program remains valid and executable.
    pub fn try_retain_allocations(&self) -> bool {
        self.has_measured_metadata()
            && self.inner.contract_interface.try_retain()
            && self.inner.manifest.try_retain()
            && self.inner.reservation.try_retain()
            && self.inner.entrypoints.try_retain()
            && self.inner.artifact.try_retain()
            && self.inner.prepared_program.try_retain()
            && self.inner.literal_table.try_retain()
            && self.inner.control_flow.boundaries.try_retain()
            && self.inner.control_flow.nodes.try_retain()
    }
    /// Return the canonical full-artifact hash used as the preparation key.
    #[must_use]
    pub fn code_hash(&self) -> Hash {
        self.inner.code_hash
    }
    /// Return the complete canonical deployable `.to` image.
    #[must_use]
    pub fn artifact(&self) -> &[u8] {
        &self.inner.artifact
    }
    /// Clone the shared complete canonical deployable `.to` image.
    ///
    /// This is intended for asynchronous consumers that must retain the
    /// artifact after the prepared-contract borrow ends. Cloning the returned
    /// handle does not copy the artifact bytes and keeps their memory charge alive.
    #[must_use]
    pub fn shared_artifact(&self) -> crate::cache_memory::SharedAllocation<u8> {
        self.inner.artifact.clone()
    }
    /// Return the parsed execution metadata.
    #[must_use]
    pub fn metadata(&self) -> &ProgramMetadata {
        &self.inner.metadata
    }
    /// Exact named host policy authenticated at artifact admission.
    #[must_use]
    pub fn syscall_policy(&self) -> crate::SyscallPolicy {
        self.inner.profile.policy()
    }
    /// Compiled identity of the profile this contract was admitted and prepared under.
    ///
    /// Caches bind it into their keys: a contract prepared for one profile is never a valid
    /// result for another, whatever its code hash.
    #[must_use]
    pub fn profile_id(&self) -> crate::IvmProfileId {
        self.inner.profile
    }
    /// Return the manifest derived from the validated artifact.
    ///
    /// The manifest is retained with the prepared contract so admission and request paths can
    /// compare security claims without reparsing or re-decoding the deployable image.
    #[must_use]
    pub fn manifest(&self) -> &ContractManifest {
        &self.inner.manifest
    }
    /// Return the fixed metadata-header length.
    #[must_use]
    pub fn header_len(&self) -> usize {
        self.inner.header_len
    }
    /// Return the artifact offset of the executable instruction stream.
    #[must_use]
    pub fn code_offset(&self) -> usize {
        self.inner.code_offset
    }
    /// Return the decoded, validated contract interface.
    #[must_use]
    pub fn contract_interface(&self) -> &EmbeddedContractInterfaceV1 {
        &self.inner.contract_interface
    }
    pub(crate) fn shared_contract_interface(&self) -> SharedValue<EmbeddedContractInterfaceV1> {
        self.inner.contract_interface.clone()
    }
    /// Resolve an entrypoint to its absolute PC in IVM code memory.
    #[must_use]
    pub fn entrypoint_pc(&self, name: &str) -> Option<u64> {
        self.inner
            .entrypoints
            .get(&self.inner.contract_interface.entrypoints, name)
            .map(|entrypoint| entrypoint.absolute_pc)
    }
    /// Resolve an entrypoint descriptor without reparsing the embedded interface.
    #[must_use]
    pub fn entrypoint_descriptor(&self, name: &str) -> Option<&EmbeddedEntrypointDescriptor> {
        let index = self
            .inner
            .entrypoints
            .get(&self.inner.contract_interface.entrypoints, name)?
            .descriptor_index;
        self.inner.contract_interface.entrypoints.get(index)
    }
    /// Return whether validated bytecode reachable from `name` reads a private witness.
    ///
    /// This fact is derived from the complete decoded call graph while the
    /// immutable contract is prepared; it never trusts a CNTR effect claim.
    #[must_use]
    pub fn entrypoint_requires_private_inputs(&self, name: &str) -> Option<bool> {
        self.inner
            .entrypoints
            .get(&self.inner.contract_interface.entrypoints, name)
            .map(|entrypoint| entrypoint.requires_private_inputs)
    }
    /// Return the validated relative instruction boundaries.
    #[must_use]
    pub fn instruction_boundaries(&self) -> &[u64] {
        &self.inner.control_flow.boundaries
    }
    /// Return whether `relative_pc` is a validated instruction boundary.
    #[must_use]
    pub fn is_instruction_boundary(&self, relative_pc: u64) -> bool {
        self.inner
            .control_flow
            .boundaries
            .binary_search(&relative_pc)
            .is_ok()
    }
    /// Return statically known successor PCs for a relative instruction PC.
    ///
    /// An empty slice represents a halt, return, or unverifiable indirect edge.
    #[must_use]
    pub fn control_flow_successors(&self, relative_pc: u64) -> Option<&[u64]> {
        self.inner
            .control_flow
            .node(relative_pc)
            .map(PreparedControlFlowNode::successors)
    }
    /// Return whether a relative instruction has an indirect control-flow edge.
    #[must_use]
    pub fn has_indirect_control_flow(&self, relative_pc: u64) -> bool {
        self.inner
            .control_flow
            .node(relative_pc)
            .is_some_and(|node| node.has_indirect_successor)
    }
    pub(crate) fn code_region(&self) -> &[u8] {
        &self.inner.artifact[self.inner.header_len..]
    }
    /// Return the absolute PC of the first executable instruction in IVM code memory.
    #[inline]
    #[must_use]
    pub fn instruction_entry_pc(&self) -> u64 {
        self.inner.instruction_entry_pc
    }
    pub(crate) fn literal_table(&self) -> &DecodedLiteralTable {
        &self.inner.literal_table
    }
    /// Borrow the verified executable words without retaining a second instruction array.
    pub(crate) fn instructions(&self) -> crate::ivm_cache::ValidatedInstructions<'_> {
        crate::ivm_cache::ValidatedInstructions::from_admitted(
            &self.artifact()[self.code_offset()..],
        )
    }
    pub(crate) fn prepared_program(&self) -> &PreparedProgram {
        &self.inner.prepared_program
    }
}
impl AsRef<PreparedContract> for PreparedContract {
    fn as_ref(&self) -> &PreparedContract {
        self
    }
}
impl fmt::Debug for PreparedContract {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PreparedContract")
            .field("code_hash", &self.inner.code_hash)
            .field("header_len", &self.inner.header_len)
            .field("code_offset", &self.inner.code_offset)
            .field("seiyaku_name", &self.inner.contract_interface.seiyaku_name)
            .field("entrypoint_count", &self.inner.entrypoints.len())
            .field("instructions", &self.instructions().len())
            .finish()
    }
}

#[cfg(test)]
mod allocation_tests {
    use super::{cold_metadata, shared_metadata};

    impl super::DirectMetadataBytes for Vec<String> {
        fn triggers_mut(&mut self) -> impl Iterator<Item = &mut super::TriggerDescriptor> {
            std::iter::empty()
        }

        fn direct_bytes(&self) -> usize {
            super::vector_bytes(self)
        }
    }

    #[test]
    fn prepared_metadata_eligibility_is_independent_of_cache_pressure() {
        let _limits = crate::ivm_cache::CacheLimitsGuard::new(crate::ivm_cache::CacheLimits {
            capacity: 4,
            max_bytes: usize::MAX,
            max_decoded_ops: 0,
        });
        let compiler = kotodama_lang::compiler::Compiler::new();
        for (source, measured) in [
            (
                "seiyaku Simple { view fn answer() authorize(anyone) -> bool { true } }",
                true,
            ),
            (include_str!("../fixtures/koto_v1/kotodama/049.ko"), true),
            (
                "seiyaku Mixed { permission Run; kotoage fn run() authorize(Run) {}
                    trigger tick -> run { on time pre_commit; }
                    trigger other -> run { on data any; }
                }",
                false,
            ),
        ] {
            let bytes = compiler.compile_source(source).unwrap();
            let contract = crate::prepare_contract(std::sync::Arc::from(bytes)).unwrap();
            assert_eq!(contract.has_measured_metadata(), measured);
            assert_eq!(contract.try_retain_allocations(), measured);
        }
    }

    #[test]
    fn cold_metadata_counts_direct_capacity_until_the_last_borrower() {
        use crate::cache_memory::{GuardBudgetScope, memory_stats};

        let artifact = kotodama_lang::compiler::Compiler::new()
            .compile_source(
                "seiyaku ColdOwners { permission Run; kotoage fn alpha() authorize(Run) {} }",
            )
            .unwrap();
        let prepared = crate::prepare_contract(std::sync::Arc::from(artifact)).unwrap();
        let _scope = GuardBudgetScope::enter();
        let compact = (
            cold_metadata(prepared.contract_interface().clone()),
            cold_metadata(prepared.manifest().clone()),
        );
        let compact_bytes = memory_stats().active_bytes;
        let mut interface = prepared.contract_interface().clone();
        let mut manifest = prepared.manifest().clone();
        interface.entrypoints.reserve_exact(16);
        manifest
            .compiler_fingerprint
            .as_mut()
            .unwrap()
            .reserve_exact(8192);
        let growth = (interface.entrypoints.capacity() - compact.0.entrypoints.capacity())
            * std::mem::size_of_val(&interface.entrypoints[0])
            + (manifest.compiler_fingerprint.as_ref().unwrap().capacity()
                - compact.1.compiler_fingerprint.as_ref().unwrap().capacity());
        assert!(growth > 0);
        drop(compact);
        assert_eq!(memory_stats().active_bytes, 0);

        // Exercise both cold paths: a nonexclusive interface and a manifest
        // whose optional normalization cannot allocate in the outer scope.
        let interface = cold_metadata(interface);
        let limits =
            norito::core::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX);
        let manifest = norito::core::with_decode_limits_scope(limits, || shared_metadata(manifest));
        assert_eq!(interface.as_ref(), prepared.contract_interface());
        assert_eq!(manifest.as_ref(), prepared.manifest());
        assert_eq!(interface.allocation_bytes(), None);
        assert_eq!(manifest.allocation_bytes(), None);
        assert!(!interface.try_retain());
        assert!(!manifest.try_retain());
        let active = memory_stats();
        assert_eq!(active.active_bytes, compact_bytes + growth);
        assert_eq!(active.peak_reserved_bytes, active.active_bytes);
        assert_eq!(active.unmeasured_active_owners, 2);
        let borrowers = (interface.clone(), manifest.clone());
        drop((interface, manifest));
        assert_eq!(memory_stats(), active);
        drop(borrowers);
        assert_eq!(memory_stats().active_bytes, 0);
        assert_eq!(memory_stats().unmeasured_active_owners, 0);
    }

    #[test]
    fn time_trigger_clones_detach_from_both_measured_owners() {
        let bytes = kotodama_lang::compiler::Compiler::new()
            .compile_source(
                r#"seiyaku Timers {
                    permission Run;
                    kotoage fn run() authorize(Run) {}
                    trigger tick -> run {
                        on time pre_commit;
                        metadata { tag: "alpha"; count: 2; }
                    }
                    trigger daily -> run {
                        on time schedule(start_ms: 1000, period_ms: 60000);
                        metadata { enabled: true; }
                    }
                }"#,
            )
            .unwrap();
        let prepared = crate::prepare_contract(std::sync::Arc::from(bytes)).unwrap();
        assert!(prepared.has_measured_metadata());
        let interface = &prepared.contract_interface().entrypoints[0].triggers;
        let manifest = &prepared.manifest().entrypoints.as_ref().unwrap()[0].triggers;
        assert_eq!(interface, manifest);
        assert_eq!(interface.len(), 2);
        for (left, right) in interface.iter().zip(manifest) {
            assert!(!left.metadata.is_empty());
            for (key, json) in left.metadata.iter() {
                assert!(!json.ptr_eq(right.metadata.get(key).unwrap()));
            }
        }
        let mut escaped = Vec::new();
        for trigger in interface.iter().chain(manifest) {
            let plain = trigger.clone();
            let admitted = trigger.metadata.try_clone_for_admission().unwrap();
            for (key, json) in trigger.metadata.iter() {
                for copy in [&plain.metadata, &admitted] {
                    let child = copy.get(key).unwrap();
                    assert_eq!(child, json);
                    assert!(!child.ptr_eq(json));
                    assert!(child.ptr_eq(&child.clone()));
                }
            }
            escaped.push((plain.metadata, admitted));
        }
        drop(prepared);
        for (plain, admitted) in escaped {
            assert_eq!(plain, admitted);
        }
    }

    #[test]
    fn explicit_authority_and_failed_normalization_keep_original_triggers_cold() {
        let bytes = kotodama_lang::compiler::Compiler::new()
            .compile_source(include_str!("../fixtures/koto_v1/kotodama/049.ko"))
            .unwrap();
        let admitted = crate::contract_artifact::verify_contract_artifact(&bytes).unwrap();
        let mut interface = admitted.contract_interface;
        let mut manifest = admitted.manifest;
        let original = interface.entrypoints[0].triggers[0].metadata.clone();
        let limits =
            norito::core::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX);
        let cold =
            norito::core::with_decode_limits_scope(limits, || shared_metadata(interface.clone()));
        assert!(!cold.try_retain());
        assert_eq!(cold.allocation_bytes(), None);
        let metadata = &cold.entrypoints[0].triggers[0].metadata;
        for (key, json) in original.iter() {
            assert!(json.ptr_eq(metadata.get(key).unwrap()));
        }

        let authority = iroha_data_model::account::AccountId::new(
            "ed012059C8A4DA1EBB5380F74ABA51F502714652FDCCE9611FAFB9904E4A3C4D382774"
                .parse()
                .unwrap(),
        );
        interface.entrypoints[0].triggers[0].authority = Some(authority.clone());
        manifest.entrypoints.as_mut().unwrap()[0].triggers[0].authority = Some(authority);
        assert_eq!(shared_metadata(interface).allocation_bytes(), None);
        assert_eq!(shared_metadata(manifest).allocation_bytes(), None);
    }

    #[test]
    fn metadata_normalization_measures_native_storage_and_preserves_values() {
        let mut nested = String::with_capacity(16_384);
        nested.push_str("retained interface");
        let mut source = Vec::with_capacity(1024);
        source.push(nested);
        let normalized = shared_metadata(source);
        assert_eq!(normalized.as_ref(), &["retained interface".to_owned()]);
        let native_bytes = normalized.capacity() * std::mem::size_of::<String>()
            + normalized.iter().map(String::capacity).sum::<usize>();
        assert!(
            normalized
                .allocation_bytes()
                .expect("measured Norito allocations")
                >= native_bytes
        );
        // Normalizing removes producer spare capacity without deriving the
        // retained footprint from the wire encoding's byte length.
        assert!(normalized.capacity() < 1024);
        assert!(normalized[0].capacity() < 16_384);
        let borrower = normalized.clone();
        drop(normalized);
        assert_eq!(borrower[0], "retained interface");
    }
}
