//! The baseline engine's original wire values, frozen beside the deployed enums.
//!
//! The anchor numbered `IvmFaultKindV1` 0–29 and `IvmAdmissionError` 0–17. The deployed data model
//! carries C10's numbering of the same names, and every block since the host profile cutover
//! encodes it, so this release does not change those types. The types here keep the anchor's
//! members, tags, layouts and texts; the oracle of `crates/ivm/tests/fixtures/baseline_v1` is
//! compared with them byte for byte. They are never written to a block, an event or State: Core
//! records [`FaultKindV1::deployed`] and [`AdmissionErrorV1::into_deployed`].

use core::fmt;

use norito::codec::{Decode, Encode};

use iroha_data_model::executor::{
    ArtifactAbiHashMismatchInfo, DecodedCodeSizeLimitInfo, DecodedInstructionLimitInfo,
    IvmAdmissionError, ManifestAbiHashMismatchInfo, ManifestCodeHashMismatchInfo,
    MaxCyclesExceedsUpperBoundInfo, UnsupportedVersionInfo,
    fault::{IvmFaultKindV1, IvmFaultSiteV1, NumericFaultV1, PointerAbiFaultV1},
};

/// Structured reasons for IVM admission/static validation failure.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Decode,
    Encode,
    norito::derive::JsonSerialize,
    norito::derive::JsonDeserialize,
)]
#[norito(tag = "kind", content = "content")]
#[repr(u32)]
pub enum AdmissionErrorV1 {
    /// IVM bytecode omits a non-zero `max_cycles` header field
    #[codec(index = 0)]
    MissingMaxCycles,
    /// Unsupported IVM version
    #[codec(index = 1)]
    UnsupportedVersion(UnsupportedVersionInfo),
    /// Unsupported IVM feature bits
    #[codec(index = 2)]
    UnsupportedFeatureBits(u8),
    /// Unsupported IVM ABI version
    #[codec(index = 3)]
    UnsupportedAbiVersion(u8),
    /// Program targets an ABI version that is not active under runtime governance
    #[codec(index = 4)]
    AbiVersionNotActive(u8),
    /// Vector length too large
    #[codec(index = 5)]
    VectorLengthTooLarge(VectorLengthTooLargeInfo),
    /// `max_cycles` exceeds upper bound
    #[codec(index = 6)]
    MaxCyclesExceedsUpperBound(MaxCyclesExceedsUpperBoundInfo),
    /// `max_cycles` exceeds configured fuel limit
    #[codec(index = 7)]
    MaxCyclesExceedsFuel(MaxCyclesExceedsFuelInfo),
    /// Decoded instruction count exceeds admission limit
    #[codec(index = 8)]
    DecodedInstructionCountExceeded(DecodedInstructionLimitInfo),
    /// Decoded byte length exceeds admission limit
    #[codec(index = 9)]
    DecodedCodeSizeExceeded(DecodedCodeSizeLimitInfo),
    /// Kotodama bytecode decode failed: {0}
    #[codec(index = 10)]
    BytecodeDecodingFailed(String),
    /// Manifest `code_hash` mismatch
    #[codec(index = 11)]
    ManifestCodeHashMismatch(ManifestCodeHashMismatchInfo),
    /// Manifest `abi_hash` mismatch with node policy
    #[codec(index = 12)]
    ManifestAbiHashMismatch(ManifestAbiHashMismatchInfo),
    /// Contract manifest omits the required `code_hash`
    #[codec(index = 13)]
    ManifestCodeHashMissing,
    /// Contract manifest omits the required `abi_hash`
    #[codec(index = 14)]
    ManifestAbiHashMissing,
    /// Transaction `contract_manifest` metadata is malformed
    #[codec(index = 15)]
    ManifestMalformed,
    /// Artifact-carried ABI hash does not match the runtime descriptor
    #[codec(index = 16)]
    ArtifactAbiHashMismatch(ArtifactAbiHashMismatchInfo),
    /// Generic IVM program invokes a contract-bound syscall
    #[codec(index = 17)]
    GenericSyscallNotAllowed(u32),
}
/// The anchor's texts, which it derived from the member documentation.
impl fmt::Display for AdmissionErrorV1 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::MissingMaxCycles => "IVM bytecode omits a non-zero `max_cycles` header field",
            Self::UnsupportedVersion(_) => "Unsupported IVM version",
            Self::UnsupportedFeatureBits(_) => "Unsupported IVM feature bits",
            Self::UnsupportedAbiVersion(_) => "Unsupported IVM ABI version",
            Self::AbiVersionNotActive(_) => {
                "Program targets an ABI version that is not active under runtime governance"
            }
            Self::VectorLengthTooLarge(_) => "Vector length too large",
            Self::MaxCyclesExceedsUpperBound(_) => "`max_cycles` exceeds upper bound",
            Self::MaxCyclesExceedsFuel(_) => "`max_cycles` exceeds configured fuel limit",
            Self::DecodedInstructionCountExceeded(_) => {
                "Decoded instruction count exceeds admission limit"
            }
            Self::DecodedCodeSizeExceeded(_) => "Decoded byte length exceeds admission limit",
            Self::BytecodeDecodingFailed(reason) => {
                return write!(f, "Kotodama bytecode decode failed: {reason}");
            }
            Self::ManifestCodeHashMismatch(_) => "Manifest `code_hash` mismatch",
            Self::ManifestAbiHashMismatch(_) => "Manifest `abi_hash` mismatch with node policy",
            Self::ManifestCodeHashMissing => "Contract manifest omits the required `code_hash`",
            Self::ManifestAbiHashMissing => "Contract manifest omits the required `abi_hash`",
            Self::ManifestMalformed => "Transaction `contract_manifest` metadata is malformed",
            Self::ArtifactAbiHashMismatch(_) => {
                "Artifact-carried ABI hash does not match the runtime descriptor"
            }
            Self::GenericSyscallNotAllowed(_) => {
                "Generic IVM program invokes a contract-bound syscall"
            }
        })
    }
}
/// Vector length limit violation details
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Decode,
    Encode,
    norito::derive::JsonSerialize,
    norito::derive::JsonDeserialize,
)]
pub struct VectorLengthTooLargeInfo {
    /// Provided vector length
    pub vector_length: u8,
    /// Maximum allowed
    pub max_allowed: u8,
}
/// Fuel limit violation details
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Decode,
    Encode,
    norito::derive::JsonSerialize,
    norito::derive::JsonDeserialize,
)]
pub struct MaxCyclesExceedsFuelInfo {
    /// Header `max_cycles` value
    pub max_cycles: u64,
    /// Configured fuel limit
    pub fuel_limit: u64,
}
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    norito::derive::JsonSerialize,
    norito::derive::JsonDeserialize,
)]
#[norito(tag = "kind", content = "value")]
/// Closed consensus fault tags, independent of presentation text.
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::executor::fault::IvmFaultKindV1")]
pub enum FaultKindV1 {
    /// The deterministic instruction or syscall gas allowance was exhausted.
    #[codec(index = 0)]
    OutOfGas,
    /// The guest exceeded its deterministic VM memory bounds.
    #[codec(index = 1)]
    MemoryLimitExceeded,
    /// The guest used memory with insufficient region permissions.
    #[codec(index = 2)]
    MemoryAccessViolation,
    /// The guest used an improperly aligned address.
    #[codec(index = 3)]
    MisalignedAccess,
    /// The guest accessed outside the VM memory domain.
    #[codec(index = 4)]
    MemoryOutOfBounds,
    /// Executable instructions or host input could not be decoded.
    #[codec(index = 5)]
    DecodeError,
    /// An instruction opcode was not valid.
    #[codec(index = 6)]
    InvalidOpcode,
    /// The instruction selected an unknown syscall.
    #[codec(index = 7)]
    UnknownSyscall,
    /// The canonical host intentionally rejects this known syscall.
    #[codec(index = 8)]
    UnsupportedSyscall,
    /// A deterministic gas formula overflowed its canonical domain.
    #[codec(index = 9)]
    GasCostOverflow,
    /// A checked numeric operation failed with its exact ABI code.
    #[codec(index = 10)]
    Numeric(NumericFaultV1),
    /// A pointer envelope failed with its exact ABI code.
    #[codec(index = 11)]
    PointerAbi(PointerAbiFaultV1),
    /// A guest assertion failed.
    #[codec(index = 12)]
    AssertionFailed,
    /// The deterministic completed-cycle allowance was exhausted.
    #[codec(index = 13)]
    ExceededMaxCycles,
    /// Guest-selected metadata was invalid during execution.
    #[codec(index = 14)]
    InvalidMetadata,
    /// The guest selected an invalid logical vector length.
    #[codec(index = 15)]
    InvalidVectorLength,
    /// The executable stream ended without a terminating instruction.
    #[codec(index = 16)]
    MissingHalt,
    /// The artifact did not enable the requested vector extension.
    #[codec(index = 17)]
    VectorExtensionDisabled,
    /// The artifact did not enable the requested ZK extension.
    #[codec(index = 18)]
    ZkExtensionDisabled,
    /// The replicated state already contains the nullifier.
    #[codec(index = 19)]
    NullifierAlreadyUsed,
    /// The running guest attempted an unauthorized operation.
    #[codec(index = 20)]
    PermissionDenied,
    /// The guest violated deterministic privacy-tag rules.
    #[codec(index = 21)]
    PrivacyViolation,
    /// The guest selected a register outside the VM register domain.
    #[codec(index = 22)]
    RegisterOutOfBounds,
    /// A canonical Norito envelope or value was invalid.
    #[codec(index = 23)]
    NoritoInvalid,
    /// The selected pointer type is not allowed by ABI V1.
    #[codec(index = 24)]
    AbiTypeNotAllowed,
    /// The retained effect count exceeded the consensus limit.
    #[codec(index = 25)]
    HostOutputItemsExceeded,
    /// The retained effect bytes exceeded the consensus limit.
    #[codec(index = 26)]
    HostOutputBytesExceeded,
    /// The deterministic static AMX estimate exceeded its governed budget.
    #[codec(index = 27)]
    AmxBudgetExceeded,
    /// A nested call targeted an already active contract address.
    #[codec(index = 28)]
    ReentrantCall,
    /// A nested call exceeded the canonical call-depth limit.
    #[codec(index = 29)]
    CallDepthExceeded,
}
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    norito::derive::JsonSerialize,
    norito::derive::JsonDeserialize,
)]
#[norito(deny_unknown_fields)]
/// Bounded deterministic failure of a started IVM invocation.
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::executor::fault::IvmFaultV1")]
pub struct FaultV1 {
    /// Exact deterministic failure category.
    pub kind: FaultKindV1,
    /// Origin retained before nested execution is unwound.
    pub site: IvmFaultSiteV1,
}
impl fmt::Display for FaultV1 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:?} in {} {:?} at {:?}",
            self.kind, self.site.code_hash, self.site.selector, self.site.position
        )
    }
}

