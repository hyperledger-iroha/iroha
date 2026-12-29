//! IVM host policies for the 48-byte ABI V1 program header.
//!
//! The root selection, deployed binding or captured invocation supplies the
//! expected profile. Offline inspection can read a declared hash but cannot
//! authorize an invocation. All policies share the same ISA and metering rules.

use crate::error::VmTrap;
use crate::{
    SyscallPolicy, VMError,
    error::HostOutputResource,
    metadata::{
        HEADER_ABI_HASH_OFFSET, HEADER_ABI_VERSION_OFFSET, HEADER_BUDGET_OFFSET, HEADER_SIZE,
    },
};
use iroha_data_model::{
    executor::fault::IvmFaultKindV1,
    ivm_c10::{IvmFaultKindC10V1, NumericFaultC10V1},
};
use std::sync::OnceLock;

/// Fixed-header geometry shared by all host profiles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeaderLayout {
    /// Length of the fixed header in artifact bytes.
    pub size: usize,
    /// Offset of the little-endian `u64` ZK trace bound (`max_cycles`).
    pub budget_offset: usize,
    /// Offset of the ABI version byte.
    pub abi_version_offset: usize,
    /// Offset of the 32-byte ABI descriptor hash, which ends the header.
    pub abi_hash_offset: usize,
}

impl HeaderLayout {
    /// The ABI descriptor hash an artifact declares in this layout.
    ///
    /// Only the header parser authenticates the fields. This reads a fixed position.
    #[must_use]
    pub fn advertised_abi_hash<'a>(&self, artifact: &'a [u8]) -> Option<&'a [u8; 32]> {
        artifact
            .get(self.abi_hash_offset..self.size)
            .and_then(|hash| <&[u8; 32]>::try_from(hash).ok())
    }
}

/// Fixed-header geometry shared by all IVM artifacts.
pub const HEADER_LAYOUT: HeaderLayout = HeaderLayout {
    size: HEADER_SIZE,
    budget_offset: HEADER_BUDGET_OFFSET,
    abi_version_offset: HEADER_ABI_VERSION_OFFSET,
    abi_hash_offset: HEADER_ABI_HASH_OFFSET,
};

/// Project each execution trap onto the executor wire type.
pub(crate) fn executor_fault_kind(error: &VMError) -> Option<IvmFaultKindV1> {
    use IvmFaultKindV1 as F;
    Some(match error.unmetered_trap()? {
        VmTrap::OutOfGas | VmTrap::SyscallOutOfGas { .. } => F::OutOfGas,
        VmTrap::OutOfMemory => F::MemoryLimitExceeded,
        VmTrap::MemoryAccessViolation { .. } => F::MemoryAccessViolation,
        VmTrap::MisalignedAccess { .. } => F::MisalignedAccess,
        VmTrap::MemoryOutOfBounds => F::MemoryOutOfBounds,
        VmTrap::DecodeError => F::DecodeError,
        VmTrap::InvalidOpcode(_) => F::InvalidOpcode,
        VmTrap::UnknownSyscall(_) => F::UnknownSyscall,
        VmTrap::NotImplemented { .. } => F::UnsupportedSyscall,
        VmTrap::GasCostOverflow => F::GasCostOverflow,
        VmTrap::NumericFault(code) => F::Numeric(*code),
        VmTrap::PointerAbiFault(code) => F::PointerAbi(*code),
        VmTrap::AssertionFailed => F::AssertionFailed,
        VmTrap::ExceededMaxCycles => F::ExceededMaxCycles,
        VmTrap::InvalidMetadata => F::InvalidMetadata,
        VmTrap::MissingHalt => F::MissingHalt,
        VmTrap::NullifierAlreadyUsed => F::NullifierAlreadyUsed,
        VmTrap::PermissionDenied => F::PermissionDenied,
        VmTrap::ReentrantCall => F::ReentrantCall,
        VmTrap::CallDepthExceeded => F::CallDepthExceeded,
        // C10-only faults the executor wire enum cannot name (see `VMError::fault_kind`).
        VmTrap::ControlFlowViolation | VmTrap::RegisterIntegerOverflow => return None,
        VmTrap::PrivacyViolation => F::PrivacyViolation,
        VmTrap::RegisterOutOfBounds => F::RegisterOutOfBounds,
        VmTrap::NoritoInvalid => F::NoritoInvalid,
        VmTrap::AbiTypeNotAllowed { .. } => F::AbiTypeNotAllowed,
        VmTrap::HostOutputBudgetExceeded {
            resource: HostOutputResource::Items,
            ..
        } => F::HostOutputItemsExceeded,
        VmTrap::HostOutputBudgetExceeded {
            resource: HostOutputResource::Bytes,
            ..
        } => F::HostOutputBytesExceeded,
        VmTrap::AmxBudgetExceeded { .. } => F::AmxBudgetExceeded,
        VmTrap::ContractAbort { .. }
        | VmTrap::UnsupportedProgramVersion { .. }
        | VmTrap::UnsupportedProgramFeatureBits { .. }
        | VmTrap::UnsupportedProgramAbiVersion { .. }
        | VmTrap::MissingMaxCycles
        | VmTrap::MaxCyclesWithoutZk { .. }
        | VmTrap::ArtifactAbiHashMismatch { .. }
        | VmTrap::GenericSyscallNotAllowed { .. } => return None,
        VmTrap::Metered { .. } => unreachable!("as_unmetered removes metering wrappers"),
    })
}

