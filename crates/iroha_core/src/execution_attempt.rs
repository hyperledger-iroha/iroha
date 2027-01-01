//! Non-serializable local attempt outcomes and the instruction-layer retry owner.

use iroha_data_model::ValidationFail;
use ivm::error::{ExecutionDeferral, VMError, VmDeferral};

mod policy_decode;
pub(crate) use policy_decode::PolicyDecodeControls;

/// Native Core boundary at which an unfinished execution returned to its caller.
///
/// This is non-wire diagnostic context. It grants no retry, execution or finality
/// authority and does not replace the original refusal or its release source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionPhase {
    /// Lane preparation refused inside the native output finalizer, before sealing.
    NativeLaneFinalizer,
    /// A bounded history read refused an item required from its requested target.
    HistoryTarget,
    /// A history read refused ancestry that a verified closer checkpoint may omit.
    HistoryAncestry,
}

/// An unfinished local execution, retaining the original capacity refusal owner.
///
/// This type has no wire codec. A capacity release observation survives cache
/// checkout, transaction rollback and output abandonment with the same pool
/// identity. It authorizes a fresh local attempt, never a transaction rejection.
#[derive(Debug)]
pub struct ExecutionDeferred {
    cause: VmDeferral,
    phase: Option<ExecutionPhase>,
}

/// Publication remains forbidden after the original refusal moves to its caller.
#[derive(Debug, Default)]
pub(crate) enum ExecutionAttemptState {
    /// This disposable transaction has not refused local execution.
    #[default]
    Ready,
    /// The transaction retains the first original refusal.
    Refused(ExecutionDeferred),
    /// The caller owns the refusal; this transaction remains unusable.
    RefusedOwnerMoved,
}

impl ExecutionAttemptState {
    /// Whether this transaction must remain disposable, independent of owner location.
    pub(crate) const fn is_refused(&self) -> bool {
        !matches!(self, Self::Ready)
    }

    /// Borrow the original owner without granting a second owning carrier.
    #[cfg(test)]
    fn owner(&self) -> Option<&ExecutionDeferred> {
        match self {
            Self::Refused(owner) => Some(owner),
            Self::Ready | Self::RefusedOwnerMoved => None,
        }
    }

    /// Retain only the first refusal; a moved owner cannot be replaced.
    fn record(&mut self, owner: impl Into<ExecutionDeferred>) {
        if matches!(self, Self::Ready) {
            *self = Self::Refused(owner.into());
        }
    }

    /// Move the owner exactly once while retaining the publication prohibition.
    fn take_owner(&mut self) -> Option<ExecutionDeferred> {
        if !matches!(self, Self::Refused(_)) {
            return None;
        }
        match core::mem::replace(self, Self::RefusedOwnerMoved) {
            Self::Refused(owner) => Some(owner),
            Self::Ready | Self::RefusedOwnerMoved => unreachable!("matched retained refusal"),
        }
    }

    /// Reject reuse after export as a new custody invariant violation.
    fn ensure_ready(&mut self) -> Result<(), ExecutionDeferred> {
        match self {
            Self::Ready => Ok(()),
            Self::RefusedOwnerMoved => Err(ExecutionDeferral::LocalInvariantViolation.into()),
            Self::Refused(_) => Err(self.take_owner().expect("matched retained refusal")),
        }
    }
}

impl ExecutionDeferred {
    /// Native boundary provenance, independent of the original resource category.
    pub const fn phase(&self) -> Option<ExecutionPhase> {
        self.phase
    }

    /// Record the actual lane-finalizer boundary without replacing its refusal owner.
    pub(crate) fn at_native_lane_finalizer(mut self) -> Self {
        self.phase = Some(ExecutionPhase::NativeLaneFinalizer);
        self
    }

    /// Record a required target read without replacing earlier boundary provenance.
    pub(crate) fn at_history_target(mut self) -> Self {
        self.phase.get_or_insert(ExecutionPhase::HistoryTarget);
        self
    }

    /// Record skippable ancestry without replacing earlier boundary provenance.
    pub(crate) fn at_history_ancestry(mut self) -> Self {
        self.phase.get_or_insert(ExecutionPhase::HistoryAncestry);
        self
    }

    /// The VM-facing local reason, without erasing this owner's retry evidence.
    pub fn reason(&self) -> ExecutionDeferral {
        self.cause.reason()
    }

    /// Borrow the original allocation refusal and its pre-probe release observation.
    ///
    /// Only `Capacity` carries a release-driven retry source. An allocator
    /// refusal, arithmetic overflow, or demand exceeding the configured pool
    /// limit cannot be cured by waiting on an invented notification.
    pub fn allocation_refusal(&self) -> Option<&iroha_allocation::AllocationRefusal> {
        match &self.cause {
            VmDeferral::AllocationDeferred(original) => Some(original),
            _ => None,
        }
    }

    /// Borrow the original physical allocator failure, without inventing a pool wake.
    pub fn allocator_refusal(&self) -> Option<&iroha_allocation::AllocatorRefusal> {
        match &self.cause {
            VmDeferral::AllocatorDeferred(original) => Some(original),
            _ => None,
        }
    }

    /// Borrow the captured decoder cause, including its original opaque scope identity.
    /// No pool release observation is created by retaining this decoder owner.
    pub fn decode_refusal(&self) -> Option<&norito::core::DecodeLocalRefusal> {
        match &self.cause {
            VmDeferral::DecodeDeferred(original) => Some(original),
            VmDeferral::VerificationDeferred(original) => original.decode_refusal(),
            _ => None,
        }
    }

    /// Borrow the full native verifier cause without a second retry owner.
    pub fn verification_refusal(&self) -> Option<&ivm::error::VerificationRefusal> {
        match &self.cause {
            VmDeferral::VerificationDeferred(original) => Some(original),
            _ => None,
        }
    }

    /// Preserve the original refusal across a VM/host error boundary.
    /// Native finalizer provenance is Core context, not a VM error category.
    ///
    /// # Errors
    /// Returns the complete original error unchanged when it is not an execution deferral.
    pub fn try_from_vm_error(error: VMError) -> Result<Self, VMError> {
        VmDeferral::try_from(error).map(Self::from)
    }

    /// Move this owner through a VM host boundary without losing its release source.
    /// Native finalizer provenance stays outside the VM error surface.
    pub fn into_vm_error(self) -> VMError {
        self.cause.into()
    }
}

impl From<VmDeferral> for ExecutionDeferred {
    fn from(cause: VmDeferral) -> Self {
        Self { cause, phase: None }
    }
}

impl From<ExecutionDeferral> for ExecutionDeferred {
    fn from(original: ExecutionDeferral) -> Self {
        VmDeferral::ExecutionDeferred(original).into()
    }
}

impl From<iroha_allocation::AllocationRefusal> for ExecutionDeferred {
    fn from(original: iroha_allocation::AllocationRefusal) -> Self {
        VmDeferral::AllocationDeferred(original).into()
    }
}

impl From<iroha_allocation::AllocatorRefusal> for ExecutionDeferred {
    fn from(original: iroha_allocation::AllocatorRefusal) -> Self {
        VmDeferral::AllocatorDeferred(original).into()
    }
}

impl From<norito::core::DecodeLocalRefusal> for ExecutionDeferred {
    fn from(original: norito::core::DecodeLocalRefusal) -> Self {
        VmDeferral::DecodeDeferred(original).into()
    }
}

impl From<ivm::error::VerificationRefusal> for ExecutionDeferred {
    fn from(original: ivm::error::VerificationRefusal) -> Self {
        VmDeferral::VerificationDeferred(original).into()
    }
}

impl From<iroha_data_model::block::SharedBlockAdmissionError> for ExecutionDeferred {
    fn from(error: iroha_data_model::block::SharedBlockAdmissionError) -> Self {
        use iroha_allocation::PrepaidSharedError;
        use iroha_data_model::block::SharedBlockAdmissionError;
        match error {
            SharedBlockAdmissionError::Admission(original) => original.into(),
            SharedBlockAdmissionError::Allocation(
                original @ PrepaidSharedError::Allocator { .. },
            ) => iroha_allocation::AllocatorRefusal::try_from(original)
                .expect("matched allocator failure")
                .into(),
            SharedBlockAdmissionError::Allocation(PrepaidSharedError::Reservation(_)) => {
                // TODO: Preserve the original prepaid mismatch and review its recovery
                // classification separately; it is not a physical allocator failure.
                ExecutionDeferral::ActiveMemoryCapacity.into()
            }
        }
    }
}

impl core::fmt::Display for ExecutionDeferred {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        if self.phase == Some(ExecutionPhase::NativeLaneFinalizer) {
            formatter.write_str("native lane finalizer: ")?;
        }
        match &self.cause {
            VmDeferral::AllocationDeferred(refusal) => refusal.fmt(formatter),
            VmDeferral::AllocatorDeferred(original) => original.fmt(formatter),
            VmDeferral::DecodeDeferred(original) => original.fmt(formatter),
            VmDeferral::VerificationDeferred(original) => original.fmt(formatter),
            VmDeferral::ExecutionDeferred(reason) => reason.fmt(formatter),
            VmDeferral::HostUnavailable => formatter.write_str("host unavailable"),
            VmDeferral::SyscallGasQuoteExceeded { quoted, actual } => write!(
                formatter,
                "syscall gas quote exceeded: quoted {quoted}, actual {actual}"
            ),
            VmDeferral::SyscallMeteringModeMismatch { syscall } => {
                write!(formatter, "syscall metering mode mismatch: {syscall}")
            }
        }
    }
}

impl std::error::Error for ExecutionDeferred {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match &self.cause {
            VmDeferral::AllocationDeferred(original) => Some(original),
            VmDeferral::AllocatorDeferred(original) => Some(original),
            VmDeferral::DecodeDeferred(original) => Some(original),
            VmDeferral::VerificationDeferred(original) => Some(original),
            VmDeferral::ExecutionDeferred(_)
            | VmDeferral::HostUnavailable
            | VmDeferral::SyscallGasQuoteExceeded { .. }
            | VmDeferral::SyscallMeteringModeMismatch { .. } => None,
        }
    }
}

/// Require a completed outcome in deterministic execution regression tests.
#[cfg(test)]
pub(crate) fn expect_completed_rejection<E>(error: ExecutionAttemptError<E>) -> E {
    match error {
        ExecutionAttemptError::Rejected(error) => error,
        ExecutionAttemptError::Deferred(reason) => panic!("unexpected local deferral: {reason}"),
    }
}

/// Separate a deterministic rejection from an incomplete local attempt.
/// No conversion from this type to a wire rejection is provided.
#[derive(Debug)]
pub enum ExecutionAttemptError<E> {
    /// Execution completed with a deterministic rejection.
    Rejected(E),
    /// Execution did not complete and must be retried locally.
    Deferred(ExecutionDeferred),
}

impl<E> ExecutionAttemptError<E> {
    /// Preserve the local retry owner while projecting only completed rejection into a VM error.
    pub(crate) fn into_vm_error(self, rejected: impl FnOnce(E) -> VMError) -> VMError {
        match self {
            Self::Rejected(error) => rejected(error),
            Self::Deferred(reason) => reason.into_vm_error(),
        }
    }

    /// Transform a completed rejection while retaining the local retry carrier.
    pub fn map_rejection<T>(self, map: impl FnOnce(E) -> T) -> ExecutionAttemptError<T> {
        match self {
            Self::Rejected(error) => ExecutionAttemptError::Rejected(map(error)),
            Self::Deferred(reason) => ExecutionAttemptError::Deferred(reason),
        }
    }
}

impl ExecutionAttemptError<std::io::Error> {
    /// Operational I/O category for storage scheduling; matching this does not consume the
    /// original local refusal. Callers must retain `Deferred` with the unfinished job.
    pub fn io_kind(&self) -> std::io::ErrorKind {
        match self {
            Self::Rejected(error) => error.kind(),
            Self::Deferred(_) => std::io::ErrorKind::WouldBlock,
        }
    }
}

impl<E> From<E> for ExecutionAttemptError<E> {
    fn from(error: E) -> Self {
        Self::Rejected(error)
    }
}

impl<E> From<crate::zk::VerificationAttemptError<E>> for ExecutionAttemptError<E> {
    fn from(error: crate::zk::VerificationAttemptError<E>) -> Self {
        match error {
            crate::zk::VerificationAttemptError::Rejected(error) => Self::Rejected(error),
            crate::zk::VerificationAttemptError::Deferred(original) => {
                Self::Deferred(original.into())
            }
        }
    }
}

impl From<&str> for ExecutionAttemptError<String> {
    fn from(error: &str) -> Self {
        Self::Rejected(error.to_owned())
    }
}

impl<E: core::fmt::Display> core::fmt::Display for ExecutionAttemptError<E> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Rejected(error) => error.fmt(f),
            Self::Deferred(reason) => write!(f, "execution deferred: {reason}"),
        }
    }
}

impl<E: core::fmt::Display + core::fmt::Debug + 'static> std::error::Error
    for ExecutionAttemptError<E>
{
}