impl FaultKindV1 {
    /// The deployed wire value that carries this fault.
    ///
    /// Every kind both enums name keeps its name. The deployed enum has no tag for the three
    /// kinds only the baseline can raise, and dropping them would report a completed execution
    /// fault as an admission error, so they use the deployed kind with the same meaning for a
    /// guest: an instruction the artifact's mode bits do not enable is an invalid opcode of that
    /// artifact, and a guest-selected vector length outside the lane bound is guest-selected
    /// metadata that is invalid during execution. The match is exhaustive.
    #[must_use]
    pub const fn deployed(self) -> IvmFaultKindV1 {
        use IvmFaultKindV1 as D;
        match self {
            Self::OutOfGas => D::OutOfGas,
            Self::MemoryLimitExceeded => D::MemoryLimitExceeded,
            Self::MemoryAccessViolation => D::MemoryAccessViolation,
            Self::MisalignedAccess => D::MisalignedAccess,
            Self::MemoryOutOfBounds => D::MemoryOutOfBounds,
            Self::DecodeError => D::DecodeError,
            Self::InvalidOpcode | Self::VectorExtensionDisabled | Self::ZkExtensionDisabled => {
                D::InvalidOpcode
            }
            Self::UnknownSyscall => D::UnknownSyscall,
            Self::UnsupportedSyscall => D::UnsupportedSyscall,
            Self::GasCostOverflow => D::GasCostOverflow,
            Self::Numeric(code) => D::Numeric(code),
            Self::PointerAbi(code) => D::PointerAbi(code),
            Self::AssertionFailed => D::AssertionFailed,
            Self::ExceededMaxCycles => D::ExceededMaxCycles,
            Self::InvalidMetadata | Self::InvalidVectorLength => D::InvalidMetadata,
            Self::MissingHalt => D::MissingHalt,
            Self::NullifierAlreadyUsed => D::NullifierAlreadyUsed,
            Self::PermissionDenied => D::PermissionDenied,
            Self::PrivacyViolation => D::PrivacyViolation,
            Self::RegisterOutOfBounds => D::RegisterOutOfBounds,
            Self::NoritoInvalid => D::NoritoInvalid,
            Self::AbiTypeNotAllowed => D::AbiTypeNotAllowed,
            Self::HostOutputItemsExceeded => D::HostOutputItemsExceeded,
            Self::HostOutputBytesExceeded => D::HostOutputBytesExceeded,
            Self::AmxBudgetExceeded => D::AmxBudgetExceeded,
            Self::ReentrantCall => D::ReentrantCall,
            Self::CallDepthExceeded => D::CallDepthExceeded,
        }
    }
}