/// Project a deterministic execution fault onto the complete IVM wire family.
/// Admission errors, application rejections and local resource refusals have no fault.
#[must_use]
pub fn c10_wire_fault_kind(error: &VMError) -> Option<IvmFaultKindC10V1> {
    match error.unmetered_trap()? {
        VmTrap::ControlFlowViolation => Some(IvmFaultKindC10V1::ControlFlowViolation),
        VmTrap::RegisterIntegerOverflow => Some(IvmFaultKindC10V1::Numeric(
            NumericFaultC10V1::RegisterIntegerOverflow,
        )),
        _ => executor_fault_kind(error).and_then(c10_kind_of_shared),
    }
}

/// The C10 value of a fault kind both families name.
fn c10_kind_of_shared(kind: IvmFaultKindV1) -> Option<IvmFaultKindC10V1> {
    use IvmFaultKindC10V1 as C;
    use IvmFaultKindV1 as B;
    Some(match kind {
        B::OutOfGas => C::OutOfGas,
        B::MemoryLimitExceeded => C::MemoryLimitExceeded,
        B::MemoryAccessViolation => C::MemoryAccessViolation,
        B::MisalignedAccess => C::MisalignedAccess,
        B::MemoryOutOfBounds => C::MemoryOutOfBounds,
        B::DecodeError => C::DecodeError,
        B::InvalidOpcode => C::InvalidOpcode,
        B::UnknownSyscall => C::UnknownSyscall,
        B::UnsupportedSyscall => C::UnsupportedSyscall,
        B::GasCostOverflow => C::GasCostOverflow,
        B::Numeric(code) => C::Numeric(NumericFaultC10V1::from(code)),
        B::PointerAbi(code) => C::PointerAbi(code),
        B::AssertionFailed => C::AssertionFailed,
        B::ExceededMaxCycles => C::ExceededMaxCycles,
        B::InvalidMetadata => C::InvalidMetadata,
        B::MissingHalt => C::MissingHalt,
        B::NullifierAlreadyUsed => C::NullifierAlreadyUsed,
        B::PermissionDenied => C::PermissionDenied,
        B::PrivacyViolation => C::PrivacyViolation,
        B::RegisterOutOfBounds => C::RegisterOutOfBounds,
        B::NoritoInvalid => C::NoritoInvalid,
        B::AbiTypeNotAllowed => C::AbiTypeNotAllowed,
        B::HostOutputItemsExceeded => C::HostOutputItemsExceeded,
        B::HostOutputBytesExceeded => C::HostOutputBytesExceeded,
        B::AmxBudgetExceeded => C::AmxBudgetExceeded,
        B::ReentrantCall => C::ReentrantCall,
        B::CallDepthExceeded => C::CallDepthExceeded,
        B::InvalidVectorLength | B::VectorExtensionDisabled | B::ZkExtensionDisabled => {
            return None;
        }
    })
}