/// Preserve original signature/certificate child allocation and canonical refusal provenance.
/// Source/control invariants are contextual failures; callers must not turn them
/// into a protocol verdict. No integer quota is treated as physical custody.
pub(crate) fn prepared_signature_block_attempt_error<E>(
    error: iroha_data_model::block::PreparedSignatureBlockError,
    rejected: impl FnOnce(String) -> E,
) -> ExecutionAttemptError<E> {
    use iroha_allocation::{
        ChargedBufferError, ChargedBufferFromChargeError, PrepaidSharedError, SharedFromChargeError,
    };
    use iroha_data_model::block::commit_certificate::CertificateCustodyError;
    use iroha_data_model::block::{BlockSignatureCustodyError, PreparedSignatureBlockError};
    use iroha_data_model::consensus::{
        NposEvidenceAdmissionsCustodyError, NposPenaltyActionsCustodyError,
        ParentServiceCustodyError,
    };
    use iroha_data_model::da::commitment::{DaCommitmentCustodyError, DaProofPolicyCustodyError};
    use iroha_data_model::da::pin_intent::DaPinIntentCustodyError;
    use norito::core::{PreparedDecodeError, PreparedDecodeScopeError};
    fn buffer(error: ChargedBufferError) -> ExecutionDeferred {
        match error {
            ChargedBufferError::Admission(original) => original.into(),
            original @ ChargedBufferError::Allocator { .. } => {
                iroha_allocation::AllocatorRefusal::try_from(original)
                    .expect("matched allocator failure")
                    .into()
            }
        }
    }
    fn control(error: PrepaidSharedError) -> ExecutionDeferred {
        match error {
            original @ PrepaidSharedError::Allocator { .. } => {
                iroha_allocation::AllocatorRefusal::try_from(original)
                    .expect("matched allocator failure")
                    .into()
            }
            // TODO: Preserve the original prepaid mismatch; no pool wake is implied.
            PrepaidSharedError::Reservation(_) => ExecutionDeferral::ActiveMemoryCapacity.into(),
        }
    }
    if cfg!(all(test, sumeragi_core_mutation = "HC920"))
        && matches!(&error, PreparedSignatureBlockError::EvidenceAdmissions(_))
    {
        return ExecutionAttemptError::Deferred(ExecutionDeferral::ActiveMemoryCapacity.into());
    }
    if cfg!(all(test, sumeragi_core_mutation = "HC459"))
        && matches!(&error, PreparedSignatureBlockError::PenaltyActions(_))
    {
        return ExecutionAttemptError::Deferred(ExecutionDeferral::ActiveMemoryCapacity.into());
    }
    if cfg!(all(test, sumeragi_core_mutation = "HC461"))
        && matches!(&error, PreparedSignatureBlockError::ParentService(_))
    {
        return ExecutionAttemptError::Deferred(ExecutionDeferral::ActiveMemoryCapacity.into());
    }
    match error {
        PreparedSignatureBlockError::PinIntents(DaPinIntentCustodyError::Buffer(original)) => {
            ExecutionAttemptError::Deferred(buffer(original))
        }
        PreparedSignatureBlockError::EvidenceAdmissions(
            NposEvidenceAdmissionsCustodyError::Buffer(original),
        )
        | PreparedSignatureBlockError::PenaltyActions(NposPenaltyActionsCustodyError::Buffer(
            original,
        ))
        | PreparedSignatureBlockError::Storage(original) => {
            ExecutionAttemptError::Deferred(buffer(original))
        }
        PreparedSignatureBlockError::ParentService(ParentServiceCustodyError::Decode(original))
        | PreparedSignatureBlockError::EvidenceAdmissions(
            NposEvidenceAdmissionsCustodyError::Decode(original),
        )
        | PreparedSignatureBlockError::Frame(original)
        | PreparedSignatureBlockError::Certificate(CertificateCustodyError::Decode(original))
        | PreparedSignatureBlockError::Policy(DaProofPolicyCustodyError::Decode(original))
        | PreparedSignatureBlockError::PinIntents(DaPinIntentCustodyError::Decode(original))
        | PreparedSignatureBlockError::Commitments(DaCommitmentCustodyError::Decode(original))
        | PreparedSignatureBlockError::PenaltyActions(NposPenaltyActionsCustodyError::Decode(
            original,
        ))
        | PreparedSignatureBlockError::Decode(
            PreparedDecodeError::Codec(original)
            | PreparedDecodeError::Destination(BlockSignatureCustodyError::Decode(original)),
        ) => canonical_decode_attempt_error(original, |error| rejected(error.to_string())),
        PreparedSignatureBlockError::EvidenceAdmissions(
            NposEvidenceAdmissionsCustodyError::ControlAdmission(original),
        )
        | PreparedSignatureBlockError::PenaltyActions(
            NposPenaltyActionsCustodyError::ControlAdmission(original),
        )
        | PreparedSignatureBlockError::ParentService(ParentServiceCustodyError::Admission(
            original,
        ))
        | PreparedSignatureBlockError::Certificate(CertificateCustodyError::Admission(original))
        | PreparedSignatureBlockError::Policy(DaProofPolicyCustodyError::Admission(original))
        | PreparedSignatureBlockError::PinIntents(DaPinIntentCustodyError::Admission(original))
        | PreparedSignatureBlockError::Commitments(DaCommitmentCustodyError::Admission(original)) => {
            ExecutionAttemptError::Deferred(original.into())
        }
        PreparedSignatureBlockError::ParentService(ParentServiceCustodyError::Buffer(
            original @ ChargedBufferFromChargeError::Allocator { .. },
        ))
        | PreparedSignatureBlockError::Certificate(CertificateCustodyError::Buffer(
            original @ ChargedBufferFromChargeError::Allocator { .. },
        ))
        | PreparedSignatureBlockError::Policy(DaProofPolicyCustodyError::Buffer(
            original @ ChargedBufferFromChargeError::Allocator { .. },
        ))
        | PreparedSignatureBlockError::Commitments(DaCommitmentCustodyError::Buffer(
            original @ ChargedBufferFromChargeError::Allocator { .. },
        )) => ExecutionAttemptError::Deferred(
            iroha_allocation::AllocatorRefusal::try_from(original)
                .expect("matched allocator failure")
                .into(),
        ),
        PreparedSignatureBlockError::ControlBacking(
            original @ SharedFromChargeError::Allocator { .. },
        )
        | PreparedSignatureBlockError::ParentService(ParentServiceCustodyError::Control(
            original @ SharedFromChargeError::Allocator { .. },
        ))
        | PreparedSignatureBlockError::Certificate(CertificateCustodyError::Control(
            original @ SharedFromChargeError::Allocator { .. },
        ))
        | PreparedSignatureBlockError::Policy(DaProofPolicyCustodyError::Control(
            original @ SharedFromChargeError::Allocator { .. },
        ))
        | PreparedSignatureBlockError::PinIntents(DaPinIntentCustodyError::Control(
            original @ SharedFromChargeError::Allocator { .. },
        ))
        | PreparedSignatureBlockError::Commitments(DaCommitmentCustodyError::Control(
            original @ SharedFromChargeError::Allocator { .. },
        )) => ExecutionAttemptError::Deferred(
            iroha_allocation::AllocatorRefusal::try_from(original)
                .expect("matched allocator failure")
                .into(),
        ),
        PreparedSignatureBlockError::Decode(PreparedDecodeError::Destination(
            BlockSignatureCustodyError::Buffer(original),
        )) => ExecutionAttemptError::Deferred(buffer(original)),
        PreparedSignatureBlockError::Decode(PreparedDecodeError::Destination(
            BlockSignatureCustodyError::ControlAdmission(original),
        )) => ExecutionAttemptError::Deferred(original.into()),
        PreparedSignatureBlockError::Decode(
            PreparedDecodeError::Destination(BlockSignatureCustodyError::ControlAllocation(
                original,
            ))
            | PreparedDecodeError::Scope(PreparedDecodeScopeError::Allocation(original)),
        )
        | PreparedSignatureBlockError::EvidenceAdmissions(
            NposEvidenceAdmissionsCustodyError::ControlAllocation(
                original @ PrepaidSharedError::Allocator { .. },
            ),
        )
        | PreparedSignatureBlockError::PenaltyActions(
            NposPenaltyActionsCustodyError::ControlAllocation(
                original @ PrepaidSharedError::Allocator { .. },
            ),
        )
        | PreparedSignatureBlockError::Scope(PreparedDecodeScopeError::Allocation(original)) => {
            ExecutionAttemptError::Deferred(control(original))
        }
        PreparedSignatureBlockError::Scope(PreparedDecodeScopeError::Reservation(_))
        | PreparedSignatureBlockError::Decode(PreparedDecodeError::Scope(
            PreparedDecodeScopeError::Reservation(_),
        )) => ExecutionAttemptError::Deferred(ExecutionDeferral::ActiveMemoryCapacity.into()),
        // TODO: Review contextual custody invariants as retained recovery causes.
        // This physical-allocator repair leaves their existing classification unchanged.
        invariant => ExecutionAttemptError::Rejected(rejected(invariant.to_string())),
    }
}

/// Read one transaction metadata field before a policy assigns meaning to malformed input.
/// Only a completed read error reaches the caller's rejection mapping.
pub(crate) fn metadata_field<T: norito::json::JsonDeserializeOwned, E>(
    value: &iroha_primitives::json::Json,
    invalid: impl FnOnce(norito::Error) -> E,
) -> Result<T, ExecutionAttemptError<E>> {
    norito::core::classify_decode_attempt(|| value.try_into_any_norito()).map_err(|error| {
        canonical_decode_attempt_error(error, |completed| invalid(completed.into_error()))
    })
}

/// Some hints deliberately ignore values of the wrong type. An unfinished read
/// cannot establish that the hint was missing or of the wrong type.
pub(crate) fn metadata_hint<T: norito::json::JsonDeserializeOwned>(
    value: Option<&iroha_primitives::json::Json>,
) -> Result<Option<T>, ExecutionDeferred> {
    let Some(value) = value else { return Ok(None) };
    match metadata_field(value, |_| ()) {
        Ok(decoded) => Ok(Some(decoded)),
        Err(ExecutionAttemptError::Rejected(())) => Ok(None),
        Err(ExecutionAttemptError::Deferred(original)) => Err(original),
    }
}

/// Preserve a local Norito refusal before a caller constructs a deterministic rejection.
///
/// Matching surviving field, element and allocation ceilings belong to the current attempt. An
/// allocator failure and an authenticated archive-cap refusal are local even without an enclosing
/// scope. Unverified stream declarations, explicit bounds, malformed input and canonical-depth
/// rejection remain deterministic. A matching surviving
/// narrower caller depth is local, like its field and allocation ceilings. Norito's cumulative
/// scope has no allocation-pool release owner, so this must not invent one.
pub(crate) fn norito_decode_attempt_error<E>(
    error: norito::Error,
    rejected: impl FnOnce(norito::Error) -> E,
) -> ExecutionAttemptError<E> {
    let local_limit = (norito::core::decode_error_matches_active_limits(&error)
        && !(cfg!(all(test, sumeragi_core_mutation = "HC46"))
            && matches!(&error, norito::Error::NestingDepthExceeded { .. })))
        || (cfg!(all(test, sumeragi_core_mutation = "HC33"))
            && norito::core::decode_limits_active()
            && matches!(
                &error,
                norito::Error::ArchiveLengthExceeded { .. }
                    | norito::Error::SequenceLengthExceeded { .. }
                    | norito::Error::FieldLengthExceeded { .. }
                    | norito::Error::TotalElementsExceeded { .. }
                    | norito::Error::TotalAllocationExceeded { .. }
            ));
    let reason = match &error {
        norito::Error::AllocationFailed { .. } => Some(ExecutionDeferral::AllocationUnavailable),
        _ if local_limit => Some(ExecutionDeferral::ActiveMemoryCapacity),
        _ => None,
    };
    if !cfg!(all(test, sumeragi_core_mutation = "HC32"))
        && let Some(reason) = reason
    {
        return ExecutionAttemptError::Deferred(reason.into());
    }
    ExecutionAttemptError::Rejected(rejected(error))
}

/// Preserve a known unavailable public-key parser at a canonical decode boundary.
///
/// Public-key codecs retain the canonical algorithm name in `UnsupportedFeature`.
/// Only that exact identity, coupled with an actually absent parser in this build,
/// becomes local readiness deferral. Unknown features, supported algorithms and
/// malformed input stay with the original caller; resource refusals have their
/// separate original-owner path.
#[must_use]
pub fn crypto_public_key_decode_deferred(error: &norito::Error) -> Option<ExecutionDeferred> {
    iroha_crypto::UnsupportedImplementation::from_public_key_decode_error(error)
        .map(|original| ExecutionDeferral::CryptoImplementationUnavailable(original).into())
}

/// Keep a FASTPQ verifier's own resource refusal apart from its verdict on the proof.
///
/// Every consumer of an AXT proof uses this one rule. `None` means that the verifier completed
/// and refused the proof, its binding or its statement, which all nodes decide alike.
pub(crate) fn fastpq_deferral(error: &fastpq_prover::Error) -> Option<ExecutionDeferred> {
    use fastpq_prover::Error as Proof;
    use iroha_allocation::{ChargedBufferError, PrepaidBufferError};
    match error {
        Proof::LocalDecode(original) => Some(original.clone().into()),
        Proof::AllocationAdmission(original)
        | Proof::AllocationBacking(PrepaidBufferError::Allocation(
            ChargedBufferError::Admission(original),
        )) => Some(original.clone().into()),
        Proof::LocalAllocationUnavailable { .. }
        | Proof::AllocationBacking(_)
        | Proof::AllocationReservation(_)
        | Proof::AllocationForeignPool => Some(ExecutionDeferral::AllocationUnavailable.into()),
        _ => None,
    }
}

/// Classify an account-address parser refusal with the one Norito rule.
///
/// A missing key parser, allocator refusal or limit of a live enclosing scope defers.
/// Every other failure returns `None` and is the caller's completed outcome,
/// including `DecodeResourceLimit` (the I105 symbol bound or checked arithmetic overflow) and a
/// limit no live scope sets, which every node reaches from the same literal.
pub(crate) fn account_address_refusal(
    error: iroha_data_model::account::address::AccountAddressError,
) -> Option<ExecutionDeferred> {
    use iroha_data_model::account::address::AccountAddressError;
    let original = match error {
        AccountAddressError::UnsupportedImplementation(original) => {
            return Some(ExecutionDeferral::CryptoImplementationUnavailable(original).into());
        }
        AccountAddressError::DecodeResource(resource) => norito::Error::from(resource),
        AccountAddressError::ScopedDecodeResource(origin) => {
            norito::Error::ScopedDecodeResource(origin)
        }
        _ => return None,
    };
    match norito_decode_attempt_error(original, |_| ()) {
        ExecutionAttemptError::Deferred(reason) => Some(reason),
        ExecutionAttemptError::Rejected(()) => None,
    }
}

#[cfg(test)]
#[path = "execution_attempt/crypto_decode_tests.rs"]
mod crypto_decode_tests;

/// The same World allocation owner funds both shared policy controls and admitted graphs.
pub(crate) fn policy_decode_pool(
    owner: &crate::state::WorldTransaction<'_, '_>,
) -> iroha_allocation::AllocationBudget {
    let budget = owner.sccp_committee_generations.allocation_budget();
    // SPEC: §13.4 HC974 substitutes the policy decoder's original pool.
    #[cfg(all(test, sumeragi_core_mutation = "HC974"))]
    let budget = iroha_allocation::AllocationBudget::new(budget.limit_bytes());
    budget.clone()
}

/// Decode a native policy with counter controls owned by its executing transaction.
/// Read-only callers use the same canonical kernel without inventing a transaction owner.
/// TODO: admit decoded policy graphs and caller scratch with their own allocation owners.
pub(crate) fn canonical_policy_decode<T>(
    owner: Option<&crate::state::WorldTransaction<'_, '_>>,
    bytes: &[u8],
    limits: norito::DecodeLimits,
) -> Result<T, norito::CanonicalDecodeControlError>
where
    T: norito::NoritoSerialize,
    for<'de> T: norito::NoritoDeserialize<'de>,
{
    if let Some(owner) = owner {
        let budget = &policy_decode_pool(owner);
        if let Some(original) = owner.policy_decode_controls.as_ref() {
            return original.decode(budget, bytes, limits);
        }
        norito::decode_canonical_with_owned_controls(bytes, limits, budget)
    } else {
        norito::core::classify_decode_attempt(|| {
            norito::decode_canonical_with_limits(bytes, limits)
        })
        .map_err(norito::CanonicalDecodeControlError::Decode)
    }
}

/// Preserve the original policy counter admission, allocator, or enclosing decode refusal.
/// An internal prepaid-layout mismatch remains an invariant rejection, never a pool wait.
pub(crate) fn canonical_decode_control_attempt_error<E>(
    error: norito::CanonicalDecodeControlError,
    rejected: impl FnOnce(norito::CanonicalDecodeControlError) -> E,
) -> ExecutionAttemptError<E> {
    use norito::CanonicalDecodeControlError;
    match error {
        CanonicalDecodeControlError::Scope(norito::core::PreparedDecodeScopeError::Allocation(
            original @ iroha_allocation::PrepaidSharedError::Allocator { .. },
        )) => ExecutionAttemptError::Deferred(
            iroha_allocation::AllocatorRefusal::try_from(original)
                .expect("matched physical retained canonical-control refusal")
                .into(),
        ),
        CanonicalDecodeControlError::Scope(_) => {
            ExecutionAttemptError::Deferred(ExecutionDeferral::LocalInvariantViolation.into())
        }
        CanonicalDecodeControlError::Decode(error) => {
            canonical_decode_attempt_error(error, |error| {
                rejected(CanonicalDecodeControlError::Decode(error))
            })
        }
        CanonicalDecodeControlError::Admission(original) => {
            ExecutionAttemptError::Deferred(original.into())
        }
        CanonicalDecodeControlError::Control(
            original @ iroha_allocation::PrepaidSharedError::Allocator { .. },
        ) => ExecutionAttemptError::Deferred(
            iroha_allocation::AllocatorRefusal::try_from(original)
                .expect("matched physical canonical-control refusal")
                .into(),
        ),
        error @ CanonicalDecodeControlError::Control(
            iroha_allocation::PrepaidSharedError::Reservation(_),
        ) => ExecutionAttemptError::Rejected(rejected(error)),
    }
}