impl AdmissionErrorV1 {
    /// The deployed wire value that carries this refusal.
    ///
    /// The two refusals the deployed enum does not name become `BytecodeDecodingFailed` with
    /// their complete detail as text. The match is exhaustive.
    #[must_use]
    pub fn into_deployed(self) -> IvmAdmissionError {
        use IvmAdmissionError as D;
        match self {
            Self::MissingMaxCycles => D::MissingMaxCycles,
            Self::UnsupportedVersion(info) => D::UnsupportedVersion(info),
            Self::UnsupportedFeatureBits(bits) => D::UnsupportedFeatureBits(bits),
            Self::UnsupportedAbiVersion(version) => D::UnsupportedAbiVersion(version),
            Self::AbiVersionNotActive(version) => D::AbiVersionNotActive(version),
            Self::VectorLengthTooLarge(info) => D::BytecodeDecodingFailed(format!(
                "IVM program vector length {} exceeds maximum {}",
                info.vector_length, info.max_allowed
            )),
            Self::MaxCyclesExceedsUpperBound(info) => D::MaxCyclesExceedsUpperBound(info),
            Self::MaxCyclesExceedsFuel(info) => D::BytecodeDecodingFailed(format!(
                "`max_cycles` {} exceeds configured fuel limit {}",
                info.max_cycles, info.fuel_limit
            )),
            Self::DecodedInstructionCountExceeded(info) => D::DecodedInstructionCountExceeded(info),
            Self::DecodedCodeSizeExceeded(info) => D::DecodedCodeSizeExceeded(info),
            Self::BytecodeDecodingFailed(message) => D::BytecodeDecodingFailed(message),
            Self::ManifestCodeHashMismatch(info) => D::ManifestCodeHashMismatch(info),
            Self::ManifestAbiHashMismatch(info) => D::ManifestAbiHashMismatch(info),
            Self::ManifestCodeHashMissing => D::ManifestCodeHashMissing,
            Self::ManifestAbiHashMissing => D::ManifestAbiHashMissing,
            Self::ManifestMalformed => D::ManifestMalformed,
            Self::ArtifactAbiHashMismatch(info) => D::ArtifactAbiHashMismatch(info),
            Self::GenericSyscallNotAllowed(syscall) => D::GenericSyscallNotAllowed(syscall),
        }
    }
}