/// Compiled identity of an implemented host policy.
///
/// Node-local caches bind this identity into their keys, so an object prepared for one profile
/// is never served to another. It is not a wire value and has no codec.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct IvmProfileId {
    policy: SyscallPolicy,
}

impl IvmProfileId {
    /// Every selectable host profile, in descriptor order.
    pub const IMPLEMENTED: [Self; 4] = [
        Self::C10_ABI_V1,
        Self::C10_RUNTIME_LIFECYCLE,
        Self::C10_GENERIC_CARRIER,
        Self::C10_AXT_PAIR,
    ];

    /// ABI V1 for ordinary programs and contracts.
    pub const C10_ABI_V1: Self = Self::of_policy(SyscallPolicy::AbiV1);

    /// ABI V1 with contract runtime obligation operations.
    pub const C10_RUNTIME_LIFECYCLE: Self = Self::of_policy(SyscallPolicy::AbiV1RuntimeLifecycle);

    /// Restricted descriptor-selected carrier instructions.
    pub const C10_GENERIC_CARRIER: Self = Self::of_policy(SyscallPolicy::AbiV1GenericCarrier);

    /// Contract ABI V1 with the governed joint AXT spend operation.
    pub const C10_AXT_PAIR: Self = Self::of_policy(SyscallPolicy::AbiV1AxtPair);

    /// Resolve a named host policy.
    #[must_use]
    pub const fn of_policy(policy: SyscallPolicy) -> Self {
        Self { policy }
    }

    /// Named host policy of this profile.
    #[must_use]
    pub const fn policy(self) -> SyscallPolicy {
        self.policy
    }

    /// ABI descriptor hash of this profile, computed once per process.
    #[must_use]
    pub fn abi_hash(self) -> [u8; 32] {
        static ABI_V1: OnceLock<[u8; 32]> = OnceLock::new();
        static RUNTIME_LIFECYCLE: OnceLock<[u8; 32]> = OnceLock::new();
        static GENERIC_CARRIER: OnceLock<[u8; 32]> = OnceLock::new();
        static AXT_PAIR: OnceLock<[u8; 32]> = OnceLock::new();
        static ORACLE: OnceLock<[u8; 32]> = OnceLock::new();
        let cached = match self.policy {
            SyscallPolicy::AbiV1 => &ABI_V1,
            SyscallPolicy::AbiV1RuntimeLifecycle => &RUNTIME_LIFECYCLE,
            SyscallPolicy::AbiV1GenericCarrier => &GENERIC_CARRIER,
            SyscallPolicy::AbiV1Oracle => &ORACLE,
            SyscallPolicy::AbiV1AxtPair => &AXT_PAIR,
        };
        *cached.get_or_init(|| crate::syscalls::hash_abi_descriptor(self.policy))
    }

    /// Resolve a host profile by its exact descriptor hash.
    #[must_use]
    pub fn of_abi_hash(hash: &[u8; 32]) -> Option<Self> {
        Self::IMPLEMENTED
            .into_iter()
            .find(|profile| profile.abi_hash() == *hash)
    }

    /// Inspect an artifact's fixed header without authorizing execution.
    #[must_use]
    pub fn declared(artifact: &[u8]) -> Option<Self> {
        HEADER_LAYOUT
            .advertised_abi_hash(artifact)
            .and_then(Self::of_abi_hash)
    }
}