/// Consume the canonical decoder's captured origin after its caller scopes retire.
/// A missing public-key parser is local even though the codec has no resource reason
/// for it. Never format a rejection or poison a stored block on that path.
pub(crate) fn canonical_decode_attempt_error<E>(
    error: norito::core::DecodeAttemptError,
    rejected: impl FnOnce(norito::core::DecodeAttemptError) -> E,
) -> ExecutionAttemptError<E> {
    match canonical_decode_deferral(&error) {
        Some(original) => ExecutionAttemptError::Deferred(original),
        None => ExecutionAttemptError::Rejected(rejected(error)),
    }
}

/// Borrow the decoder's captured origin while its actual error owner stays retained for retry.
/// This shares the consuming boundary's classification and invents no pool release source.
pub(crate) fn canonical_decode_deferral(
    error: &norito::core::DecodeAttemptError,
) -> Option<ExecutionDeferred> {
    classify_canonical_decode_deferral(error, crypto_public_key_decode_deferred)
}

/// The decoder records allocator and enclosing-scope provenance. Only the
/// crypto owner knows which public-key parsers this build has.
fn classify_canonical_decode_deferral(
    error: &norito::core::DecodeAttemptError,
    key_parser_unavailable: impl FnOnce(&norito::Error) -> Option<ExecutionDeferred>,
) -> Option<ExecutionDeferred> {
    if cfg!(all(test, sumeragi_core_mutation = "HC32")) {
        return None;
    }
    error
        .local_refusal()
        .map(Into::into)
        .or_else(|| key_parser_unavailable(error.error()))
}

/// Preserve an original native storage/decode refusal before its caller formats a rejection.
///
/// Kura's durable metadata and body decoder share the active cumulative codec scope.
/// Physical buffer failures retain their original allocator error; finite-pool
/// refusals retain their separate release observation. Malformed bytes and
/// changed source slots remain completed errors chosen by the existing caller.
pub(crate) fn kura_read_attempt_error<E>(
    error: crate::kura::Error,
    rejected: impl FnOnce(crate::kura::Error) -> E,
) -> ExecutionAttemptError<E> {
    #[cfg(all(test, sumeragi_core_mutation = "HC206"))]
    return ExecutionAttemptError::Rejected(rejected(error));
    #[cfg(not(all(test, sumeragi_core_mutation = "HC206")))]
    {
        use crate::kura::Error;
        match error {
            Error::CheckpointPrefixDeferred(original) => ExecutionAttemptError::Deferred(*original),
            Error::NoritoFrame(error) => {
                norito_decode_attempt_error(error, |error| rejected(Error::NoritoFrame(error)))
            }
            Error::CodecAttempt(error) => {
                canonical_decode_attempt_error(error, |error| rejected(Error::CodecAttempt(error)))
            }
            Error::NativeFrameConstruction(
                original @ iroha_allocation::ChargedBufferFromChargeError::Allocator { .. },
            ) => ExecutionAttemptError::Deferred(
                iroha_allocation::AllocatorRefusal::try_from(original)
                    .expect("matched original raw-frame constructor allocator failure")
                    .into(),
            ),
            Error::NativeFrameAllocation(error) => {
                let original = match error {
                    iroha_allocation::ChargedBufferError::Admission(original) => original.into(),
                    original @ iroha_allocation::ChargedBufferError::Allocator { .. } => {
                        iroha_allocation::AllocatorRefusal::try_from(original)
                            .expect("matched allocator failure")
                            .into()
                    }
                };
                ExecutionAttemptError::Deferred(original)
            }
            error => ExecutionAttemptError::Rejected(rejected(error)),
        }
    }
}

/// Classify original JSON decoding before a diagnostic can discard local retry identity.
///
/// JSON resource refusals follow the one Norito rule, `norito_decode_attempt_error`: an
/// allocator refusal is local, and a limit is local only while the scope that set it is still
/// live here (a scoped refusal must belong to the current observer; an unscoped one must name a
/// live layer's exact ceiling). A limit that a nested decoder derived from its own input and
/// retired before returning, such as the canonical frame inside `InstructionBox`'s base64 form,
/// is reached by every node from the same bytes, so it is a verdict. A deferral the input could
/// force would stall every block carrying it. `DecodeResourceLimit` (checked-arithmetic overflow
/// without recorded fields), malformed input, intrinsic parser bounds and recursive depth remain
/// completed errors. Rejected scope tags remain unchanged; a saved sibling error cannot gain
/// retry authority from a fresh refusal. Classify inside the scope that produced the refusal.
/// A public key in JSON, including the SCCP genesis operator, may name a parser this
/// node lacks. Preserve its exact algorithm before reporting a malformed literal.
/// The node's runtime-checkpoint receiver classifies its transport JSON with the same rule.
/// A configured archive ceiling is local only after the nested frame's envelope, expansion
/// allowance and checksum pass. An unverified stream declaration cannot carry this evidence.
pub fn json_decode_attempt_error<E>(
    error: norito::json::Error,
    rejected: impl FnOnce(norito::json::Error) -> E,
) -> ExecutionAttemptError<E> {
    classify_json_decode_attempt_error(error, rejected, crypto_public_key_decode_deferred)
}

/// Recognize only a canonical key-parser refusal. An unrelated unsupported
/// feature retains its JSON identity in the caller's completed diagnostic.
fn classify_json_decode_attempt_error<E>(
    error: norito::json::Error,
    rejected: impl FnOnce(norito::json::Error) -> E,
    key_parser_unavailable: impl FnOnce(&norito::Error) -> Option<ExecutionDeferred>,
) -> ExecutionAttemptError<E> {
    let original = match error {
        norito::json::Error::UnsupportedFeature(name) => {
            return match key_parser_unavailable(&norito::Error::UnsupportedFeature(name)) {
                Some(original) => ExecutionAttemptError::Deferred(original),
                None => ExecutionAttemptError::Rejected(rejected(error)),
            };
        }
        norito::json::Error::ScopedDecodeResource(_)
        | norito::json::Error::DecodeResource(_)
        | norito::json::Error::AllocationFailed => error.into_core_error(),
        error => return ExecutionAttemptError::Rejected(rejected(error)),
    };
    match norito_decode_attempt_error(original, norito::json::Error::from_decode_resource) {
        ExecutionAttemptError::Deferred(original) => ExecutionAttemptError::Deferred(original),
        ExecutionAttemptError::Rejected(original) => {
            ExecutionAttemptError::Rejected(rejected(original))
        }
    }
}

/// Preserve the original signed-genesis decoder before projecting completed authentication errors.
///
/// A key or signature this build has no implementation for, or a signed message this node
/// could not encode (a local allocation or encode-work refusal), is not a verdict on the
/// genesis: a node with the implementation or the memory authenticates the same bytes, so it
/// defers.
pub(crate) fn genesis_read_attempt_error<E>(
    error: iroha_data_model::sumeragi_finality::GenesisReadError,
    rejected: impl FnOnce(iroha_data_model::sumeragi_finality::GenesisReadError) -> E,
) -> ExecutionAttemptError<E> {
    use iroha_data_model::sumeragi_finality::GenesisReadError;
    match error {
        GenesisReadError::Json(error) => {
            json_decode_attempt_error(error, |error| rejected(GenesisReadError::Json(error)))
        }
        GenesisReadError::CryptoImplementationUnavailable(original) => {
            ExecutionAttemptError::Deferred(
                ExecutionDeferral::CryptoImplementationUnavailable(original).into(),
            )
        }
        // The reader builds this variant only for a local refusal; a message with no
        // canonical encoding arrives as `Invalid`.
        GenesisReadError::MessageUnencoded(refusal) => {
            match crate::tx::encode_refusal_deferral(refusal) {
                Some(deferral) => ExecutionAttemptError::Deferred(deferral.into()),
                None => ExecutionAttemptError::Rejected(rejected(
                    GenesisReadError::MessageUnencoded(refusal),
                )),
            }
        }
        error @ GenesisReadError::Invalid(_) => ExecutionAttemptError::Rejected(rejected(error)),
    }
}

/// Classify VM failure before any diagnostic conversion can discard local retry identity.
pub(crate) fn vm_attempt_error(
    error: VMError,
    deterministic: impl FnOnce(VMError) -> ValidationFail,
) -> ExecutionAttemptError<ValidationFail> {
    vm_attempt_error_with_rejection(error, deterministic)
}

/// Keep the same original VM retry owner across an instruction or restore rejection boundary.
pub(crate) fn vm_attempt_error_with_rejection<E>(
    error: VMError,
    deterministic: impl FnOnce(VMError) -> E,
) -> ExecutionAttemptError<E> {
    match ExecutionDeferred::try_from_vm_error(error) {
        Ok(reason) => ExecutionAttemptError::Deferred(reason),
        Err(error) => ExecutionAttemptError::Rejected(deterministic(error)),
    }
}

