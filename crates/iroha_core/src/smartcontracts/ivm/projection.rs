//! Projection of internal VM failures onto the wire error types.
//!
//! The selected result service determines the wire representation.

use iroha_crypto::Hash;
use iroha_data_model::{
    executor::{ArtifactAbiHashMismatchInfo, IvmAdmissionError, UnsupportedVersionInfo},
    ivm_c10::IvmAdmissionErrorC10V1,
};
use ivm_abi::error::{VmErrorRef, VmTrap};

/// Project a deterministic preparation failure onto the executor admission error.
#[must_use]
pub(crate) fn admission_error(error: ivm::VMError) -> IvmAdmissionError {
    match error {
        ivm::VMError::Trap(VmTrap::UnsupportedProgramVersion { major, minor }) => {
            IvmAdmissionError::UnsupportedVersion(UnsupportedVersionInfo { major, minor })
        }
        ivm::VMError::Trap(VmTrap::UnsupportedProgramFeatureBits { bits }) => {
            IvmAdmissionError::UnsupportedFeatureBits(bits)
        }
        ivm::VMError::Trap(VmTrap::UnsupportedProgramAbiVersion { version }) => {
            IvmAdmissionError::UnsupportedAbiVersion(version)
        }
        ivm::VMError::Trap(VmTrap::MissingMaxCycles) => IvmAdmissionError::MissingMaxCycles,
        ivm::VMError::Trap(VmTrap::ArtifactAbiHashMismatch { expected, actual }) => {
            IvmAdmissionError::ArtifactAbiHashMismatch(ArtifactAbiHashMismatchInfo {
                expected: Hash::prehashed(expected),
                actual: Hash::prehashed(actual),
            })
        }
        ivm::VMError::Trap(VmTrap::GenericSyscallNotAllowed { syscall }) => {
            IvmAdmissionError::GenericSyscallNotAllowed(syscall)
        }
        other => IvmAdmissionError::BytecodeDecodingFailed(other.to_string()),
    }
}

