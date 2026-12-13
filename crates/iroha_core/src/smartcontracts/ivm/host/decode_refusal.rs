//! Keep a decoder's local refusal apart from its verdict on the bytes.
//!
//! Host syscalls decode untrusted pointer-ABI payloads, JSON carried in them and the
//! host's own query pages. Two kinds of failure come back from those decoders:
//!
//! - Bytes that do not decode, are not the canonical representation, or break a limit
//!   the format itself sets. These are a function of the input alone. Every node reaches
//!   the same verdict, so the syscall traps.
//! - An allocator refusal, or a refusal by a decode budget that encloses the syscall.
//!   These are this node's resource state. The attempt returns `VMError::Deferred`, the
//!   carrier every other local refusal uses (`crate::execution_attempt`). Block production
//!   and block validation retry the attempt (`BlockValidationError::ExecutionDeferred`);
//!   no node records a trap or a transaction rejection for it.
//!
//! A budget counts as enclosing only while it is still active around the caller. A budget
//! that a decode derives from its own input and retires before it returns, such as the
//! `canonical_decode_limits` scope of `norito::decode_canonical`, is a limit of the bytes:
//! its refusal is a verdict. Every enclosing budget must be node-local (an allocation pool
//! or a capacity this node configures). A bound that every node computes from the
//! transaction, the block or committed State belongs to the decode itself and traps; it
//! must never be installed as a scope around a syscall, or its refusal would defer on
//! every node and stall the block.
//!
//! A caller that tries another reading after a failed decode goes through [`norito_reading`]
//! or [`json_reading`]. A local refusal of the first reading is no evidence that the bytes
//! have another meaning, so it defers instead of falling through to the next reading.

use crate::execution_attempt::{
    ExecutionAttemptError, json_decode_attempt_error, norito_decode_attempt_error,
};
use ivm::error::{VMError, VmTrap};

/// Map an `ivm::codec` decode failure to `trap`, keeping a local refusal as its deferral.
///
/// `ivm::codec::decode_canonical_norito` already classifies its error: an enclosing
/// admission or allocator refusal is `VmDeferral::DecodeDeferred`, everything else
/// `VmTrap::NoritoInvalid`.
pub(super) fn codec_failure(trap: VmTrap) -> impl FnOnce(VMError) -> VMError {
    move |error| match error {
        deferred @ VMError::Deferred(_) => deferred,
        _ => VMError::Trap(trap),
    }
}

/// Map a Norito decode failure to `trap`, keeping a local refusal as its deferral.
pub(super) fn norito_failure(trap: VmTrap) -> impl FnOnce(norito::Error) -> VMError {
    move |error| match deferral_of_norito(error) {
        Ok(_completed) => VMError::Trap(trap),
        Err(deferred) => deferred,
    }
}

/// Map a JSON decode failure to `trap`, keeping a local refusal as its deferral.
pub(super) fn json_failure(trap: VmTrap) -> impl FnOnce(norito::json::Error) -> VMError {
    move |error| match deferral_of_json(error) {
        Ok(()) => VMError::Trap(trap),
        Err(deferred) => deferred,
    }
}

/// The value of one reading of bytes that the caller may follow with another reading.
///
/// `Ok(None)` means the bytes are not this reading.
///
/// # Errors
/// Returns `VMError::Deferred` for a local refusal of this reading.
pub(super) fn norito_reading<T>(decoded: Result<T, norito::Error>) -> Result<Option<T>, VMError> {
    match decoded {
        Ok(value) => Ok(Some(value)),
        Err(error) => deferral_of_norito(error).map(|_completed| None),
    }
}

/// The value of one JSON reading that the caller may follow with another reading.
///
/// `Ok(None)` means the value is not this reading.
///
/// # Errors
/// Returns `VMError::Deferred` for a local refusal of this reading.
pub(super) fn json_reading<T>(
    decoded: Result<T, norito::json::Error>,
) -> Result<Option<T>, VMError> {
    match decoded {
        Ok(value) => Ok(Some(value)),
        Err(error) => deferral_of_json(error).map(|()| None),
    }
}

/// Return a completed Norito failure to the caller, or the deferral of a local refusal.
///
/// # Errors
/// Returns `VMError::Deferred` when `error` is an allocator refusal or a refusal by a
/// decode budget that is still active.
fn deferral_of_norito(error: norito::Error) -> Result<norito::Error, VMError> {
    match norito_decode_attempt_error(error, std::convert::identity) {
        ExecutionAttemptError::Rejected(completed) => Ok(completed),
        ExecutionAttemptError::Deferred(owner) => Err(owner.into_vm_error()),
    }
}

/// Return `Ok` for a completed JSON failure, or the deferral of a local refusal.
///
/// The JSON error goes through Core's one JSON rule,
/// [`json_decode_attempt_error`], which is the Norito rule: an allocator refusal defers, and
/// a limit defers only while the budget that set it is still active here. A limit that a
/// nested decoder derived from its own input and retired (an `InstructionBox` in its base64
/// JSON form decodes under `norito::decode_canonical`) is reached by every node for the same
/// bytes, so it stays a verdict.
///
/// # Errors
/// Returns `VMError::Deferred` when `error` is an allocator refusal or a refusal by a
/// decode budget that is still active.
fn deferral_of_json(error: norito::json::Error) -> Result<(), VMError> {
    match json_decode_attempt_error(error, |_| ()) {
        ExecutionAttemptError::Rejected(()) => Ok(()),
        ExecutionAttemptError::Deferred(owner) => Err(owner.into_vm_error()),
    }
}
