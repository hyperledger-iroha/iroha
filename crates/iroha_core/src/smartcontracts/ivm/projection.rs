//! Projection of internal VM failures onto the wire error types.
//!
//! `ivm::VMError` is an internal value. The engine that raised a failure owns its projection onto
//! the wire types (`IvmAdmissionError` here, the fault kinds through
//! [`ivm::IvmEngine::fault_kind`]). A caller names that engine: the engine of its resolved
//! profile, or of the VM that ran.
//!
//! The wire enums are the ones this release already certifies blocks with; the baseline engine
//! adds no variant to them. A baseline reason they cannot name is carried by its text
//! ([`ivm_abi::baseline::wire`]).

use iroha_data_model::executor::IvmAdmissionError;
use ivm::IvmEngine;

/// Project a deterministic preparation failure raised by `engine` onto its admission error.
#[must_use]
pub(crate) fn admission_error(engine: IvmEngine, error: ivm::VMError) -> IvmAdmissionError {
    match engine {
        IvmEngine::C10 => super::admission_reason_from_vm_error(error),
        IvmEngine::Baseline => ivm_abi::baseline::admission_reason(error).into_deployed(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::Hash;
    use iroha_data_model::executor::{ArtifactAbiHashMismatchInfo, UnsupportedVersionInfo};

    /// Every preparation failure with its own admission reason in both engines, written out
    /// independently of the projection.
    fn structured_cases() -> Vec<(ivm::VMError, IvmAdmissionError)> {
        vec![
            (
                ivm::VMError::UnsupportedProgramVersion { major: 9, minor: 8 },
                IvmAdmissionError::UnsupportedVersion(UnsupportedVersionInfo {
                    major: 9,
                    minor: 8,
                }),
            ),
            (
                ivm::VMError::UnsupportedProgramFeatureBits { bits: 0x80 },
                IvmAdmissionError::UnsupportedFeatureBits(0x80),
            ),
            (
                ivm::VMError::UnsupportedProgramAbiVersion { version: 7 },
                IvmAdmissionError::UnsupportedAbiVersion(7),
            ),
            (
                ivm::VMError::ArtifactAbiHashMismatch {
                    expected: [3; 32],
                    actual: [4; 32],
                },
                IvmAdmissionError::ArtifactAbiHashMismatch(ArtifactAbiHashMismatchInfo {
                    expected: Hash::prehashed([3; 32]),
                    actual: Hash::prehashed([4; 32]),
                }),
            ),
            (
                ivm::VMError::GenericSyscallNotAllowed { syscall: 0x51 },
                IvmAdmissionError::GenericSyscallNotAllowed(0x51),
            ),
        ]
    }

    #[test]
    fn both_engines_report_the_structured_reasons() {
        for engine in [IvmEngine::C10, IvmEngine::Baseline] {
            for (error, expected) in structured_cases() {
                assert_eq!(admission_error(engine, error), expected, "{engine:?}");
            }
        }
    }

    #[test]
    fn the_c10_projection_keeps_its_trace_bound_reasons() {
        assert_eq!(
            admission_error(IvmEngine::C10, ivm::VMError::MissingMaxCycles),
            IvmAdmissionError::MissingMaxCycles
        );
        assert_eq!(
            admission_error(
                IvmEngine::C10,
                ivm::VMError::MaxCyclesWithoutZk { max_cycles: 5 }
            ),
            IvmAdmissionError::MaxCyclesWithoutZk(5)
        );
    }

    #[test]
    fn a_baseline_reason_the_wire_enum_cannot_name_is_carried_by_its_text() {
        let error = ivm::VMError::ProgramVectorLengthTooLarge {
            vector_length: 65,
            max_allowed: 64,
        };
        let IvmAdmissionError::BytecodeDecodingFailed(text) =
            admission_error(IvmEngine::Baseline, error)
        else {
            panic!("carried by its text");
        };
        assert!(text.contains("65") && text.contains("64"), "{text}");
        assert_eq!(
            admission_error(IvmEngine::Baseline, ivm::VMError::InvalidMetadata),
            IvmAdmissionError::BytecodeDecodingFailed("invalid program metadata".to_owned())
        );
    }
}