/// Reserve room for `additional` more elements of an execution buffer.
///
/// The caller bounds `additional` by committed state or validated input first, so
/// the request size is the same on every node. Whether the allocator grants it is
/// this node's capacity: a refusal is [`ExecutionDeferral::AllocationUnavailable`],
/// never a completed rejection.
pub(crate) fn reserve_for_execution<T, E>(
    buffer: &mut Vec<T>,
    additional: usize,
) -> Result<(), ExecutionAttemptError<E>> {
    if execution_reservation_refused() || buffer.try_reserve_exact(additional).is_err() {
        return Err(ExecutionAttemptError::Deferred(
            ExecutionDeferral::AllocationUnavailable.into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
thread_local! {
    static REFUSE_EXECUTION_RESERVATIONS: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
}

/// Whether a test on this thread stands in for an exhausted allocator.
#[cfg(test)]
fn execution_reservation_refused() -> bool {
    REFUSE_EXECUTION_RESERVATIONS.with(std::cell::Cell::get)
}

/// Production builds ask only the allocator.
#[cfg(not(test))]
const fn execution_reservation_refused() -> bool {
    false
}

/// Wire query errors cannot own a local decoder scope. Retain the first
/// refusal only during a synchronous execution, never during Torii paging.
#[derive(Default)]
enum QueryAttempt {
    #[default]
    Inactive,
    Active,
    Refused(ExecutionDeferred),
}

thread_local! {
    static QUERY_ATTEMPT: std::cell::Cell<QueryAttempt> = const { std::cell::Cell::new(QueryAttempt::Inactive) };
}

/// Save the original execution owner before projecting into the query API.
pub(crate) fn query_deferral(
    owner: ExecutionDeferred,
) -> iroha_data_model::query::error::QueryExecutionFail {
    QUERY_ATTEMPT.with(|slot| {
        slot.set(match slot.take() {
            QueryAttempt::Active => QueryAttempt::Refused(owner),
            previous => previous,
        });
    });
    iroha_data_model::query::error::QueryExecutionFail::CapacityLimit
}

/// Classify a query buffer reservation whose size the caller bounded first.
///
/// Query helpers return `QueryExecutionFail`, which has no local variant, so a
/// refusal is recorded for the enclosing [`QueryAllocationScope`]: that
/// scope turns the resulting rejection into
/// [`ExecutionDeferral::AllocationUnavailable`]. Outside a scope (Torii paging)
/// the caller still sees `CapacityLimit`.
pub(crate) fn query_reservation(
    reserved: Result<(), std::collections::TryReserveError>,
) -> Result<(), iroha_data_model::query::error::QueryExecutionFail> {
    query_allocation(|| reserved.ok())
}

/// Perform a bounded query allocation and retain physical refusal for its execution owner.
pub(crate) fn query_allocation<T>(
    allocate: impl FnOnce() -> Option<T>,
) -> Result<T, iroha_data_model::query::error::QueryExecutionFail> {
    if !execution_reservation_refused()
        && let Some(value) = allocate()
    {
        return Ok(value);
    }
    Err(query_deferral(
        ExecutionDeferral::AllocationUnavailable.into(),
    ))
}

/// Track physical and decoder refusals in one synchronous query on this thread.
///
/// Guest queries can run deep in contract execution. Keep the validated
/// request and the response in the caller's frame, without passing either
/// through a closure or an extra layer of result storage.
#[must_use = "finish the scope before interpreting the query result"]
pub(crate) struct QueryAllocationScope {
    previous: QueryAttempt,
    // Restoration must happen on the thread that entered the scope.
    _thread: std::marker::PhantomData<*const ()>,
}

impl QueryAllocationScope {
    /// Start an independent observation, saving the enclosing scope.
    pub(crate) fn enter() -> Self {
        Self {
            previous: QUERY_ATTEMPT.with(|slot| slot.replace(QueryAttempt::Active)),
            _thread: std::marker::PhantomData,
        }
    }

    /// Prevent publishing a fallback or rejection after a local refusal.
    /// Keep any existing typed deferral and its original owner.
    pub(crate) fn finish<T, E>(self, result: &mut Result<T, ExecutionAttemptError<E>>) {
        let observed = QUERY_ATTEMPT.with(std::cell::Cell::take);
        drop(self);
        if let QueryAttempt::Refused(owner) = observed
            && !matches!(result, Err(ExecutionAttemptError::Deferred(_)))
        {
            *result = Err(ExecutionAttemptError::Deferred(owner));
        }
    }
}

impl Drop for QueryAllocationScope {
    fn drop(&mut self) {
        QUERY_ATTEMPT.with(|slot| slot.set(std::mem::take(&mut self.previous)));
    }
}

/// Apply the same refusal rule to scratch shared by queries and instructions.
pub(crate) fn with_query_allocation_scope<T, E>(
    run: impl FnOnce() -> Result<T, ExecutionAttemptError<E>>,
) -> Result<T, ExecutionAttemptError<E>> {
    let scope = QueryAllocationScope::enter();
    let mut result = run();
    scope.finish(&mut result);
    result
}

/// Run `body` while every [`reserve_for_execution`] on this thread is refused.
#[cfg(test)]
pub(crate) fn with_refused_execution_reservations<R>(body: impl FnOnce() -> R) -> R {
    /// Restores the previous seam state even if `body` panics.
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            REFUSE_EXECUTION_RESERVATIONS.with(|refused| refused.set(self.0));
        }
    }
    let _restore = Restore(REFUSE_EXECUTION_RESERVATIONS.with(|refused| refused.replace(true)));
    body()
}

/// Run `attempt` under growing encode-work allowances until one lets it finish, so that this
/// node gives out at successive points. `attempt` reports whether it exhausted the allowance.
#[cfg(test)]
pub(crate) fn sweep_encode_work(mut attempt: impl FnMut(norito::core::EncodeWorkLimits) -> bool) {
    let (mut max_operations, mut refusals) = (0, 0);
    while attempt(norito::core::EncodeWorkLimits {
        max_frame_bytes: usize::MAX,
        max_byte_visits: usize::MAX,
        max_operations,
        max_depth: usize::MAX,
    }) {
        refusals += 1;
        max_operations += 1 + max_operations / 8;
    }
    assert!(refusals > 1, "one allowance cannot reach every encoding");
}

impl crate::state::WorldTransaction<'_, '_> {
    /// Retain the first original local retry owner at the common mutation boundary.
    /// This journal field has no serialization or monetary authority.
    pub(crate) fn defer_execution(&self, reason: impl Into<ExecutionDeferred>) -> ValidationFail {
        self.record_execution_deferral(reason);
        ValidationFail::InternalError("local execution attempt did not complete".into())
    }

    /// Keep the first retry owner without constructing a diagnostic that a caller discards.
    pub(crate) fn record_execution_deferral(&self, reason: impl Into<ExecutionDeferred>) {
        self.execution_deferral.borrow_mut().record(reason);
    }

    /// Reserve a committed-bounded instruction buffer, deferring on allocator refusal.
    ///
    /// See [`reserve_for_execution`]. A refusal records this transaction's retry
    /// owner, so the instruction error returned here cannot be published as a
    /// rejection.
    pub(crate) fn reserve_for_execution<T>(
        &self,
        buffer: &mut Vec<T>,
        additional: usize,
    ) -> Result<(), iroha_data_model::isi::error::InstructionExecutionError> {
        reserve_for_execution(buffer, additional)
            .map_err(|error| self.attempt_error_to_instruction_error(error))
    }

    /// Bridge an ISI-owned signature while keeping its original local refusal.
    pub(crate) fn attempt_error_to_instruction_error(
        &self,
        error: ExecutionAttemptError<iroha_data_model::isi::error::InstructionExecutionError>,
    ) -> iroha_data_model::isi::error::InstructionExecutionError {
        match error {
            ExecutionAttemptError::Rejected(error) => error,
            ExecutionAttemptError::Deferred(reason) => {
                self.record_execution_deferral(reason);
                iroha_data_model::isi::error::InstructionExecutionError::InvariantViolation(
                    "local execution attempt did not complete".into(),
                )
            }
        }
    }
}

impl crate::state::StateTransaction<'_, '_> {
    /// Record the first local refusal before bridging a model-owned ISI signature.
    /// The enclosing attempt must extract this owner before settling any output.
    pub(crate) fn defer_execution(
        &mut self,
        reason: impl Into<ExecutionDeferred>,
    ) -> ValidationFail {
        self.world.defer_execution(reason)
    }

    /// Whether local execution refused, even after the caller took its original owner.
    pub(crate) fn is_execution_deferred(&self) -> bool {
        self.world.execution_deferral.borrow().is_refused()
    }

    /// Borrow the retained owner without copying it or clearing its publication guard.
    #[cfg(test)]
    pub(crate) fn borrow_execution_deferral(
        &self,
    ) -> Option<std::cell::Ref<'_, ExecutionDeferred>> {
        std::cell::Ref::filter_map(self.world.execution_deferral.borrow(), |state| {
            state.owner()
        })
        .ok()
    }

    /// Move the original refusal once; this transaction remains forbidden to publish.
    #[cfg(test)]
    pub(crate) fn take_execution_deferral(&mut self) -> Option<ExecutionDeferred> {
        self.world.execution_deferral.borrow_mut().take_owner()
    }

    /// Authorize entry only while no local refusal has occurred in this transaction.
    ///
    /// The first refusal leaves exactly once. Reusing that same transaction after
    /// export is a custody invariant violation, not another copy of the original cause.
    ///
    /// Validators between an encoder and this boundary may keep only their closed error. The
    /// caller's encode-work scope still remembers that this node ran out of allowance, so any
    /// result reached since then is unfinished work. A refused source is a completed verdict.
    pub(crate) fn ensure_execution_ready(&mut self) -> Result<(), ExecutionDeferred> {
        use norito::core::{EncodeWorkRefusal, encode_work_refusal};
        if encode_work_refusal().is_some_and(|refusal| refusal != EncodeWorkRefusal::Source) {
            self.world
                .record_execution_deferral(ExecutionDeferral::ActiveMemoryCapacity);
        }
        self.world.execution_deferral.borrow_mut().ensure_ready()
    }

    /// Bridge a model-owned instruction result while retaining the retry owner.
    pub(crate) fn attempt_error_to_validation_fail(
        &mut self,
        error: ExecutionAttemptError<ValidationFail>,
    ) -> ValidationFail {
        match error {
            ExecutionAttemptError::Rejected(error) => error,
            ExecutionAttemptError::Deferred(reason) => self.defer_execution(reason),
        }
    }

    /// Preserve a local read owner before bridging a model-owned instruction result.
    pub(crate) fn attempt_error_to_instruction_error(
        &mut self,
        error: ExecutionAttemptError<iroha_data_model::isi::error::InstructionExecutionError>,
    ) -> iroha_data_model::isi::error::InstructionExecutionError {
        match error {
            ExecutionAttemptError::Rejected(error) => error,
            ExecutionAttemptError::Deferred(reason) => {
                self.world.record_execution_deferral(reason);
                iroha_data_model::isi::error::InstructionExecutionError::InvariantViolation(
                    "local instruction read did not complete".into(),
                )
            }
        }
    }

    /// Preserve a local VM refusal through an instruction API owned by the model.
    pub(crate) fn vm_error_to_validation_fail(
        &mut self,
        error: VMError,
        deterministic: impl FnOnce(VMError) -> ValidationFail,
    ) -> ValidationFail {
        match ExecutionDeferred::try_from_vm_error(error) {
            Ok(reason) => self.defer_execution(reason),
            Err(error) => deterministic(error),
        }
    }

    /// Hydrate the real verifier registry without certifying a local refusal as rejection.
    ///
    /// Call this before the host borrows this transaction for query execution. The original
    /// verifier refusal moves into the transaction's sticky attempt owner; deterministic
    /// registry defects retain their existing validation diagnostic.
    pub(crate) fn hydrate_zk_snapshots_for_execution<QS>(
        &mut self,
        host: &mut crate::smartcontracts::ivm::host::CoreHostImpl<'_, '_, QS>,
    ) -> Result<(), ValidationFail>
    where
        QS: Default + crate::smartcontracts::ivm::host::QueryStateAccess,
    {
        host.set_zk_snapshots_from_state(self).map_err(|error| {
            self.vm_error_to_validation_fail(error, |error| {
                ValidationFail::InternalError(format!("invalid ZK snapshot state: {error}"))
            })
        })
    }

    /// Keep analysis allocation refusal local before constructing a diagnostic.
    pub(crate) fn program_analysis_error_to_validation_fail(
        &mut self,
        error: ivm::analysis::ProgramAnalysisError,
        context: &str,
    ) -> ValidationFail {
        self.vm_error_to_validation_fail(error.into_vm_error(), |error| {
            ValidationFail::InternalError(format!("invalid admitted {context} analysis: {error}"))
        })
    }
}

#[cfg(test)]
#[path = "execution_attempt/forged_instruction.rs"]
pub(crate) mod forged_instruction;

#[cfg(test)]
pub(crate) mod tests {
    use ivm::error::VMError;
    use ivm_abi::error::{VmDeferral, VmTrap};
    include!("execution_attempt/json_scoped_tests.rs");

    /// One real refusal of a proof decode by a budget around the verifier.
    pub(crate) fn refused_fastpq_decode() -> fastpq_prover::Error {
        let bytes = norito::encode_canonical(&vec!["value".to_owned()]).unwrap();
        let exhausted =
            norito::core::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX);
        let refused = norito::core::with_decode_limits_scope(exhausted, || {
            norito::core::classify_decode_attempt(|| {
                norito::decode_canonical::<Vec<String>>(&bytes)
            })
        });
        fastpq_prover::Error::LocalDecode(refused.unwrap_err().into_local_refusal().unwrap())
    }

    #[test]
    fn fastpq_deferral_keeps_every_local_refusal_and_no_verdict() {
        use fastpq_prover::Error as Proof;
        use iroha_allocation::{AllocationBudget, ChargedBufferError, PrepaidBufferError};
        let admission = || AllocationBudget::new(0).try_reserve_bytes(1).unwrap_err();
        let decode = super::fastpq_deferral(&refused_fastpq_decode()).unwrap();
        assert!(decode.decode_refusal().is_some());
        for error in [
            Proof::AllocationAdmission(admission()),
            Proof::AllocationBacking(PrepaidBufferError::Allocation(
                ChargedBufferError::Admission(admission()),
            )),
        ] {
            let original = super::fastpq_deferral(&error).unwrap();
            assert_eq!(original.allocation_refusal(), Some(&admission()));
        }
        for error in [
            Proof::LocalAllocationUnavailable { context: "test" },
            Proof::AllocationForeignPool,
        ] {
            let original = super::fastpq_deferral(&error).unwrap();
            assert_eq!(
                original.reason(),
                super::ExecutionDeferral::AllocationUnavailable
            );
        }
        for verdict in [
            Proof::CommitmentMismatch,
            Proof::ProducerBusy,
            Proof::Encode(norito::Error::LengthMismatch),
        ] {
            assert!(super::fastpq_deferral(&verdict).is_none());
        }
    }

    #[test]
    fn a_genesis_key_this_build_cannot_check_defers_and_a_refused_one_stays_invalid() {
        use iroha_crypto::{Algorithm, CryptoOperation, UnsupportedImplementation};
        use iroha_data_model::sumeragi_finality::GenesisReadError;
        let missing = UnsupportedImplementation {
            algorithm: Algorithm::Secp256k1,
            operation: CryptoOperation::VerifySignature,
        };
        let deferred = super::genesis_read_attempt_error(
            GenesisReadError::CryptoImplementationUnavailable(missing),
            |_| -> String { panic!("a missing implementation never reaches the rejection mapper") },
        );
        let super::ExecutionAttemptError::Deferred(original) = deferred else {
            panic!("a missing implementation is not a verdict on the genesis");
        };
        assert_eq!(
            original.reason(),
            super::ExecutionDeferral::CryptoImplementationUnavailable(missing)
        );
        let rejected = super::genesis_read_attempt_error(
            GenesisReadError::Invalid("signature refused".into()),
            |error| error.to_string(),
        );
        assert!(matches!(
            rejected,
            super::ExecutionAttemptError::Rejected(message) if message == "signature refused"
        ));
    }

    /// Unit B9: a genesis transaction whose signed message this node could not encode defers
    /// every genesis reader's consumer (the certified-chain adapter, SNS, the snapshot floor,
    /// block post-execution and native genesis policy), with the encoder's own deferral.
    #[test]
    fn a_genesis_message_this_node_cannot_encode_defers() {
        use iroha_data_model::{
            sumeragi_finality::GenesisReadError, transaction::signed::EncodeRefusal,
        };
        for (refusal, expected) in [
            (
                EncodeRefusal::EncodeWork,
                super::ExecutionDeferral::ActiveMemoryCapacity,
            ),
            (
                EncodeRefusal::Allocation,
                super::ExecutionDeferral::AllocationUnavailable,
            ),
        ] {
            let deferred = super::genesis_read_attempt_error(
                GenesisReadError::MessageUnencoded(refusal),
                |_| -> String {
                    panic!("a local encode refusal never reaches the rejection mapper")
                },
            );
            let super::ExecutionAttemptError::Deferred(original) = deferred else {
                panic!("a local encode refusal is not a verdict on the genesis");
            };
            assert_eq!(original.reason(), expected);
        }
    }

    #[test]
    fn query_reservation_refusal_defers_only_inside_a_guest_query_scope() {
        use iroha_data_model::query::error::QueryExecutionFail;
        let mut buffer: Vec<u64> = Vec::new();
        assert!(super::query_reservation(buffer.try_reserve_exact(8)).is_ok());
        let refused = super::with_refused_execution_reservations(|| {
            super::query_reservation(buffer.try_reserve_exact(8))
        });
        assert_eq!(
            refused,
            Err(QueryExecutionFail::CapacityLimit),
            "outside a guest scope the paging caller keeps its own status"
        );
        let scoped: Result<(), super::ExecutionAttemptError<QueryExecutionFail>> =
            super::with_query_allocation_scope(|| {
                super::with_refused_execution_reservations(|| {
                    super::query_reservation(buffer.try_reserve_exact(8))
                })?;
                Ok(())
            });
        let Err(super::ExecutionAttemptError::Deferred(original)) = scoped else {
            panic!("an allocator refusal inside a guest query cannot become a rejection");
        };
        assert_eq!(
            original.reason(),
            super::ExecutionDeferral::AllocationUnavailable
        );
        let deterministic: Result<(), super::ExecutionAttemptError<QueryExecutionFail>> =
            super::with_query_allocation_scope(|| Err(QueryExecutionFail::NotFound.into()));
        assert!(matches!(
            deterministic,
            Err(super::ExecutionAttemptError::Rejected(
                QueryExecutionFail::NotFound
            ))
        ));
        let outer: Result<(), super::ExecutionAttemptError<QueryExecutionFail>> =
            super::with_query_allocation_scope(|| {
                let inner: Result<(), super::ExecutionAttemptError<QueryExecutionFail>> =
                    super::with_query_allocation_scope(|| {
                        let _ = super::with_refused_execution_reservations(|| {
                            super::query_reservation(buffer.try_reserve_exact(8))
                        });
                        Ok(())
                    });
                assert!(
                    matches!(inner, Err(super::ExecutionAttemptError::Deferred(_))),
                    "a swallowed allocation error cannot publish a guest-visible fallback result"
                );
                Err(QueryExecutionFail::NotFound.into())
            });
        assert!(
            matches!(outer, Err(super::ExecutionAttemptError::Rejected(_))),
            "an inner scope's refusal does not leak into its parent"
        );
    }

    #[test]
    fn query_allocation_scope_restores_after_unwind_and_keeps_the_first_owner() {
        let outer = super::QueryAllocationScope::enter();
        let _ = super::query_allocation::<()>(|| None);
        let unwound = std::panic::catch_unwind(|| {
            let _inner = super::QueryAllocationScope::enter();
            panic!("leave a nested query before it reports a result");
        });
        assert!(unwound.is_err());
        let mut fallback: Result<(), super::ExecutionAttemptError<()>> = Ok(());
        outer.finish(&mut fallback);
        assert!(matches!(
            fallback,
            Err(super::ExecutionAttemptError::Deferred(_))
        ));

        let scope = super::QueryAllocationScope::enter();
        let _ = super::query_allocation::<()>(|| None);
        let mut original: Result<(), super::ExecutionAttemptError<()>> =
            Err(super::ExecutionAttemptError::Deferred(
                super::ExecutionDeferral::ActiveMemoryCapacity.into(),
            ));
        scope.finish(&mut original);
        let Err(super::ExecutionAttemptError::Deferred(reason)) = original else {
            panic!("the original deferral must survive");
        };
        assert_eq!(
            reason.reason(),
            super::ExecutionDeferral::ActiveMemoryCapacity
        );
    }

    #[test]
    fn execution_reservation_refusal_defers_and_success_reserves() {
        let mut buffer: Vec<u64> = Vec::new();
        super::reserve_for_execution::<u64, String>(&mut buffer, 16)
            .expect("an available allocator grants a bounded reservation");
        assert!(buffer.capacity() >= 16);
        let mut refused: Vec<u64> = Vec::new();
        let error = super::with_refused_execution_reservations(|| {
            super::reserve_for_execution::<u64, String>(&mut refused, 16)
        })
        .expect_err("the seam stands in for an exhausted allocator");
        let super::ExecutionAttemptError::Deferred(original) = error else {
            panic!("allocator refusal cannot become a completed rejection");
        };
        assert_eq!(
            original.reason(),
            super::ExecutionDeferral::AllocationUnavailable
        );
        assert_eq!(refused.capacity(), 0);
        super::reserve_for_execution::<u64, String>(&mut refused, 1)
            .expect("the seam restores the allocator after its scope");
    }

    #[test]
    fn vm_failure_classification_preserves_custody_for_each_rejection_type() {
        let unfinished: super::ExecutionAttemptError<String> =
            super::vm_attempt_error_with_rejection(
                VMError::Deferred(VmDeferral::HostUnavailable),
                |_| panic!("an unfinished attempt cannot enter the rejection mapper"),
            );
        let super::ExecutionAttemptError::Deferred(original) = unfinished else {
            panic!("original host refusal must remain deferred");
        };
        assert!(matches!(
            original.into_vm_error(),
            VMError::Deferred(VmDeferral::HostUnavailable)
        ));
        let rejected = super::vm_attempt_error_with_rejection(
            VMError::Trap(VmTrap::PermissionDenied),
            |error| error.to_string(),
        );
        assert!(matches!(
            rejected,
            super::ExecutionAttemptError::Rejected(message) if !message.is_empty()
        ));
    }
    #[test]
    fn structured_local_host_causes_survive_vm_and_core_custody() {
        use super::{ExecutionAttemptState, ExecutionDeferred};
        for original in [
            VMError::Deferred(VmDeferral::HostUnavailable),
            VMError::Deferred(VmDeferral::SyscallGasQuoteExceeded {
                quoted: 7,
                actual: 13,
            }),
            VMError::Deferred(VmDeferral::SyscallMeteringModeMismatch { syscall: 57 }),
        ] {
            let expected = original.to_string();
            let mut state = ExecutionAttemptState::Ready;
            let owner =
                ExecutionDeferred::try_from_vm_error(VMError::metered(81, original)).unwrap();
            state.record(owner);
            state.record(ivm::error::ExecutionDeferral::CanonicalHistoryUnavailable);
            let returned = state.take_owner().unwrap().into_vm_error();
            assert_eq!(returned.to_string(), expected);
            assert_eq!(returned.metered_gas(), None);
            assert!(state.take_owner().is_none());
        }
        let metered = VMError::metered(19, VMError::Trap(VmTrap::InvalidOpcode(17)));
        let completed = ExecutionDeferred::try_from_vm_error(metered).unwrap_err();
        assert!(matches!(
            completed.split_metered(),
            (Some(19), VMError::Trap(VmTrap::InvalidOpcode(17)))
        ));
    }

    #[test]
    fn kura_storage_attempt_keeps_original_refusal_and_deterministic_source_error() {
        let pool = iroha_allocation::AllocationBudget::new(8);
        let occupied = pool.try_reserve_bytes(8).unwrap();
        let original = pool.try_reserve_bytes(1).unwrap_err();
        let error = crate::kura::Error::NativeFrameAllocation(
            iroha_allocation::ChargedBufferError::Admission(original.clone()),
        );
        let ExecutionAttemptError::<()>::Deferred(retained) =
            super::kura_read_attempt_error(error, |_| {
                panic!("original pool refusal cannot be rejected")
            })
        else {
            panic!("original storage refusal");
        };
        assert_eq!(retained.allocation_refusal(), Some(&original));
        let error = crate::kura::Error::NativeFrameAllocation(
            iroha_allocation::ChargedBufferError::Allocator { requested_bytes: 8 },
        );
        let ExecutionAttemptError::<()>::Deferred(retained) =
            super::kura_read_attempt_error(error, |_| {
                panic!("physical allocation cannot be rejected")
            })
        else {
            panic!("original storage allocation refusal");
        };
        assert_eq!(retained.reason(), ExecutionDeferral::AllocationUnavailable);
        assert!(retained.allocation_refusal().is_none());
        assert!(matches!(
            retained.allocator_refusal().unwrap().buffer_error(),
            Some(iroha_allocation::ChargedBufferError::Allocator { requested_bytes: 8 })
        ));
        let VMError::Deferred(VmDeferral::AllocatorDeferred(original)) = retained.into_vm_error()
        else {
            panic!("original buffer error crosses VM boundary")
        };
        assert!(matches!(
            original.into_buffer_error().unwrap(),
            iroha_allocation::ChargedBufferError::Allocator { requested_bytes: 8 }
        ));
        assert!(matches!(
            super::kura_read_attempt_error(
                crate::kura::Error::CanonicalBlockWireMismatch { height: 3 },
                std::convert::identity,
            ),
            ExecutionAttemptError::Rejected(crate::kura::Error::CanonicalBlockWireMismatch {
                height: 3
            })
        ));
        drop(occupied);
        assert_eq!(pool.reserved_bytes(), 0);
    }

    #[test]
    fn prepared_signature_attempt_keeps_original_pool_refusal_and_source_invariants() {
        use iroha_data_model::block::{BlockSignatureCustodyError, PreparedSignatureBlockError};
        use norito::core::PreparedDecodeError;
        let pool = iroha_allocation::AllocationBudget::new(8);
        let occupied = pool.try_reserve_bytes(8).unwrap();
        let original = pool.try_reserve_bytes(1).unwrap_err();
        let error = PreparedSignatureBlockError::Decode(PreparedDecodeError::Destination(
            BlockSignatureCustodyError::ControlAdmission(original.clone()),
        ));
        let ExecutionAttemptError::<String>::Deferred(retained) =
            prepared_signature_block_attempt_error(error, |_| {
                panic!("original allocation cannot become rejection")
            })
        else {
            panic!("original local custody refusal");
        };
        assert_eq!(retained.allocation_refusal(), Some(&original));
        assert!(matches!(
            prepared_signature_block_attempt_error(
                PreparedSignatureBlockError::SourceChanged,
                |reason| reason
            ),
            ExecutionAttemptError::Rejected(_)
        ));
        let error =
            PreparedSignatureBlockError::Storage(iroha_allocation::ChargedBufferError::Allocator {
                requested_bytes: 64,
            });
        let ExecutionAttemptError::<()>::Deferred(reason) =
            prepared_signature_block_attempt_error(error, |_| panic!("physical allocator refusal"))
        else {
            panic!("unfinished original allocation")
        };
        assert_eq!(reason.reason(), ExecutionDeferral::AllocationUnavailable);
        assert!(matches!(
            reason.allocator_refusal().unwrap().buffer_error(),
            Some(iroha_allocation::ChargedBufferError::Allocator {
                requested_bytes: 64
            })
        ));
        let VMError::Deferred(VmDeferral::AllocatorDeferred(original)) = reason.into_vm_error()
        else {
            panic!("original buffer cause")
        };
        assert!(matches!(
            original.into_buffer_error().unwrap(),
            iroha_allocation::ChargedBufferError::Allocator {
                requested_bytes: 64
            }
        ));
        drop(occupied);
    }

    #[test]
    fn prepared_certificate_attempt_preserves_original_pool_refusal_and_physical_causes() {
        use iroha_allocation::{
            AllocationBudget, ChargedBufferFromChargeError, SharedFromChargeError,
        };
        use iroha_data_model::block::{
            PreparedSignatureBlockError, commit_certificate::CertificateCustodyError,
        };
        let pool = AllocationBudget::new(8);
        let occupied = pool.try_reserve_bytes(8).unwrap();
        let original = pool.try_reserve_bytes(1).unwrap_err();
        let retained = prepared_signature_block_attempt_error(
            PreparedSignatureBlockError::Certificate(CertificateCustodyError::Admission(
                original.clone(),
            )),
            |_| panic!("original certificate refusal must defer"),
        );
        let ExecutionAttemptError::<String>::Deferred(retained) = retained else {
            panic!("original retained certificate capacity owner");
        };
        assert_eq!(retained.allocation_refusal(), Some(&original));
        assert_eq!(retained.reason(), ExecutionDeferral::ActiveMemoryCapacity);
        let layout = std::alloc::Layout::array::<u8>(31).unwrap();
        for (shared, cause) in [
            (
                false,
                CertificateCustodyError::Buffer(ChargedBufferFromChargeError::Allocator { layout }),
            ),
            (
                true,
                CertificateCustodyError::Control(SharedFromChargeError::Allocator { layout }),
            ),
        ] {
            let retained = prepared_signature_block_attempt_error(
                PreparedSignatureBlockError::Certificate(cause),
                |_| panic!("original physical allocator refusal must defer"),
            );
            let ExecutionAttemptError::<String>::Deferred(retained) = retained else {
                panic!("original physical error")
            };
            assert_eq!(retained.reason(), ExecutionDeferral::AllocationUnavailable);
            assert!(retained.allocation_refusal().is_none());
            let VMError::Deferred(VmDeferral::AllocatorDeferred(original)) =
                retained.into_vm_error()
            else {
                panic!("original lower error retained")
            };
            if shared {
                assert_eq!(
                    original.into_shared_from_charge_error().unwrap(),
                    SharedFromChargeError::Allocator { layout }
                );
            } else {
                assert_eq!(
                    original.into_buffer_from_charge_error().unwrap(),
                    ChargedBufferFromChargeError::Allocator { layout }
                );
            }
        }
        for invariant in [
            CertificateCustodyError::ForeignPool,
            CertificateCustodyError::SourceChanged,
            CertificateCustodyError::LayoutChanged,
            CertificateCustodyError::Incomplete,
        ] {
            let retained = prepared_signature_block_attempt_error(
                PreparedSignatureBlockError::Certificate(invariant),
                |reason| reason,
            );
            assert!(matches!(retained, ExecutionAttemptError::Rejected(_)));
        }
        drop(occupied);
        assert_eq!(pool.reserved_bytes(), 0);
    }

    #[test]
    fn prepared_policy_attempt_keeps_real_pool_physical_and_enclosing_refusal_owners() {
        use iroha_allocation::{
            AllocationBudget, ChargedBufferFromChargeError, SharedFromChargeError,
        };
        use iroha_data_model::{
            block::PreparedSignatureBlockError, da::commitment::DaProofPolicyCustodyError,
        };
        let pool = AllocationBudget::new(8);
        let occupied = pool.try_reserve_bytes(8).unwrap();
        let original = pool.try_reserve_bytes(1).unwrap_err();
        let retained = prepared_signature_block_attempt_error(
            PreparedSignatureBlockError::Policy(DaProofPolicyCustodyError::Admission(
                original.clone(),
            )),
            |_| panic!("actual policy pool refusal must defer"),
        );
        let ExecutionAttemptError::<String>::Deferred(retained) = retained else {
            panic!("original policy capacity owner");
        };
        assert_eq!(retained.allocation_refusal(), Some(&original));
        assert_eq!(retained.reason(), ExecutionDeferral::ActiveMemoryCapacity);
        let layout = std::alloc::Layout::array::<u8>(31).unwrap();
        for (shared, cause) in [
            (
                false,
                DaProofPolicyCustodyError::Buffer(ChargedBufferFromChargeError::Allocator {
                    layout,
                }),
            ),
            (
                true,
                DaProofPolicyCustodyError::Control(SharedFromChargeError::Allocator { layout }),
            ),
        ] {
            let ExecutionAttemptError::<String>::Deferred(retained) =
                prepared_signature_block_attempt_error(
                    PreparedSignatureBlockError::Policy(cause),
                    |_| panic!("original physical policy refusal"),
                )
            else {
                panic!("original physical policy error")
            };
            assert_eq!(retained.reason(), ExecutionDeferral::AllocationUnavailable);
            assert!(retained.allocation_refusal().is_none());
            let VMError::Deferred(VmDeferral::AllocatorDeferred(original)) =
                retained.into_vm_error()
            else {
                panic!("original lower error retained")
            };
            if shared {
                assert_eq!(
                    original.into_shared_from_charge_error().unwrap(),
                    SharedFromChargeError::Allocator { layout }
                );
            } else {
                assert_eq!(
                    original.into_buffer_from_charge_error().unwrap(),
                    ChargedBufferFromChargeError::Allocator { layout }
                );
            }
        }
        let protocol = norito::core::DecodeLimits::new(4096, 4096, 4096, 4096, 64);
        let narrow = norito::core::DecodeLimits::new(4096, 4096, 4096, 1, 64);
        let mut bytes = Vec::new();
        norito::core::SerializePayload::serialize(
            &"original UTF-8".to_owned(),
            &mut norito::core::Encoder::for_buffer(&mut bytes),
        )
        .unwrap();
        let cause = norito::core::with_decode_limits_scope(narrow, || {
            norito::core::classify_decode_attempt(|| {
                norito::core::with_decode_limits_scope(protocol, || {
                    norito::core::borrow_canonical_string(&bytes).map(|_| ())
                })
            })
        })
        .unwrap_err();
        assert_eq!(
            cause.kind(),
            norito::core::DecodeAttemptErrorKind::EnclosingLimit
        );
        assert!(
            matches!(prepared_signature_block_attempt_error(PreparedSignatureBlockError::Policy(DaProofPolicyCustodyError::Decode(cause)),|_|panic!("original caller refusal cannot become invalid policy")),ExecutionAttemptError::<String>::Deferred(reason) if reason.reason()==ExecutionDeferral::ActiveMemoryCapacity)
        );
        drop(occupied);
        assert_eq!(pool.reserved_bytes(), 0);
    }

    #[test]
    fn prepared_commitment_attempt_preserves_original_generated_capacity_and_enclosing_cause_through_retry()
     {
        use iroha_allocation::{AllocationBudget, ChargedBuffer};
        use iroha_crypto::{Hash, Signature};
        use iroha_data_model::{
            block::PreparedSignatureBlockError,
            da::commitment::{
                DaCommitmentBundle, DaCommitmentCustodyError, DaCommitmentRecord, DaProofScheme,
                PreparedDaCommitmentBundle, RetentionClass,
            },
            da::types::{BlobDigest, StorageTicketId},
            sorafs::pin_registry::ManifestDigest,
        };
        use iroha_model_base::topology::LaneId;
        use norito::core::{
            DecodeAttemptErrorKind, DecodeFlagsGuard, DecodeLimits, SequenceSpan,
            with_decode_limits_scope,
        };
        let _flags = DecodeFlagsGuard::enter(0);
        let value = DaCommitmentBundle::default();
        let mut bytes = Vec::new();
        norito::core::SerializePayload::serialize(
            &value,
            &mut norito::core::Encoder::for_buffer(&mut bytes),
        )
        .unwrap();
        let pool = AllocationBudget::new(bytes.len());
        let mut source = ChargedBuffer::new(bytes.len(), &pool).unwrap();
        source.append(&bytes).unwrap();
        let pointer = source.as_slice().as_ptr();
        let hash = iroha_crypto::Hash::new(source.as_slice());
        let mut pending = PreparedDaCommitmentBundle::from_source(
            &source,
            SequenceSpan {
                start: 0,
                end: bytes.len(),
            },
            &pool,
        )
        .unwrap();
        let original = pending.prepare(&source).unwrap_err();
        let DaCommitmentCustodyError::Admission(original) = original else {
            panic!("actual original immutable control capacity must refuse");
        };
        let retained = prepared_signature_block_attempt_error(
            PreparedSignatureBlockError::Commitments(DaCommitmentCustodyError::Admission(
                original.clone(),
            )),
            |_| panic!("actual commitment pool refusal must defer"),
        );
        let ExecutionAttemptError::<String>::Deferred(retained) = retained else {
            panic!("actual original refusal owner");
        };
        assert_eq!(retained.allocation_refusal(), Some(&original));
        assert_eq!(retained.reason(), ExecutionDeferral::ActiveMemoryCapacity);
        pool.set_limit_bytes(
            bytes.len()
                + DaCommitmentBundle::allocation_layout().size()
                + pending.payload_layouts().unwrap()[1].size(),
        );
        pending.prepare(&source).unwrap();
        let admitted = pending
            .finish(&source)
            .unwrap_or_else(|_| panic!("same original source retry"));
        assert!(admitted.admitted_to(&pool));
        assert_eq!(admitted, value);
        drop(admitted);
        assert_eq!(pool.reserved_bytes(), bytes.len());
        // A stack scalar and borrowed empty framing consume no owning-body charge.
        // Exercise the enclosing ceiling with a real canonical commitment element;
        // the sole sequence walker charges its actual serialized body length.
        let record = DaCommitmentRecord {
            lane_id: LaneId::new(7),
            epoch: 42,
            sequence: 3,
            client_blob_id: BlobDigest::new([0x11; 32]),
            manifest_hash: ManifestDigest::new([0x22; 32]),
            proof_scheme: DaProofScheme::SorafsPorBlake3,
            chunk_root: BlobDigest::new([0x33; 32]),
            proof_digest: Some(Hash::prehashed([0x55; 32])),
            retention_class: RetentionClass::default(),
            storage_ticket: StorageTicketId::new([0x66; 32]),
            acknowledgement_sig: Signature::try_from_bytes(&[0x77; 64])
                .expect("checked canonical commitment acknowledgement fixture"),
        };
        let mut record_bytes = Vec::new();
        norito::core::SerializePayload::serialize(
            &record,
            &mut norito::core::Encoder::for_buffer(&mut record_bytes),
        )
        .unwrap();
        let record_body_charge = u64::try_from(record_bytes.len()).unwrap();
        assert!(record_body_charge > 1);
        let owning_value = DaCommitmentBundle::new(vec![record]);
        let mut owning_bytes = Vec::new();
        norito::core::SerializePayload::serialize(
            &owning_value,
            &mut norito::core::Encoder::for_buffer(&mut owning_bytes),
        )
        .unwrap();
        let owning_pool = AllocationBudget::new(owning_bytes.len());
        let mut owning_source = ChargedBuffer::new(owning_bytes.len(), &owning_pool).unwrap();
        owning_source.append(&owning_bytes).unwrap();
        let owning_pointer = owning_source.as_slice().as_ptr();
        let owning_hash = Hash::new(owning_source.as_slice());
        let caller = DecodeLimits::new(4096, 4096, 4096, 1, 64);
        let protocol = DecodeLimits::new(4096, 4096, 4096, 4096, 64);
        let cause = with_decode_limits_scope(caller, || {
            norito::core::classify_decode_attempt(|| {
                with_decode_limits_scope(
                    protocol,
                    || match PreparedDaCommitmentBundle::from_source(
                        &owning_source,
                        SequenceSpan {
                            start: 0,
                            end: owning_bytes.len(),
                        },
                        &owning_pool,
                    ) {
                        Err(DaCommitmentCustodyError::Decode(original)) => {
                            Err::<(), _>(original.into_error())
                        }
                        other => panic!(
                            "same generated original field must preserve enclosing refusal: {}",
                            other.is_err()
                        ),
                    },
                )
            })
        })
        .unwrap_err();
        assert_eq!(cause.kind(), DecodeAttemptErrorKind::EnclosingLimit);
        assert_eq!(
            std::error::Error::source(&cause)
                .expect("retained original error source")
                .downcast_ref::<norito::Error>()
                .expect("actual sole Norito error")
                .decode_resource_error(),
            Some(norito::core::DecodeResourceError::TotalAllocationExceeded {
                attempted: record_body_charge,
                limit: 1,
            })
        );
        assert!(
            matches!(prepared_signature_block_attempt_error(PreparedSignatureBlockError::Commitments(DaCommitmentCustodyError::Decode(cause)),|_|panic!("original caller refusal cannot invalidate commitment bytes")),ExecutionAttemptError::<String>::Deferred(reason) if reason.reason()==ExecutionDeferral::ActiveMemoryCapacity)
        );
        assert_eq!(owning_source.as_slice().as_ptr(), owning_pointer);
        assert_eq!(Hash::new(owning_source.as_slice()), owning_hash);
        assert_eq!(owning_pool.reserved_bytes(), owning_bytes.len());
        let owning_retry = with_decode_limits_scope(protocol, || {
            PreparedDaCommitmentBundle::from_source(
                &owning_source,
                SequenceSpan {
                    start: 0,
                    end: owning_bytes.len(),
                },
                &owning_pool,
            )
        })
        .expect("same canonical owning-body source retries after caller scope retirement");
        assert!(owning_retry.belongs_to(&owning_pool));
        assert_eq!(owning_source.as_slice().as_ptr(), owning_pointer);
        assert_eq!(Hash::new(owning_source.as_slice()), owning_hash);
        assert_eq!(owning_pool.reserved_bytes(), owning_bytes.len());
        drop(owning_retry);
        drop(owning_source);
        assert_eq!(owning_pool.reserved_bytes(), 0);
        assert_eq!(source.as_slice().as_ptr(), pointer);
        assert_eq!(iroha_crypto::Hash::new(source.as_slice()), hash);
        drop(source);
        assert_eq!(pool.reserved_bytes(), 0);
    }

    #[test]
    fn prepared_certificate_attempt_keeps_original_enclosing_decode_cause_after_scope_retirement() {
        use iroha_data_model::block::{
            PreparedSignatureBlockError, commit_certificate::CertificateCustodyError,
        };
        use norito::core::{
            DecodeAttemptErrorKind, DecodeFromSlice, DecodeLimits, Encoder, SerializePayload,
            classify_decode_attempt, decode_field_canonical, with_decode_limits_scope,
        };
        let mut bytes = Vec::new();
        vec![23_u8; 23]
            .serialize(&mut Encoder::for_buffer(&mut bytes))
            .unwrap();
        let protocol = DecodeLimits::new(4096, 4096, 4096, 4096, 64);
        let narrow = DecodeLimits::new(4096, 4096, 4096, 1, 64);
        let original = with_decode_limits_scope(narrow, || {
            classify_decode_attempt(|| {
                with_decode_limits_scope(protocol, || {
                    decode_field_canonical::<Vec<u8>>(&bytes).map(|_| ())
                })
            })
        })
        .unwrap_err();
        assert_eq!(original.kind(), DecodeAttemptErrorKind::EnclosingLimit);
        let retained = prepared_signature_block_attempt_error(
            PreparedSignatureBlockError::Certificate(CertificateCustodyError::Decode(original)),
            |_| panic!("original caller refusal cannot become rejection"),
        );
        assert!(
            matches!(retained, ExecutionAttemptError::<String>::Deferred(ref original)
            if original.reason() == ExecutionDeferral::ActiveMemoryCapacity && original.allocation_refusal().is_none())
        );
        let invalid =
            classify_decode_attempt(|| bool::decode_from_slice(&[2]).map(|_| ())).unwrap_err();
        assert_eq!(invalid.kind(), DecodeAttemptErrorKind::Invalid);
        let original_message = invalid.to_string();
        let rejected = prepared_signature_block_attempt_error(
            PreparedSignatureBlockError::Certificate(CertificateCustodyError::Decode(invalid)),
            |reason| reason,
        );
        assert!(
            matches!(rejected, ExecutionAttemptError::Rejected(actual_rejection) if actual_rejection == (original_message))
        );
    }

    use super::{
        ExecutionAttemptError, ExecutionDeferral, ExecutionDeferred,
        prepared_signature_block_attempt_error,
    };

    #[test]
    fn norito_stream_archive_cap_is_terminal_inside_an_outer_decode_scope() {
        let mut bytes = norito::to_bytes(&vec![7_u64]).unwrap();
        let limit = norito::core::max_archive_len();
        let length_offset = 4 + 1 + 1 + 16 + 1;
        bytes[length_offset..length_offset + 8].copy_from_slice(&(limit + 1).to_le_bytes());
        norito::with_decode_limits_scope(
            norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 32),
            || {
                let short = norito::decode_from_bytes::<Vec<u64>>(&bytes).unwrap_err();
                assert!(matches!(
                    super::norito_decode_attempt_error(short, std::convert::identity),
                    ExecutionAttemptError::Rejected(norito::Error::LengthMismatch)
                ));
                let error =
                    norito::deserialize_stream::<_, Vec<u64>>(bytes.as_slice()).unwrap_err();
                assert!(
                    matches!(&error, norito::Error::ArchiveLengthExceeded { length, limit: actual } if *length == limit + 1 && *actual == limit)
                );
                assert!(
                    matches!(
                        super::norito_decode_attempt_error(error, std::convert::identity),
                        ExecutionAttemptError::Rejected(
                            norito::Error::ArchiveLengthExceeded { .. }
                        )
                    ),
                    "unverified stream cap was mistaken for an inherited local refusal"
                );
            },
        );
    }

    #[test]
    fn norito_inner_format_limits_are_terminal_under_a_wider_outer_scope() {
        let sequence = norito::to_bytes(&vec![7_u64, 11, 13]).unwrap();
        let text = norito::to_bytes(&String::from("bounded field")).unwrap();
        for dimension in 0..4 {
            let mut limits = [usize::MAX; 4];
            limits[dimension] = 0;
            norito::with_decode_limits_scope(
                norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 32),
                || {
                    let inner =
                        norito::DecodeLimits::new(limits[0], limits[1], limits[2], limits[3], 32);
                    let error = if dimension == 1 {
                        norito::decode_from_bytes_with_limits::<String>(&text, inner).unwrap_err()
                    } else {
                        norito::decode_from_bytes_with_limits::<Vec<u64>>(&sequence, inner)
                            .unwrap_err()
                    };
                    assert!(matches!(
                        (dimension, &error),
                        (0, norito::Error::SequenceLengthExceeded { limit: 0, .. })
                            | (1, norito::Error::FieldLengthExceeded { limit: 0, .. })
                            | (2, norito::Error::TotalElementsExceeded { limit: 0, .. })
                            | (3, norito::Error::TotalAllocationExceeded { limit: 0, .. })
                    ));
                    let original = error.decode_resource_error();
                    let ExecutionAttemptError::Rejected(error) =
                        super::norito_decode_attempt_error(error, std::convert::identity)
                    else {
                        panic!(
                            "inner format dimension {dimension} was mistaken for an outer local refusal"
                        );
                    };
                    assert_eq!(error.decode_resource_error(), original);
                    assert_eq!(
                        norito::decode_from_bytes::<Vec<u64>>(&sequence).unwrap(),
                        vec![7_u64, 11, 13]
                    );
                    assert_eq!(
                        norito::decode_from_bytes::<String>(&text).unwrap(),
                        "bounded field"
                    );
                },
            );
        }
    }

    #[test]
    fn norito_outer_allocation_and_element_refusals_retry_original_bytes() {
        let expected = vec![7_u64, 11, 13];
        let bytes = norito::to_bytes(&expected).unwrap();
        for allocation in [false, true] {
            let limits = norito::DecodeLimits::new(
                usize::MAX,
                usize::MAX,
                if allocation { usize::MAX } else { 0 },
                if allocation { 0 } else { usize::MAX },
                usize::MAX,
            );
            let refused = norito::with_decode_limits_scope(limits, || {
                let error = norito::decode_from_bytes::<Vec<u64>>(&bytes).unwrap_err();
                if allocation {
                    assert!(matches!(
                        error,
                        norito::Error::TotalAllocationExceeded { limit: 0, .. }
                    ));
                } else {
                    assert!(matches!(
                        error,
                        norito::Error::TotalElementsExceeded { limit: 0, .. }
                    ));
                }
                super::norito_decode_attempt_error::<()>(error, |_| {
                    panic!("a local decode refusal cannot enter the deterministic mapper")
                })
            });
            let ExecutionAttemptError::Deferred(reason) = refused else {
                panic!("the original local scope must remain retryable")
            };
            assert_eq!(reason.reason(), ExecutionDeferral::ActiveMemoryCapacity);
            assert!(reason.allocation_refusal().is_none());
            let retried = norito::decode_from_bytes::<Vec<u64>>(&bytes).unwrap();
            assert_eq!(retried, expected);
            norito::verify_exact_frame(&retried, &bytes).unwrap();
        }
    }

    #[test]
    fn norito_intrinsic_limits_and_malformed_or_deep_values_remain_rejections() {
        let intrinsic = [
            norito::Error::ArchiveLengthExceeded {
                length: 2,
                limit: 1,
            },
            norito::Error::SequenceLengthExceeded {
                length: 2,
                limit: 1,
            },
            norito::Error::FieldLengthExceeded {
                length: 2,
                limit: 1,
            },
            norito::Error::TotalElementsExceeded {
                attempted: 2,
                limit: 1,
            },
            norito::Error::TotalAllocationExceeded {
                attempted: 2,
                limit: 1,
            },
        ];
        assert!(!norito::core::decode_limits_active());
        for error in intrinsic {
            let expected = error.decode_resource_error();
            let ExecutionAttemptError::Rejected(error) =
                super::norito_decode_attempt_error(error, std::convert::identity)
            else {
                panic!("an intrinsic format bound cannot imply an inherited local refusal")
            };
            assert_eq!(error.decode_resource_error(), expected);
        }
        let bytes = norito::to_bytes(&vec![vec![7_u64]]).unwrap();
        norito::with_decode_limits_scope(
            norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 64),
            || {
                let error = norito::with_decode_limits_scope(
                    norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 0),
                    || norito::decode_from_bytes::<Vec<Vec<u64>>>(&bytes),
                )
                .unwrap_err();
                assert!(matches!(error, norito::Error::NestingDepthExceeded { .. }));
                assert!(matches!(
                    super::norito_decode_attempt_error(error, std::convert::identity),
                    ExecutionAttemptError::Rejected(norito::Error::NestingDepthExceeded { .. })
                ));
                let malformed = norito::decode_from_bytes::<Vec<u64>>(&[]).unwrap_err();
                assert!(malformed.decode_resource_error().is_none());
                assert!(matches!(
                    super::norito_decode_attempt_error(malformed, std::convert::identity),
                    ExecutionAttemptError::Rejected(_)
                ));
            },
        );
    }

    #[test]
    fn original_surviving_narrow_decode_depth_refusal_retries_identical_bytes() {
        let expected = vec![vec![7_u64]];
        let bytes = norito::to_bytes(&expected).unwrap();
        norito::with_decode_limits_scope(
            norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 0),
            || {
                let error = norito::decode_from_bytes::<Vec<Vec<u64>>>(&bytes).unwrap_err();
                assert!(matches!(
                    error,
                    norito::Error::NestingDepthExceeded {
                        depth: 1,
                        limit: 0,
                        context: "decode budget"
                    }
                ));
                let refused = super::norito_decode_attempt_error::<()>(error, |_| {
                    panic!("a surviving narrower caller depth cannot reject original valid bytes")
                });
                let ExecutionAttemptError::Deferred(reason) = refused else {
                    panic!("original local depth must remain retryable")
                };
                assert_eq!(reason.reason(), ExecutionDeferral::ActiveMemoryCapacity);
                assert!(reason.allocation_refusal().is_none());
            },
        );
        let retried = norito::decode_from_bytes::<Vec<Vec<u64>>>(&bytes).unwrap();
        assert_eq!(retried, expected);
        norito::verify_exact_frame(&retried, &bytes).unwrap();
    }

    #[test]
    fn original_inner_decode_depth_limit_is_terminal_after_scope_unwinds() {
        let expected = vec![vec![7_u64]];
        let bytes = norito::to_bytes(&expected).unwrap();
        norito::with_decode_limits_scope(
            norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 64),
            || {
                let error = norito::with_decode_limits_scope(
                    norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 0),
                    || norito::decode_from_bytes::<Vec<Vec<u64>>>(&bytes),
                )
                .unwrap_err();
                let resource = error.decode_resource_error().unwrap();
                assert!(matches!(
                    resource,
                    norito::core::DecodeResourceError::NestingDepthExceeded {
                        depth: 1,
                        limit: 0,
                        context: "decode budget"
                    }
                ));
                let ExecutionAttemptError::Rejected(error) =
                    super::norito_decode_attempt_error(error, std::convert::identity)
                else {
                    panic!("a wider surviving scope cannot borrow a retired inner depth")
                };
                assert_eq!(error.decode_resource_error(), Some(resource));
            },
        );
        let retried = norito::decode_from_bytes::<Vec<Vec<u64>>>(&bytes).unwrap();
        assert_eq!(retried, expected);
        norito::verify_exact_frame(&retried, &bytes).unwrap();
    }

    #[test]
    fn norito_physical_refusal_is_local_without_fabricating_a_pool_waiter() {
        assert!(!norito::core::decode_limits_active());
        let refusal = super::norito_decode_attempt_error::<()>(
            norito::Error::AllocationFailed { bytes: 128 },
            |_| panic!("an allocator refusal must not produce a wire rejection"),
        );
        let ExecutionAttemptError::Deferred(reason) = refusal else {
            panic!("physical allocator refusal is local even without an inherited scope")
        };
        assert_eq!(reason.reason(), ExecutionDeferral::AllocationUnavailable);
        assert!(reason.allocation_refusal().is_none());
    }

    #[test]
    fn original_capacity_refusal_survives_owner_transfer_and_budget_handle_drop() {
        use std::{
            future::Future,
            pin::Pin,
            sync::{
                Arc,
                atomic::{AtomicUsize, Ordering},
            },
            task::{Context, Poll, Wake, Waker},
        };
        #[derive(Default)]
        struct Wakes(AtomicUsize);
        impl Wake for Wakes {
            fn wake(self: Arc<Self>) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }
        let budget = iroha_allocation::AllocationBudget::new(
            8 + iroha_allocation::release::ReleaseRegistration::allocation_layout().size(),
        );
        let mut registration = crate::unit_test_support::release_registration(&budget);
        let occupied = budget.try_reserve_bytes(8).expect("initial reservation");
        let refusal = budget.try_reserve_bytes(1).expect_err("pool is occupied");
        let owner = ExecutionDeferred::from(refusal.clone());
        assert_eq!(owner.reason(), ExecutionDeferral::ActiveMemoryCapacity);
        assert_eq!(owner.allocation_refusal(), Some(&refusal));
        assert_eq!(owner.phase(), None);
        let finalizer = owner.at_native_lane_finalizer();
        assert_eq!(
            finalizer.phase(),
            Some(super::ExecutionPhase::NativeLaneFinalizer)
        );
        assert_eq!(finalizer.reason(), ExecutionDeferral::ActiveMemoryCapacity);
        assert_eq!(finalizer.allocation_refusal(), Some(&refusal));
        let moved = ExecutionDeferred::try_from_vm_error(finalizer.into_vm_error()).unwrap();
        assert_eq!(moved.allocation_refusal(), Some(&refusal));
        assert_eq!(moved.phase(), None, "Core phase is not a VM category");
        drop(budget);
        let Some(iroha_allocation::AllocationRefusal::Capacity { release, .. }) =
            moved.allocation_refusal()
        else {
            panic!("original capacity release evidence must survive");
        };
        let mut release = release.clone().wait_for_release(&mut registration);
        let wakes = Arc::new(Wakes::default());
        let task_waker = Waker::from(Arc::clone(&wakes));
        let mut context = Context::from_waker(&task_waker);
        assert_eq!(Pin::new(&mut release).poll(&mut context), Poll::Pending);
        drop(occupied);
        assert_eq!(wakes.0.load(Ordering::SeqCst), 1);
        assert_eq!(Pin::new(&mut release).poll(&mut context), Poll::Ready(()));
    }

    #[test]
    fn history_provenance_preserves_original_refusal_release_and_earlier_phase() {
        use std::{
            future::Future,
            pin::Pin,
            task::{Context, Poll, Waker},
        };

        use super::ExecutionPhase;

        for phase in [
            ExecutionPhase::HistoryTarget,
            ExecutionPhase::HistoryAncestry,
            ExecutionPhase::NativeLaneFinalizer,
        ] {
            let budget = iroha_allocation::AllocationBudget::new(
                8 + iroha_allocation::release::ReleaseRegistration::allocation_layout().size(),
            );
            let mut registration = crate::unit_test_support::release_registration(&budget);
            let occupied = budget.try_reserve_bytes(8).unwrap();
            let original = budget.try_reserve_bytes(1).unwrap_err();
            let owner = ExecutionDeferred::from(original.clone());
            let owner = match phase {
                ExecutionPhase::HistoryTarget => owner.at_history_target(),
                ExecutionPhase::HistoryAncestry => owner.at_history_ancestry(),
                ExecutionPhase::NativeLaneFinalizer => owner.at_native_lane_finalizer(),
            };
            // A later history caller cannot relabel the boundary which first retained
            // this owner, including the native lane finalizer's execution provenance.
            let owner = owner.at_history_ancestry().at_history_target();
            assert_eq!(owner.phase(), Some(phase));
            assert_eq!(owner.reason(), ExecutionDeferral::ActiveMemoryCapacity);
            assert_eq!(owner.allocation_refusal(), Some(&original));
            let Some(iroha_allocation::AllocationRefusal::Capacity { release, .. }) =
                owner.allocation_refusal()
            else {
                panic!("history context must preserve the original release observation");
            };
            let mut release = release.clone().wait_for_release(&mut registration);
            let mut context = Context::from_waker(Waker::noop());
            assert_eq!(Pin::new(&mut release).poll(&mut context), Poll::Pending);
            drop(occupied);
            assert_eq!(Pin::new(&mut release).poll(&mut context), Poll::Ready(()));
        }
    }

    #[test]
    fn non_capacity_deferral_never_fabricates_a_release_source() {
        let allocator = ExecutionDeferred::from(ExecutionDeferral::AllocationUnavailable);
        assert_eq!(allocator.reason(), ExecutionDeferral::AllocationUnavailable);
        assert!(allocator.allocation_refusal().is_none());
        assert_eq!(allocator.phase(), None);
        let finalizer = allocator.at_native_lane_finalizer();
        assert_eq!(
            finalizer.phase(),
            Some(super::ExecutionPhase::NativeLaneFinalizer)
        );
        assert_eq!(finalizer.reason(), ExecutionDeferral::AllocationUnavailable);
        assert!(finalizer.allocation_refusal().is_none());
        let overflow = ExecutionDeferred::from(iroha_allocation::AllocationRefusal::DemandOverflow);
        assert_eq!(overflow.phase(), None);
        assert!(matches!(
            overflow.allocation_refusal(),
            Some(iroha_allocation::AllocationRefusal::DemandOverflow)
        ));
        let budget = iroha_allocation::AllocationBudget::new(0);
        let impossible = ExecutionDeferred::from(budget.try_reserve_bytes(1).unwrap_err());
        assert_eq!(impossible.phase(), None);
        assert!(matches!(
            impossible.allocation_refusal(),
            Some(iroha_allocation::AllocationRefusal::ExceedsLimit { .. })
        ));
        let restored = ExecutionDeferred::try_from_vm_error(finalizer.into_vm_error()).unwrap();
        assert_eq!(restored.reason(), ExecutionDeferral::AllocationUnavailable);
        assert!(restored.allocation_refusal().is_none());
        let impossible_observation = impossible.allocation_refusal().cloned();
        let restored = ExecutionDeferred::try_from_vm_error(impossible.into_vm_error()).unwrap();
        assert_eq!(
            restored.allocation_refusal(),
            impossible_observation.as_ref()
        );
        assert!(matches!(
            ExecutionDeferred::try_from_vm_error(ivm::VMError::Trap(VmTrap::OutOfMemory)),
            Err(ivm::VMError::Trap(VmTrap::OutOfMemory))
        ));
    }

    #[test]
    fn transaction_bridge_is_sticky_and_does_not_account_gas() {
        use crate::{
            kura::Kura,
            query::store::LiveQueryStore,
            state::{State, World},
        };
        let state = State::new_for_testing(
            World::default(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let mut block = state.block(iroha_data_model::block::BlockHeader::new(
            std::num::NonZeroU64::MIN,
            None,
            None,
            0,
            0,
        ));
        let mut transaction = block.transaction();
        assert!(!transaction.is_execution_deferred());
        let refusal = ivm::VMError::Deferred(VmDeferral::ExecutionDeferred(
            ExecutionDeferral::ActiveMemoryCapacity,
        ));
        transaction.vm_error_to_validation_fail(refusal, |_| {
            panic!("local refusal cannot enter deterministic mapper")
        });
        transaction.defer_execution(ExecutionDeferral::AllocationUnavailable);
        assert_eq!(
            transaction.borrow_execution_deferral().unwrap().reason(),
            ExecutionDeferral::ActiveMemoryCapacity
        );
        assert_eq!(transaction.last_tx_gas_used, 0);
        let failure = transaction
            .vm_error_to_validation_fail(ivm::VMError::Trap(VmTrap::OutOfMemory), |error| {
                iroha_data_model::ValidationFail::NotPermitted(error.to_string())
            });
        assert!(matches!(
            failure,
            iroha_data_model::ValidationFail::NotPermitted(_)
        ));
        assert_eq!(
            transaction.borrow_execution_deferral().unwrap().reason(),
            ExecutionDeferral::ActiveMemoryCapacity
        );
    }

    #[test]
    fn trace_owner_deferral_abandons_writes_without_metering_or_rejection() {
        use crate::{
            kura::Kura,
            query::store::LiveQueryStore,
            state::{State, World},
        };
        use iroha_data_model::{
            Registrable,
            prelude::{Account, Domain},
        };
        use mv::storage::StorageReadOnly as _;

        let reason = ExecutionDeferral::TraceOwnerUnavailable;
        let original = ivm::VMError::Deferred(VmDeferral::ExecutionDeferred(reason));
        let wrapped = ivm::VMError::metered(91, original);
        assert_eq!(wrapped.metered_gas(), None);
        let attempt = super::vm_attempt_error(wrapped, |_| -> iroha_data_model::ValidationFail {
            panic!("trace custody refusal must not enter the rejection mapper")
        });
        let ExecutionAttemptError::Deferred(retained) = attempt else {
            panic!("trace custody refusal cannot complete an execution attempt");
        };
        assert_eq!(retained.reason(), reason);
        assert!(retained.allocation_refusal().is_none());
        let returned_vm = retained.into_vm_error();
        assert!(
            matches!(&returned_vm, VMError::Deferred(VmDeferral::ExecutionDeferred(found)) if *found == reason)
        );

        let owner = iroha_test_samples::ALICE_ID.clone();
        let state = State::new_for_testing(
            World::with([], [Account::new(owner.clone()).build(&owner)], []),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let mut block = state.block(iroha_data_model::block::BlockHeader::new(
            std::num::NonZeroU64::MIN,
            None,
            None,
            0,
            0,
        ));
        let domain =
            iroha_model_base::domain::DomainId::try_new("trace_retry", "universal").unwrap();
        let mut transaction = block.transaction();
        transaction
            .world
            .domains
            .insert(domain.clone(), Domain::new(domain.clone()).build(&owner));
        transaction.vm_error_to_validation_fail(returned_vm, |_| {
            panic!("trace custody refusal must not become a wire rejection")
        });
        transaction.defer_execution(ExecutionDeferral::AllocationUnavailable);
        assert_eq!(
            transaction.borrow_execution_deferral().unwrap().reason(),
            reason
        );
        assert_eq!(transaction.last_tx_gas_used, 0);
        transaction.apply();
        assert!(block.world.domains.get(&domain).is_none());
    }

    #[test]
    fn analysis_refusal_bridge_keeps_original_owner_and_never_accounts_gas() {
        use crate::{
            kura::Kura,
            query::store::LiveQueryStore,
            state::{State, World},
        };
        use ivm::analysis::ProgramAnalysisError;

        let state = State::new_for_testing(
            World::default(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let mut block = state.block(iroha_data_model::block::BlockHeader::new(
            std::num::NonZeroU64::MIN,
            None,
            None,
            0,
            0,
        ));
        let budget = iroha_allocation::AllocationBudget::new(1);
        let occupied = budget.try_reserve_bytes(1).unwrap();
        let refusal = budget.try_reserve_bytes(1).unwrap_err();
        for (context, metadata) in [("generic-program", false), ("generic-trigger", true)] {
            for allocation in [true, false] {
                let original = if allocation {
                    VMError::Deferred(VmDeferral::AllocationDeferred(refusal.clone()))
                } else {
                    VMError::Deferred(VmDeferral::ExecutionDeferred(
                        ExecutionDeferral::AllocationUnavailable,
                    ))
                };
                let expected_reason = original.execution_deferral().unwrap();
                let mut transaction = block.transaction();
                let error = if metadata {
                    ProgramAnalysisError::Metadata(original)
                } else {
                    ProgramAnalysisError::Decode(original)
                };
                transaction.program_analysis_error_to_validation_fail(error, context);
                transaction.defer_execution(ExecutionDeferral::ActiveMemoryCapacity);
                let observed = transaction.borrow_execution_deferral().unwrap();
                assert_eq!(observed.reason(), expected_reason);
                assert_eq!(
                    observed.allocation_refusal(),
                    allocation.then_some(&refusal)
                );
                assert_eq!(transaction.last_tx_gas_used, 0);
            }
        }
        let mut transaction = block.transaction();
        let malformed = transaction.program_analysis_error_to_validation_fail(
            ProgramAnalysisError::Decode(ivm::VMError::Trap(VmTrap::DecodeError)),
            "generic-program",
        );
        assert!(matches!(
            malformed,
            iroha_data_model::ValidationFail::InternalError(_)
        ));
        assert!(!transaction.is_execution_deferred());
        assert_eq!(transaction.last_tx_gas_used, 0);
        drop(occupied);
        assert_eq!(budget.reserved_bytes(), 0);
    }

    #[test]
    fn sticky_deferral_alone_prevents_regular_transaction_publication() {
        use crate::{
            kura::Kura,
            query::store::LiveQueryStore,
            state::{State, World},
        };
        use iroha_data_model::{
            Registrable,
            prelude::{Account, Domain},
        };
        use iroha_model_base::domain::DomainId;
        use mv::storage::StorageReadOnly as _;
        let owner = iroha_test_samples::ALICE_ID.clone();
        let state = State::new_for_testing(
            World::with([], [Account::new(owner.clone()).build(&owner)], []),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let mut block = state.block(iroha_data_model::block::BlockHeader::new(
            std::num::NonZeroU64::MIN,
            None,
            None,
            0,
            0,
        ));
        let domain_id = DomainId::try_new("deferred", "universal").unwrap();
        let mut transaction = block.transaction();
        transaction.world.domains.insert(
            domain_id.clone(),
            Domain::new(domain_id.clone()).build(&owner),
        );
        transaction.defer_execution(ExecutionDeferral::AllocationUnavailable);
        transaction.apply();
        assert!(
            block.world.domains.get(&domain_id).is_none(),
            "a bare local deferral must abandon staged semantic writes"
        );
    }

    #[test]
    fn world_and_state_share_the_first_original_capacity_owner() {
        let state = crate::state::State::new_for_testing(
            crate::state::World::default(),
            crate::kura::Kura::blank_kura_for_testing(),
            crate::query::store::LiveQueryStore::start_test(),
        );
        let mut block = state.block(iroha_data_model::block::BlockHeader::new(
            std::num::NonZeroU64::MIN,
            None,
            None,
            0,
            0,
        ));
        let mut stx = block.transaction();
        let budget = iroha_allocation::AllocationBudget::new(8);
        let occupied = budget.try_reserve_bytes(8).unwrap();
        let original = budget.try_reserve_bytes(1).unwrap_err();
        let refusal = ExecutionAttemptError::<
            iroha_data_model::isi::error::InstructionExecutionError,
        >::Deferred(original.clone().into());
        stx.world.attempt_error_to_instruction_error(refusal);
        stx.defer_execution(ExecutionDeferral::AllocationUnavailable);
        let retained = stx.borrow_execution_deferral().unwrap();
        assert_eq!(retained.reason(), ExecutionDeferral::ActiveMemoryCapacity);
        assert_eq!(retained.allocation_refusal(), Some(&original));
        assert!(stx.world.execution_deferral.borrow().is_refused());
        drop(occupied);
        assert!(budget.try_reserve_bytes(1).is_ok());
    }

    #[test]
    fn poisoned_raw_world_apply_rolls_back_original_fields() {
        use iroha_data_model::{Registrable, prelude::Domain};
        use mv::storage::StorageReadOnly as _;
        let state = crate::state::State::new_for_testing(
            crate::state::World::default(),
            crate::kura::Kura::blank_kura_for_testing(),
            crate::query::store::LiveQueryStore::start_test(),
        );
        let mut block = state.block(iroha_data_model::block::BlockHeader::new(
            std::num::NonZeroU64::MIN,
            None,
            None,
            0,
            0,
        ));
        let domain =
            iroha_model_base::domain::DomainId::try_new("world_retry", "universal").unwrap();
        let mut world = block.world.transaction_without_telemetry(
            iroha_config::parameters::actual::LaneConfig::default(),
            0,
        );
        world.domains.insert(
            domain.clone(),
            Domain::new(domain.clone()).build(&iroha_test_samples::ALICE_ID),
        );
        world.defer_execution(ExecutionDeferral::ActiveMemoryCapacity);
        world.apply();
        assert!(block.world.domains.get(&domain).is_none());
    }

    #[test]
    fn mapping_rejections_cannot_erase_a_local_deferral() {
        let refusal =
            ExecutionAttemptError::<u8>::Deferred(ExecutionDeferral::ActiveMemoryCapacity.into());
        let mapped = refusal.map_rejection(|_| panic!("local refusal is not a rejection"));
        assert!(
            matches!(mapped, ExecutionAttemptError::<()>::Deferred(original)
            if original.reason() == ExecutionDeferral::ActiveMemoryCapacity)
        );
        assert!(matches!(
            ExecutionAttemptError::Rejected(2).map_rejection(|n| n + 3),
            ExecutionAttemptError::Rejected(5)
        ));
    }
    #[test]
    fn vm_projection_preserves_original_refusal_and_does_not_invoke_rejection_mapper() {
        let budget = iroha_allocation::AllocationBudget::new(8);
        let occupied = budget.try_reserve_bytes(8).unwrap();
        let refusal = budget.try_reserve_bytes(1).unwrap_err();
        let error = ExecutionAttemptError::<u8>::Deferred(refusal.clone().into())
            .into_vm_error(|_| panic!("local refusal cannot enter deterministic mapper"));
        assert_eq!(
            ExecutionDeferred::try_from_vm_error(error)
                .unwrap()
                .allocation_refusal(),
            Some(&refusal)
        );
        drop(occupied);
        assert!(matches!(
            ExecutionAttemptError::Rejected(3_u8).into_vm_error(|value| {
                assert_eq!(value, 3);
                ivm::VMError::Trap(VmTrap::PermissionDenied)
            }),
            ivm::VMError::Trap(VmTrap::PermissionDenied)
        ));
    }
}

#[cfg(test)]
mod canonical_refusal_owner_tests {
    use super::*;
    use norito::core::{
        DecodeAttemptErrorKind, DecodeLimits, DecodeLocalRefusalKind, classify_decode_attempt,
        with_decode_limits_scope,
    };

    fn limits(bytes: usize) -> DecodeLimits {
        DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, bytes, usize::MAX)
    }

    #[test]
    fn canonical_refusal_keeps_original_owner_through_vm_and_equal_foreign_scope() {
        let bytes = norito::encode_canonical(&vec![19_u8; 32]).unwrap();
        let cause = with_decode_limits_scope(limits(0), || {
            norito::decode_canonical_for_admission::<Vec<u8>>(
                &bytes,
                norito::canonical_decode_limits(bytes.len()),
            )
        })
        .unwrap_err();
        let original = cause.local_refusal().unwrap();
        let borrowed = canonical_decode_deferral(&cause).unwrap();
        assert_eq!(borrowed.decode_refusal(), Some(&original));
        let ExecutionAttemptError::<()>::Deferred(retained) =
            canonical_decode_attempt_error(cause, |_| panic!("local refusal became rejection"))
        else {
            panic!("canonical admission must defer");
        };
        assert_eq!(retained.decode_refusal(), borrowed.decode_refusal());
        assert_eq!(retained.reason(), ExecutionDeferral::ActiveMemoryCapacity);
        assert!(retained.allocation_refusal().is_none());
        assert_eq!(retained.decode_refusal(), Some(&original));
        assert_eq!(original.kind(), DecodeLocalRefusalKind::EnclosingLimit);
        assert!(
            std::error::Error::source(&retained)
                .unwrap()
                .downcast_ref::<norito::core::DecodeLocalRefusal>()
                .is_some()
        );
        with_decode_limits_scope(limits(0), || {
            let vm = VMError::metered(41, retained.into_vm_error());
            assert_eq!(vm.fault_kind(), None);
            let (gas, vm) = vm.split_metered();
            assert_eq!(gas, None);
            let restored = ExecutionDeferred::try_from_vm_error(vm).unwrap();
            assert_eq!(restored.reason(), borrowed.reason());
            assert_eq!(restored.decode_refusal(), borrowed.decode_refusal());
            assert_eq!(restored.decode_refusal(), Some(&original));
        });
        assert_eq!(
            norito::decode_canonical_for_admission::<Vec<u8>>(
                &bytes,
                norito::canonical_decode_limits(bytes.len())
            )
            .unwrap(),
            vec![19_u8; 32]
        );
    }

    #[test]
    fn canonical_rejections_keep_protocol_and_reconstructed_errors_terminal() {
        let bytes = norito::encode_canonical(&vec![19_u8; 32]).unwrap();
        let protocol = with_decode_limits_scope(limits(0), || {
            norito::decode_canonical_for_admission::<Vec<u8>>(&bytes, limits(0))
        })
        .unwrap_err();
        let reconstructed = classify_decode_attempt(|| {
            Err::<(), _>(norito::Error::TotalAllocationExceeded {
                attempted: 32,
                limit: 0,
            })
        })
        .unwrap_err();
        let malformed =
            classify_decode_attempt(|| Err::<(), _>(norito::Error::LengthMismatch)).unwrap_err();
        for original in [protocol, reconstructed, malformed] {
            assert_eq!(original.kind(), DecodeAttemptErrorKind::Invalid);
            assert!(canonical_decode_deferral(&original).is_none());
            let text = original.to_string();
            let ExecutionAttemptError::Rejected(returned) =
                canonical_decode_attempt_error(original, std::convert::identity)
            else {
                panic!("terminal input failure became deferral");
            };
            assert_eq!(returned.kind(), DecodeAttemptErrorKind::Invalid);
            assert_eq!(returned.to_string(), text);
        }
    }

    #[test]
    fn captured_allocator_fields_survive_core_owner_and_finalizer_context() {
        // The codec classifier trusts its decoder closure's allocation result;
        // this synthetic payload tests transport, not physical allocator authenticity.
        let cause =
            classify_decode_attempt(|| Err::<(), _>(norito::Error::AllocationFailed { bytes: 73 }))
                .unwrap_err();
        let ExecutionAttemptError::<()>::Deferred(retained) =
            canonical_decode_attempt_error(cause, |_| {
                panic!("captured allocator became rejection")
            })
        else {
            panic!("expected retained allocator outcome")
        };
        let retained = retained.at_native_lane_finalizer();
        assert_eq!(retained.phase(), Some(ExecutionPhase::NativeLaneFinalizer));
        assert_eq!(retained.reason(), ExecutionDeferral::AllocationUnavailable);
        assert_eq!(
            retained.decode_refusal().unwrap().allocation_bytes(),
            Some(73)
        );
        assert!(retained.allocation_refusal().is_none());
        let rendered = retained.to_string();
        assert!(rendered.starts_with("native lane finalizer: "));
        let vm = retained.into_vm_error();
        let restored = ExecutionDeferred::try_from_vm_error(vm).unwrap();
        assert_eq!(restored.phase(), None);
        assert_eq!(
            restored.decode_refusal().unwrap().allocation_bytes(),
            Some(73)
        );
    }
}

#[cfg(test)]
mod move_only_owner_tests;

#[cfg(test)]
#[path = "execution_attempt/physical_allocator_tests.rs"]
mod physical_allocator_tests;

#[cfg(test)]
#[test]
fn evidence_decode_retains_the_original_pool_or_physical_failure() {
    use iroha_allocation::{AllocationBudget, ChargedBufferError, PrepaidSharedError};
    use iroha_data_model::{
        block::PreparedSignatureBlockError, consensus::NposEvidenceAdmissionsCustodyError as Cause,
    };
    let pool = AllocationBudget::new(8);
    let held = pool.try_reserve_bytes(8).unwrap();
    let original = pool.try_reserve_bytes(1).unwrap_err();
    let classify = |cause| {
        prepared_signature_block_attempt_error(
            PreparedSignatureBlockError::EvidenceAdmissions(cause),
            |reason| reason,
        )
    };
    for cause in [
        Cause::Buffer(ChargedBufferError::Admission(original.clone())),
        Cause::ControlAdmission(original.clone()),
    ] {
        let ExecutionAttemptError::Deferred(retained) = classify(cause) else {
            panic!("evidence capacity must defer")
        };
        assert_eq!(
            retained.allocation_refusal(),
            Some(&original),
            "HC920 retain the exact evidence capacity refusal"
        );
    }
    for cause in [
        Cause::Buffer(ChargedBufferError::Allocator {
            requested_bytes: 37,
        }),
        Cause::ControlAllocation(PrepaidSharedError::Allocator {
            requested_bytes: 61,
        }),
    ] {
        let ExecutionAttemptError::Deferred(retained) = classify(cause) else {
            panic!("evidence allocator failure must defer")
        };
        assert!(retained.allocation_refusal().is_none());
        let ivm::VMError::Deferred(VmDeferral::AllocatorDeferred(original)) =
            retained.into_vm_error()
        else {
            panic!("lost physical evidence failure")
        };
        assert!(
            matches!(
                original.buffer_error(),
                Some(ChargedBufferError::Allocator {
                    requested_bytes: 37
                })
            ) || matches!(
                original.shared_error(),
                Some(PrepaidSharedError::Allocator {
                    requested_bytes: 61
                })
            )
        );
    }
    assert!(matches!(
        classify(Cause::ForeignPool),
        ExecutionAttemptError::Rejected(_)
    ));
    drop(held);
    assert_eq!(pool.reserved_bytes(), 0);
}

#[cfg(test)]
#[test]
fn prepared_penalty_action_attempt_retains_exact_capacity_and_allocator_causes() {
    use iroha_allocation::{AllocationBudget, ChargedBufferError, PrepaidSharedError};
    use iroha_data_model::{
        block::PreparedSignatureBlockError, consensus::NposPenaltyActionsCustodyError,
    };
    let pool = AllocationBudget::new(8);
    let blocker = pool.try_reserve_bytes(8).unwrap();
    let original = pool.try_reserve_bytes(1).unwrap_err();
    for cause in [
        NposPenaltyActionsCustodyError::Buffer(ChargedBufferError::Admission(original.clone())),
        NposPenaltyActionsCustodyError::ControlAdmission(original.clone()),
    ] {
        let result = prepared_signature_block_attempt_error(
            PreparedSignatureBlockError::PenaltyActions(cause),
            |_| panic!("original action capacity must defer"),
        );
        let ExecutionAttemptError::<String>::Deferred(retained) = result else {
            panic!("original action pool refusal")
        };
        assert_eq!(
            retained.allocation_refusal(),
            Some(&original),
            "field 5 must preserve the exact original capacity cause"
        );
        assert_eq!(retained.reason(), ExecutionDeferral::ActiveMemoryCapacity);
    }
    // Typed transport controls, not evidence of a physical allocator injection.
    for (control, cause) in [
        (
            false,
            NposPenaltyActionsCustodyError::Buffer(ChargedBufferError::Allocator {
                requested_bytes: 31,
            }),
        ),
        (
            true,
            NposPenaltyActionsCustodyError::ControlAllocation(PrepaidSharedError::Allocator {
                requested_bytes: 47,
            }),
        ),
    ] {
        let result = prepared_signature_block_attempt_error(
            PreparedSignatureBlockError::PenaltyActions(cause),
            |_| panic!("original action allocator must defer"),
        );
        let ExecutionAttemptError::<String>::Deferred(retained) = result else {
            panic!("original action allocator refusal")
        };
        assert_eq!(retained.reason(), ExecutionDeferral::AllocationUnavailable);
        assert!(retained.allocation_refusal().is_none());
        let ivm::VMError::Deferred(VmDeferral::AllocatorDeferred(original)) =
            retained.into_vm_error()
        else {
            panic!("original action allocator transport")
        };
        if control {
            assert!(original.buffer_error().is_none());
            assert_eq!(
                original.shared_error(),
                Some(&PrepaidSharedError::Allocator {
                    requested_bytes: 47,
                })
            );
            assert_eq!(
                original.into_shared_error().unwrap(),
                PrepaidSharedError::Allocator {
                    requested_bytes: 47,
                }
            );
        } else {
            assert!(original.shared_error().is_none());
            assert!(matches!(
                original.buffer_error(),
                Some(ChargedBufferError::Allocator {
                    requested_bytes: 31,
                })
            ));
            assert!(matches!(
                original.into_buffer_error().unwrap(),
                ChargedBufferError::Allocator {
                    requested_bytes: 31,
                }
            ));
        }
    }
    drop(blocker);
    assert_eq!(pool.reserved_bytes(), 0);
}

#[cfg(test)]
#[test]
fn prepared_parent_service_attempt_preserves_original_capacity_and_allocator_fields() {
    use iroha_allocation::{AllocationBudget, ChargedBufferFromChargeError, SharedFromChargeError};
    use iroha_data_model::{
        block::PreparedSignatureBlockError, consensus::ParentServiceCustodyError,
    };
    let pool = AllocationBudget::new(8);
    let blocker = pool.try_reserve_bytes(8).unwrap();
    let cause = pool.try_reserve_bytes(1).unwrap_err();
    let result = prepared_signature_block_attempt_error(
        PreparedSignatureBlockError::ParentService(ParentServiceCustodyError::Admission(
            cause.clone(),
        )),
        |_| panic!("original parent-QC credit must defer"),
    );
    let ExecutionAttemptError::<String>::Deferred(retained) = result else {
        panic!("original parent-QC deferral")
    };
    assert_eq!(
        retained.allocation_refusal(),
        Some(&cause),
        "parent-QC decode must retain its original capacity cause"
    );
    assert_eq!(retained.reason(), ExecutionDeferral::ActiveMemoryCapacity);
    // Typed transport controls, not evidence of an injected physical allocator failure.
    let layout = std::alloc::Layout::from_size_align(97, 32).unwrap();
    for (control, original) in [
        (
            false,
            ParentServiceCustodyError::Buffer(ChargedBufferFromChargeError::Allocator { layout }),
        ),
        (
            true,
            ParentServiceCustodyError::Control(SharedFromChargeError::Allocator { layout }),
        ),
    ] {
        let result = prepared_signature_block_attempt_error(
            PreparedSignatureBlockError::ParentService(original),
            |_| panic!("original parent-QC physical refusal must defer"),
        );
        let ExecutionAttemptError::<String>::Deferred(retained) = result else {
            panic!("physical parent-QC refusal")
        };
        assert_eq!(retained.reason(), ExecutionDeferral::AllocationUnavailable);
        assert!(retained.allocation_refusal().is_none());
        let ivm::VMError::Deferred(VmDeferral::AllocatorDeferred(original)) =
            retained.into_vm_error()
        else {
            panic!("typed allocator transport")
        };
        if control {
            assert_eq!(
                original.into_shared_from_charge_error().unwrap(),
                SharedFromChargeError::Allocator { layout }
            );
        } else {
            assert_eq!(
                original.into_buffer_from_charge_error().unwrap(),
                ChargedBufferFromChargeError::Allocator { layout }
            );
        }
    }
    drop(blocker);
    assert_eq!(pool.reserved_bytes(), 0);
}

#[cfg(test)]
mod zk_snapshot_refusal_tests;