/// Project a deterministic preparation failure onto the governed C10 admission
/// family ([`IvmAdmissionErrorC10V1`], the family of the `iroha.runtime.ivm_c10.v1` addition).
///
/// This is C10's admission rule exactly as C10 defined it: a trace bound without the ZK bit has
/// its own structured reason, and every other failure keeps its display text.
#[must_use]
pub(crate) fn c10_admission_error_v1(
    error: impl core::borrow::Borrow<ivm::VMError>,
) -> IvmAdmissionErrorC10V1 {
    match error.borrow().as_unmetered() {
        VmErrorRef::Trap(VmTrap::UnsupportedProgramVersion { major, minor }) => {
            IvmAdmissionErrorC10V1::UnsupportedVersion(UnsupportedVersionInfo {
                major: *major,
                minor: *minor,
            })
        }
        VmErrorRef::Trap(VmTrap::UnsupportedProgramFeatureBits { bits }) => {
            IvmAdmissionErrorC10V1::UnsupportedFeatureBits(*bits)
        }
        VmErrorRef::Trap(VmTrap::UnsupportedProgramAbiVersion { version }) => {
            IvmAdmissionErrorC10V1::UnsupportedAbiVersion(*version)
        }
        VmErrorRef::Trap(VmTrap::MissingMaxCycles) => IvmAdmissionErrorC10V1::MissingMaxCycles,
        VmErrorRef::Trap(VmTrap::MaxCyclesWithoutZk { max_cycles }) => {
            IvmAdmissionErrorC10V1::MaxCyclesWithoutZk(*max_cycles)
        }
        VmErrorRef::Trap(VmTrap::ArtifactAbiHashMismatch { expected, actual }) => {
            IvmAdmissionErrorC10V1::ArtifactAbiHashMismatch(ArtifactAbiHashMismatchInfo {
                expected: Hash::prehashed(*expected),
                actual: Hash::prehashed(*actual),
            })
        }
        VmErrorRef::Trap(VmTrap::GenericSyscallNotAllowed { syscall }) => {
            IvmAdmissionErrorC10V1::GenericSyscallNotAllowed(*syscall)
        }
        other => IvmAdmissionErrorC10V1::BytecodeDecodingFailed(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ivm_abi::error::VmTrap;

    /// Every preparation failure with an admission reason in both wire families, written out
    /// independently of the projection.
    fn structured_cases() -> Vec<(ivm::VMError, IvmAdmissionError)> {
        vec![
            (
                ivm::VMError::Trap(VmTrap::UnsupportedProgramVersion { major: 9, minor: 8 }),
                IvmAdmissionError::UnsupportedVersion(UnsupportedVersionInfo {
                    major: 9,
                    minor: 8,
                }),
            ),
            (
                ivm::VMError::Trap(VmTrap::UnsupportedProgramFeatureBits { bits: 0x80 }),
                IvmAdmissionError::UnsupportedFeatureBits(0x80),
            ),
            (
                ivm::VMError::Trap(VmTrap::UnsupportedProgramAbiVersion { version: 7 }),
                IvmAdmissionError::UnsupportedAbiVersion(7),
            ),
            (
                ivm::VMError::Trap(VmTrap::ArtifactAbiHashMismatch {
                    expected: [3; 32],
                    actual: [4; 32],
                }),
                IvmAdmissionError::ArtifactAbiHashMismatch(ArtifactAbiHashMismatchInfo {
                    expected: Hash::prehashed([3; 32]),
                    actual: Hash::prehashed([4; 32]),
                }),
            ),
            (
                ivm::VMError::Trap(VmTrap::GenericSyscallNotAllowed { syscall: 0x51 }),
                IvmAdmissionError::GenericSyscallNotAllowed(0x51),
            ),
        ]
    }

    /// Failures without a structured admission reason: they keep their display text.
    fn unstructured_cases() -> Vec<ivm::VMError> {
        vec![
            ivm::VMError::Trap(VmTrap::InvalidMetadata),
            ivm::VMError::Trap(VmTrap::DecodeError),
            ivm::VMError::Trap(VmTrap::InvalidOpcode(0xFE)),
            ivm::VMError::Trap(VmTrap::UnknownSyscall(0xF2)),
            ivm::VMError::Trap(VmTrap::MemoryOutOfBounds),
            ivm::VMError::Trap(VmTrap::OutOfMemory),
            ivm::VMError::Trap(VmTrap::MissingHalt),
            ivm::VMError::Trap(VmTrap::ControlFlowViolation),
            ivm::VMError::Trap(VmTrap::AbiTypeNotAllowed { abi: 1, type_id: 9 }),
            ivm::VMError::Trap(VmTrap::NoritoInvalid),
        ]
    }

    #[test]
    fn c10_projection_reproduces_every_admission_reason() {
        for (error, expected) in structured_cases() {
            assert_eq!(admission_error(error), expected);
        }
        assert_eq!(
            admission_error(ivm::VMError::Trap(VmTrap::MissingMaxCycles)),
            IvmAdmissionError::MissingMaxCycles
        );
        for error in unstructured_cases() {
            let text = error.to_string();
            assert_eq!(
                admission_error(error),
                IvmAdmissionError::BytecodeDecodingFailed(text)
            );
        }
        // The executor wire enum carries `MaxCyclesWithoutZk` by its text.
        let error = ivm::VMError::Trap(VmTrap::MaxCyclesWithoutZk { max_cycles: 5 });
        let text = error.to_string();
        assert_eq!(
            admission_error(error),
            IvmAdmissionError::BytecodeDecodingFailed(text)
        );
    }

    #[test]
    fn c10_family_projection_is_the_c10_admission_rule() {
        use iroha_data_model::ivm_c10::IvmAdmissionErrorC10V1 as C10;
        // The shared structured reasons keep their meaning in the C10 family.
        for (error, expected) in structured_cases() {
            let expected = match expected {
                IvmAdmissionError::UnsupportedVersion(info) => C10::UnsupportedVersion(info),
                IvmAdmissionError::UnsupportedFeatureBits(bits) => {
                    C10::UnsupportedFeatureBits(bits)
                }
                IvmAdmissionError::UnsupportedAbiVersion(version) => {
                    C10::UnsupportedAbiVersion(version)
                }
                IvmAdmissionError::ArtifactAbiHashMismatch(info) => {
                    C10::ArtifactAbiHashMismatch(info)
                }
                IvmAdmissionError::GenericSyscallNotAllowed(number) => {
                    C10::GenericSyscallNotAllowed(number)
                }
                other => panic!("unexpected structured case {other:?}"),
            };
            assert_eq!(c10_admission_error_v1(error), expected);
        }
        assert_eq!(
            c10_admission_error_v1(ivm::VMError::Trap(VmTrap::MissingMaxCycles)),
            C10::MissingMaxCycles
        );
        // This wire family gives the trace-bound rule its own variant.
        assert_eq!(
            c10_admission_error_v1(ivm::VMError::Trap(VmTrap::MaxCyclesWithoutZk {
                max_cycles: 5
            })),
            C10::MaxCyclesWithoutZk(5)
        );
        for error in unstructured_cases() {
            let text = error.to_string();
            assert_eq!(
                c10_admission_error_v1(error),
                C10::BytecodeDecodingFailed(text)
            );
        }
        // Its wire tag is C10's (6), distinct from the executor's tag 6
        // (`MaxCyclesExceedsUpperBound`).
        assert_eq!(
            norito::codec::Encode::encode(&C10::MaxCyclesWithoutZk(5))[0],
            6
        );
    }

    #[test]
    fn program_rejections_preserve_the_admission_reason() {
        for (error, expected) in structured_cases() {
            assert_eq!(
                super::super::program_admission_error(error),
                iroha_data_model::ValidationFail::IvmAdmission(expected)
            );
        }
        for error in unstructured_cases() {
            let expected = IvmAdmissionError::BytecodeDecodingFailed(error.to_string());
            assert_eq!(
                super::super::program_admission_error(error),
                iroha_data_model::ValidationFail::IvmAdmission(expected)
            );
        }
    }

    #[test]
    fn execution_failures_preserve_the_wire_fault_kind() {
        use iroha_data_model::{ValidationFail, executor::fault::IvmFaultKindV1};
        let vm = ivm::IVM::try_new(100).expect("allocate a VM");
        for (error, kind) in [
            (
                ivm::VMError::Trap(VmTrap::OutOfGas),
                IvmFaultKindV1::OutOfGas,
            ),
            (
                ivm::VMError::Trap(VmTrap::AssertionFailed),
                IvmFaultKindV1::AssertionFailed,
            ),
        ] {
            assert_eq!(error.fault_kind(), Some(kind));
            let rejection = crate::execution_attempt::expect_completed_rejection(
                super::super::map_vm_error_with_context_to_validation(&vm, error),
            );
            assert!(
                matches!(rejection, ValidationFail::IvmFault(fault) if fault.kind == kind),
                "the wire fault keeps the engine's kind"
            );
        }
        // A C10 fault the executor wire enum cannot name has no fault value yet.
        assert_eq!(
            ivm::VMError::Trap(VmTrap::ControlFlowViolation).fault_kind(),
            None
        );
        // A preparation failure that reaches the execution mapping has no fault value and
        // takes the admission projection.
        let rejection = crate::execution_attempt::expect_completed_rejection(
            super::super::map_vm_error_with_context_to_validation(
                &vm,
                ivm::VMError::Trap(VmTrap::MissingMaxCycles),
            ),
        );
        assert_eq!(
            rejection,
            ValidationFail::IvmAdmission(IvmAdmissionError::MissingMaxCycles)
        );
    }
}