impl From<SyscallPolicy> for IvmProfileId {
    fn from(policy: SyscallPolicy) -> Self {
        Self::of_policy(policy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::{VmDeferral, VmErrorRef, VmTrap};
    use crate::{
        error::{ExecutionDeferral, Perm, VerificationRefusal},
        metadata::ProgramMetadata,
        numeric::{NumericFaultV1, PointerAbiFaultV1},
    };
    use iroha_data_model::executor::fault::IvmFaultKindV1 as F;

    /// Position of a variant in the declaration of [`VMError`]. The exhaustive match makes a new
    /// variant fail to compile here until the projection table below names it.
    fn variant_index(error: &VMError) -> usize {
        match error {
            VMError::Deferred(VmDeferral::ExecutionDeferred(_)) => 0,
            VMError::Deferred(VmDeferral::AllocationDeferred(_)) => 1,
            VMError::Deferred(VmDeferral::DecodeDeferred(_)) => 2,
            VMError::Deferred(VmDeferral::AllocatorDeferred(_)) => 3,
            VMError::Deferred(VmDeferral::VerificationDeferred(_)) => 4,
            VMError::Trap(VmTrap::Metered { .. }) => 5,
            VMError::Trap(VmTrap::OutOfGas) => 6,
            VMError::Trap(VmTrap::OutOfMemory) => 7,
            VMError::Trap(VmTrap::MemoryAccessViolation { .. }) => 8,
            VMError::Trap(VmTrap::MisalignedAccess { .. }) => 9,
            VMError::Trap(VmTrap::MemoryOutOfBounds) => 10,
            VMError::Trap(VmTrap::DecodeError) => 11,
            VMError::Trap(VmTrap::InvalidOpcode(_)) => 12,
            VMError::Trap(VmTrap::UnknownSyscall(_)) => 13,
            VMError::Deferred(VmDeferral::HostUnavailable) => 14,
            VMError::Trap(VmTrap::NotImplemented { .. }) => 15,
            VMError::Deferred(VmDeferral::SyscallGasQuoteExceeded { .. }) => 16,
            VMError::Deferred(VmDeferral::SyscallMeteringModeMismatch { .. }) => 17,
            VMError::Trap(VmTrap::GasCostOverflow) => 18,
            VMError::Trap(VmTrap::SyscallOutOfGas { .. }) => 19,
            VMError::Trap(VmTrap::NumericFault(_)) => 20,
            VMError::Trap(VmTrap::PointerAbiFault(_)) => 21,
            VMError::Trap(VmTrap::AssertionFailed) => 22,
            VMError::Trap(VmTrap::ContractAbort { .. }) => 23,
            VMError::Trap(VmTrap::ExceededMaxCycles) => 24,
            VMError::Trap(VmTrap::InvalidMetadata) => 25,
            VMError::Trap(VmTrap::UnsupportedProgramVersion { .. }) => 26,
            VMError::Trap(VmTrap::UnsupportedProgramFeatureBits { .. }) => 27,
            VMError::Trap(VmTrap::UnsupportedProgramAbiVersion { .. }) => 28,
            VMError::Trap(VmTrap::MissingMaxCycles) => 29,
            VMError::Trap(VmTrap::MaxCyclesWithoutZk { .. }) => 30,
            VMError::Trap(VmTrap::ArtifactAbiHashMismatch { .. }) => 31,
            VMError::Trap(VmTrap::GenericSyscallNotAllowed { .. }) => 32,
            VMError::Trap(VmTrap::MissingHalt) => 33,
            VMError::Trap(VmTrap::NullifierAlreadyUsed) => 34,
            VMError::Trap(VmTrap::PermissionDenied) => 35,
            VMError::Trap(VmTrap::ReentrantCall) => 36,
            VMError::Trap(VmTrap::CallDepthExceeded) => 37,
            VMError::Trap(VmTrap::ControlFlowViolation) => 38,
            VMError::Trap(VmTrap::PrivacyViolation) => 39,
            VMError::Trap(VmTrap::RegisterOutOfBounds) => 40,
            VMError::Trap(VmTrap::NoritoInvalid) => 41,
            VMError::Trap(VmTrap::AbiTypeNotAllowed { .. }) => 42,
            VMError::Trap(VmTrap::HostOutputBudgetExceeded { .. }) => 43,
            VMError::Trap(VmTrap::AmxBudgetExceeded { .. }) => 44,
            VMError::Trap(VmTrap::RegisterIntegerOverflow) => 45,
        }
    }
    const VARIANTS: usize = 46;

    /// One or more values of every [`VMError`] variant with the expected executor fault kind.
    /// The table is written out and does not call the projection.
    fn projection_table() -> Vec<(VMError, Option<IvmFaultKindV1>)> {
        let budget = iroha_allocation::AllocationBudget::new(1);
        let occupied = budget
            .try_reserve_bytes(1)
            .expect("reserve the whole budget");
        let refusal = budget
            .try_reserve_bytes(1)
            .expect_err("an exhausted budget refuses");
        drop(occupied);
        let bytes = norito::encode_canonical(&vec![7_u8; 16]).expect("encode sample");
        let decoded = norito::core::with_decode_limits_scope(
            norito::core::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX),
            || {
                norito::decode_canonical_for_admission::<Vec<u8>>(
                    &bytes,
                    norito::canonical_decode_limits(bytes.len()),
                )
            },
        )
        .expect_err("a zero allocation limit refuses locally")
        .into_local_refusal()
        .expect("local refusal");
        vec![
            (
                VMError::Deferred(VmDeferral::ExecutionDeferred(
                    ExecutionDeferral::AllocationUnavailable,
                )),
                None,
            ),
            (
                VMError::Deferred(VmDeferral::AllocationDeferred(refusal)),
                None,
            ),
            (
                VMError::Deferred(VmDeferral::DecodeDeferred(decoded.clone())),
                None,
            ),
            (
                VMError::Deferred(VmDeferral::AllocatorDeferred(
                    iroha_allocation::AllocatorRefusal::try_from(
                        iroha_allocation::ChargedBufferError::Allocator { requested_bytes: 1 },
                    )
                    .expect("allocator refusal"),
                )),
                None,
            ),
            (
                VMError::Deferred(VmDeferral::VerificationDeferred(
                    VerificationRefusal::from_decode_refusal(decoded),
                )),
                None,
            ),
            (
                VMError::metered(1, VMError::Trap(VmTrap::OutOfGas)),
                Some(F::OutOfGas),
            ),
            (
                VMError::metered(1, VMError::Deferred(VmDeferral::HostUnavailable)),
                None,
            ),
            (VMError::Trap(VmTrap::OutOfGas), Some(F::OutOfGas)),
            (
                VMError::Trap(VmTrap::OutOfMemory),
                Some(F::MemoryLimitExceeded),
            ),
            (
                VMError::Trap(VmTrap::MemoryAccessViolation {
                    addr: 0,
                    perm: Perm::READ,
                }),
                Some(F::MemoryAccessViolation),
            ),
            (
                VMError::Trap(VmTrap::MisalignedAccess { addr: 1 }),
                Some(F::MisalignedAccess),
            ),
            (
                VMError::Trap(VmTrap::MemoryOutOfBounds),
                Some(F::MemoryOutOfBounds),
            ),
            (VMError::Trap(VmTrap::DecodeError), Some(F::DecodeError)),
            (
                VMError::Trap(VmTrap::InvalidOpcode(0)),
                Some(F::InvalidOpcode),
            ),
            (
                VMError::Trap(VmTrap::UnknownSyscall(0)),
                Some(F::UnknownSyscall),
            ),
            (VMError::Deferred(VmDeferral::HostUnavailable), None),
            (
                VMError::Trap(VmTrap::NotImplemented { syscall: 0 }),
                Some(F::UnsupportedSyscall),
            ),
            (
                VMError::Deferred(VmDeferral::SyscallGasQuoteExceeded {
                    quoted: 1,
                    actual: 2,
                }),
                None,
            ),
            (
                VMError::Deferred(VmDeferral::SyscallMeteringModeMismatch { syscall: 0 }),
                None,
            ),
            (
                VMError::Trap(VmTrap::GasCostOverflow),
                Some(F::GasCostOverflow),
            ),
            (
                VMError::Trap(VmTrap::SyscallOutOfGas {
                    syscall: 0,
                    phase: 0,
                }),
                Some(F::OutOfGas),
            ),
            (
                VMError::Trap(VmTrap::NumericFault(NumericFaultV1::DivisionByZero)),
                Some(F::Numeric(NumericFaultV1::DivisionByZero)),
            ),
            (
                VMError::Trap(VmTrap::PointerAbiFault(PointerAbiFaultV1::WrongType)),
                Some(F::PointerAbi(PointerAbiFaultV1::WrongType)),
            ),
            (
                VMError::Trap(VmTrap::AssertionFailed),
                Some(F::AssertionFailed),
            ),
            (
                VMError::Trap(VmTrap::ContractAbort {
                    contract: "c".into(),
                    name: "n".into(),
                    error_type: "e".into(),
                    schema_hash: [0; 32],
                    code: 1,
                    message: None,
                }),
                None,
            ),
            (
                VMError::Trap(VmTrap::ExceededMaxCycles),
                Some(F::ExceededMaxCycles),
            ),
            (
                VMError::Trap(VmTrap::InvalidMetadata),
                Some(F::InvalidMetadata),
            ),
            (
                VMError::Trap(VmTrap::UnsupportedProgramVersion { major: 9, minor: 9 }),
                None,
            ),
            (
                VMError::Trap(VmTrap::UnsupportedProgramFeatureBits { bits: 0x80 }),
                None,
            ),
            (
                VMError::Trap(VmTrap::UnsupportedProgramAbiVersion { version: 9 }),
                None,
            ),
            (VMError::Trap(VmTrap::MissingMaxCycles), None),
            (
                VMError::Trap(VmTrap::MaxCyclesWithoutZk { max_cycles: 1 }),
                None,
            ),
            (
                VMError::Trap(VmTrap::ArtifactAbiHashMismatch {
                    expected: [0; 32],
                    actual: [1; 32],
                }),
                None,
            ),
            (
                VMError::Trap(VmTrap::GenericSyscallNotAllowed { syscall: 0 }),
                None,
            ),
            (VMError::Trap(VmTrap::MissingHalt), Some(F::MissingHalt)),
            (
                VMError::Trap(VmTrap::NullifierAlreadyUsed),
                Some(F::NullifierAlreadyUsed),
            ),
            (
                VMError::Trap(VmTrap::PermissionDenied),
                Some(F::PermissionDenied),
            ),
            (VMError::Trap(VmTrap::ReentrantCall), Some(F::ReentrantCall)),
            (
                VMError::Trap(VmTrap::CallDepthExceeded),
                Some(F::CallDepthExceeded),
            ),
            // C10-only faults the executor wire enum cannot name.
            (VMError::Trap(VmTrap::ControlFlowViolation), None),
            (VMError::Trap(VmTrap::RegisterIntegerOverflow), None),
            (
                VMError::Trap(VmTrap::PrivacyViolation),
                Some(F::PrivacyViolation),
            ),
            (
                VMError::Trap(VmTrap::RegisterOutOfBounds),
                Some(F::RegisterOutOfBounds),
            ),
            (VMError::Trap(VmTrap::NoritoInvalid), Some(F::NoritoInvalid)),
            (
                VMError::Trap(VmTrap::AbiTypeNotAllowed { abi: 1, type_id: 0 }),
                Some(F::AbiTypeNotAllowed),
            ),
            (
                VMError::Trap(VmTrap::HostOutputBudgetExceeded {
                    resource: HostOutputResource::Items,
                    attempted: 2,
                    limit: 1,
                }),
                Some(F::HostOutputItemsExceeded),
            ),
            (
                VMError::Trap(VmTrap::HostOutputBudgetExceeded {
                    resource: HostOutputResource::Bytes,
                    attempted: 2,
                    limit: 1,
                }),
                Some(F::HostOutputBytesExceeded),
            ),
            (
                VMError::Trap(VmTrap::AmxBudgetExceeded {
                    dataspace: iroha_model_base::topology::DataSpaceId::UNIVERSAL,
                    stage: iroha_data_model::errors::AmxStage::Commit,
                    elapsed_ms: 2,
                    budget_ms: 1,
                }),
                Some(F::AmxBudgetExceeded),
            ),
        ]
    }

    #[test]
    fn every_named_policy_has_a_distinct_abi_hash() {
        assert_eq!(
            IvmProfileId::IMPLEMENTED,
            [
                IvmProfileId::C10_ABI_V1,
                IvmProfileId::C10_RUNTIME_LIFECYCLE,
                IvmProfileId::C10_GENERIC_CARRIER,
                IvmProfileId::C10_AXT_PAIR,
            ]
        );
        assert_eq!(
            IvmProfileId::of_policy(SyscallPolicy::AbiV1),
            IvmProfileId::C10_ABI_V1
        );
        let mut hashes = std::collections::BTreeSet::new();
        for profile in IvmProfileId::IMPLEMENTED {
            let policy = profile.policy();
            assert!(hashes.insert(profile.abi_hash()));
            assert_eq!(
                IvmProfileId::of_abi_hash(&profile.abi_hash()),
                Some(profile)
            );
            assert_eq!(profile, IvmProfileId::from(policy));
            assert_eq!(profile.policy(), policy);
            assert_eq!(
                profile.abi_hash(),
                crate::syscalls::compute_abi_hash(policy)
            );
            assert_eq!(
                crate::syscalls::policy_for_abi_hash(&profile.abi_hash()),
                Some(policy)
            );
        }
        assert_eq!(IvmProfileId::of_abi_hash(&[0; 32]), None);
    }

    #[test]
    fn declared_profile_reads_only_the_fixed_hash_position() {
        for profile in IvmProfileId::IMPLEMENTED {
            let mut header = ProgramMetadata::default().encode_for_profile(profile);
            assert_eq!(IvmProfileId::declared(&header), Some(profile));
            assert_eq!(IvmProfileId::declared(&header[..HEADER_SIZE - 1]), None);
            header.insert(7, 0);
            assert_eq!(IvmProfileId::declared(&header), None);
        }
    }

    #[test]
    fn header_layout_pins_the_fixed_offsets() {
        let layout = HEADER_LAYOUT;
        assert_eq!(
            layout,
            HeaderLayout {
                size: 48,
                budget_offset: 7,
                abi_version_offset: 15,
                abi_hash_offset: 16,
            }
        );
        assert_eq!(layout.size, HEADER_SIZE);
        assert_eq!(layout.abi_hash_offset + 32, layout.size);
        for profile in IvmProfileId::IMPLEMENTED {
            let header = ProgramMetadata::default().encode_for_policy(profile.policy());
            assert_eq!(header.len(), layout.size);
            assert_eq!(
                layout.advertised_abi_hash(&header),
                Some(&profile.abi_hash())
            );
            assert_eq!(IvmProfileId::declared(&header), Some(profile));
            assert_eq!(
                header[layout.abi_version_offset], 1,
                "all profiles declare ABI version 1"
            );
        }
        let mut unknown = ProgramMetadata::default().encode();
        unknown[layout.abi_hash_offset] ^= 1;
        assert_eq!(IvmProfileId::declared(&unknown), None);
        assert_eq!(
            layout.advertised_abi_hash(&unknown[..layout.size - 1]),
            None
        );
        assert_eq!(layout.advertised_abi_hash(&[]), None);
    }

    #[test]
    fn executor_projection_reproduces_the_wire_fault_kind_of_every_error() {
        let table = projection_table();
        let covered: std::collections::BTreeSet<usize> = table
            .iter()
            .map(|(error, _)| variant_index(error))
            .collect();
        assert_eq!(
            covered,
            (0..VARIANTS).collect(),
            "one sample of every VMError variant"
        );
        for (error, expected) in &table {
            assert_eq!(error.fault_kind(), *expected, "projection of {error:?}");
        }
        for (error, expected) in table {
            if error.execution_deferral().is_some() {
                assert_eq!(expected, None, "a local refusal is never a fault");
            }
            let wrapped = VMError::metered(17, error);
            assert_eq!(
                wrapped.fault_kind(),
                expected,
                "metering keeps the projection"
            );
        }
    }

    #[test]
    fn c10_wire_projection_names_every_c10_fault_in_its_own_family() {
        use IvmFaultKindC10V1 as C;
        for (error, shared) in projection_table() {
            let expected = match error.as_unmetered() {
                VmErrorRef::Trap(VmTrap::ControlFlowViolation) => Some(C::ControlFlowViolation),
                VmErrorRef::Trap(VmTrap::RegisterIntegerOverflow) => {
                    Some(C::Numeric(NumericFaultC10V1::RegisterIntegerOverflow))
                }
                _ => shared.map(|kind| {
                    c10_kind_of_shared(kind).expect("the executor projects only shared kinds")
                }),
            };
            assert_eq!(
                c10_wire_fault_kind(&error),
                expected,
                "projection of {error:?}"
            );
            let wrapped = VMError::metered(5, error);
            assert_eq!(
                c10_wire_fault_kind(&wrapped),
                expected,
                "metering keeps the projection"
            );
        }
        // The shared kinds keep their names; their tags are C10's.
        for tag in 1..=13 {
            let code = NumericFaultV1::from_tag(tag).expect("numeric fault tag");
            assert_eq!(
                c10_wire_fault_kind(&VMError::Trap(VmTrap::NumericFault(code))),
                Some(C::Numeric(NumericFaultC10V1::from(code)))
            );
            assert_eq!(NumericFaultC10V1::from(code).tag(), tag);
        }
        assert_eq!(
            NumericFaultC10V1::RegisterIntegerOverflow.tag(),
            crate::numeric::C10_REGISTER_INTEGER_OVERFLOW_TAG
        );
        for kind in [
            F::InvalidVectorLength,
            F::VectorExtensionDisabled,
            F::ZkExtensionDisabled,
        ] {
            assert_eq!(
                c10_kind_of_shared(kind),
                None,
                "{kind:?} is absent from the IVM wire family"
            );
        }
    }

    #[test]
    fn executor_projection_keeps_every_numeric_and_pointer_fault_tag() {
        for tag in 1..=13 {
            let code = NumericFaultV1::from_tag(tag).expect("numeric fault tag");
            assert_eq!(
                VMError::Trap(VmTrap::NumericFault(code)).fault_kind(),
                Some(F::Numeric(code))
            );
        }
        assert_eq!(
            NumericFaultV1::from_tag(crate::numeric::C10_REGISTER_INTEGER_OVERFLOW_TAG),
            None,
            "the register integer overflow is internal to C10"
        );
        for tag in 1..=11 {
            let code = PointerAbiFaultV1::from_tag(tag).expect("pointer fault tag");
            assert_eq!(
                VMError::Trap(VmTrap::PointerAbiFault(code)).fault_kind(),
                Some(F::PointerAbi(code))
            );
        }
        assert_eq!(PointerAbiFaultV1::from_tag(12), None);
    }
}
