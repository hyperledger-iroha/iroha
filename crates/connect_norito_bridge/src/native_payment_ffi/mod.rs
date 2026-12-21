//! Thin C/JNI ownership adapter over the existing Rust native-payment workflow.
//! No handle, status, JSON or decoded evidence creates a verified receipt capability.
//! TODO: Qualify the exact native artifact and every managed/platform delivery target.

mod context;
mod outcomes;
mod receiver;
mod registry;
mod runtime;

use iroha_payment::workflow::WorkflowBytes;
use libc::{c_int, c_ulong};
use registry::{Kind, Owner};
use std::sync::Arc;
use zeroize::Zeroizing;

pub(super) const INVALID: c_int = -1;
pub(super) const CLOSED: c_int = -2;
pub(super) const RESOURCE: c_int = -3;
pub(super) const BUSY: c_int = -4;
pub(super) const INTERNAL: c_int = -100;
#[derive(Debug)]
pub(super) enum Error {
    Context(context::ContextError),
    Operation(outcomes::Error),
    Registry(registry::RegistryError),
    InputAllocation(std::collections::TryReserveError),
    Invalid,
    OutputCapacity,
}
pub(super) type Result<T> = std::result::Result<T, Error>;
fn context_code(error: &context::ContextError) -> c_int {
    use iroha_data_model::sumeragi_finality::{FinalityReadError, GenesisReadError};
    match error {
        context::ContextError::Invalid => INVALID,
        context::ContextError::Unavailable => RESOURCE,
        context::ContextError::Account(source) => {
            if source.is_decode_resource_limit() {
                RESOURCE
            } else {
                INVALID
            }
        }
        context::ContextError::Payment(original) => match original.as_ref() {
            iroha_payment::client::NativePaymentError::InvalidRequest(_) => INVALID,
            _ => RESOURCE,
        },
        context::ContextError::Json(source) => {
            if source.is_decode_resource_limit() {
                RESOURCE
            } else {
                INVALID
            }
        }
        context::ContextError::Finality(source) => match source.as_ref() {
            FinalityReadError::DecodeResource(_)
            | FinalityReadError::ScratchLimit(_)
            | FinalityReadError::Allocator(_) => RESOURCE,
            FinalityReadError::Genesis(GenesisReadError::Json(source))
                if source.is_decode_resource_limit() =>
            {
                RESOURCE
            }
            _ => INVALID,
        },
    }
}
pub(super) fn code(error: &Error) -> c_int {
    match error {
        Error::Invalid => INVALID,
        Error::Context(source) => context_code(source),
        Error::OutputCapacity => RESOURCE,
        Error::Registry(registry::RegistryError::Closed | registry::RegistryError::WrongKind) => {
            CLOSED
        }
        Error::Registry(registry::RegistryError::Full) => RESOURCE,
        Error::Registry(registry::RegistryError::Poisoned) => INTERNAL,
        Error::InputAllocation(original) => {
            let _ = original;
            RESOURCE
        }
        Error::Operation(original) => match original {
            outcomes::Error::Invalid => INVALID,
            outcomes::Error::Context(source) => context_code(source),
            outcomes::Error::Json(source) => {
                if source.is_decode_resource_limit() {
                    RESOURCE
                } else {
                    INVALID
                }
            }
            outcomes::Error::Wait(runtime::WaitError::Admission) => RESOURCE,
            outcomes::Error::Wait(
                runtime::WaitError::Consumed | runtime::WaitError::NestedRuntime,
            ) => BUSY,
            outcomes::Error::Wait(runtime::WaitError::Poisoned) => INTERNAL,
            outcomes::Error::Wait(runtime::WaitError::Runtime(source)) => {
                let _ = source;
                RESOURCE
            }
            outcomes::Error::Bytes(source) => {
                let _ = source;
                RESOURCE
            }
            outcomes::Error::Inbox(source) => {
                let _ = source;
                RESOURCE
            }
        },
    }
}
fn insert(owner: Owner) -> Result<u64> {
    registry::insert(owner).map_err(Error::Registry)
}
macro_rules! getter {
    ($name:ident, $variant:ident, $type:path) => {
        fn $name(id: u64) -> Result<Arc<$type>> {
            match registry::get(id, Kind::$variant).map_err(Error::Registry)? {
                Owner::$variant(owner) => Ok(owner),
                _ => Err(Error::Invalid),
            }
        }
    };
}
getter!(session, Session, context::Session);
getter!(operation, Operation, context::Operation);
getter!(call, Call, outcomes::Call);
getter!(outcome, Outcome, outcomes::Outcome);
getter!(receipt, Receipt, outcomes::Receipt);
getter!(inbox, Inbox, outcomes::Inbox);
getter!(receiver, Receiver, receiver::Receiver);
getter!(linked_return, LinkedReturn, outcomes::LinkedReturn);

pub(super) fn session_open(
    config: &[u8],
    genesis: &[u8],
    pins: &[u8],
    key: &[u8],
    token: &[u8],
    finality_key: &[u8],
) -> Result<u64> {
    insert(Owner::Session(
        context::open(config, genesis, pins, key, token, finality_key).map_err(Error::Context)?,
    ))
}
pub(super) fn operation_create(id: u64, intent: &[u8], fees: &[u8]) -> Result<u64> {
    insert(Owner::Operation(
        context::payment(session(id)?, intent, fees).map_err(Error::Context)?,
    ))
}
pub(super) fn full_return_create(
    id: u64,
    original: u64,
    expiry: &[u8],
    fees: &[u8],
) -> Result<u64> {
    let session = session(id)?;
    let original = receipt(original)?;
    insert(Owner::Operation(
        context::full_return(session, original.as_ref(), expiry, fees).map_err(Error::Context)?,
    ))
}
pub(super) fn operation_return_terms(id: u64) -> Result<u64> {
    let operation = operation(id)?;
    let context::OperationKind::FullReturn(original) = &operation.original else {
        return Ok(0);
    };
    let _guard = iroha_data_model::account::address::ChainDiscriminantGuard::enter(
        operation.session.discriminant,
    );
    let request = original.request();
    let intent = norito::json::to_value(request.payment().intent())
        .map_err(|source| Error::Operation(outcomes::Error::Json(source)))?;
    let fee_payment = norito::json::to_value(request.payment().fee_payment())
        .map_err(|source| Error::Operation(outcomes::Error::Json(source)))?;
    let link = norito::json::to_value(request.link())
        .map_err(|source| Error::Operation(outcomes::Error::Json(source)))?;
    let value = norito::json!({"intent": intent, "fee_payment": fee_payment, "link": link});
    insert(Owner::Bytes(
        outcomes::json_bytes(&value, &operation.session.pool).map_err(Error::Operation)?,
    ))
}
pub(super) fn outcome_linked_return(id: u64) -> Result<u64> {
    outcome(id)?
        .linked_return
        .as_ref()
        .map(|value| insert(Owner::LinkedReturn(value.clone())))
        .transpose()
        .map(|value| value.unwrap_or(0))
}
pub(super) fn linked_return_receipt(id: u64, original: bool) -> Result<u64> {
    insert(Owner::Receipt(linked_return(id)?.receipt(original)))
}
pub(super) fn linked_return_link(id: u64) -> Result<u64> {
    insert(Owner::Bytes(
        linked_return(id)?.link().map_err(Error::Operation)?,
    ))
}
pub(super) fn full_return_verify(
    original: u64,
    reverse: u64,
    expiry: &[u8],
    fees: &[u8],
) -> Result<u64> {
    let original = receipt(original)?;
    let request = context::full_return_request(&original, expiry, fees).map_err(Error::Context)?;
    let linked = request
        .verify_return((*receipt(reverse)?.original).clone())
        .map_err(|original| Error::Context(context::ContextError::Payment(Box::new(original))))?;
    insert(Owner::LinkedReturn(Arc::new(outcomes::LinkedReturn {
        original: Arc::new(linked),
        pool: original.pool.clone(),
        discriminant: original.discriminant,
    })))
}
pub(super) fn operation_id(id: u64) -> Result<u64> {
    let operation = operation(id)?;
    let bytes = WorkflowBytes::copy_from(
        operation.original.id().to_hex().as_bytes(),
        64,
        &operation.session.pool,
    )
    .map_err(|error| Error::Operation(outcomes::Error::Bytes(error)))?;
    insert(Owner::Bytes(bytes))
}
pub(super) fn start(id: u64, action: u8, options: &[u8]) -> Result<u64> {
    let action = match action {
        0 => outcomes::Action::Submit,
        1 => outcomes::Action::Resume,
        2 => outcomes::Action::Recover,
        _ => return Err(Error::Invalid),
    };
    insert(Owner::Call(
        outcomes::start(operation(id)?, action, options).map_err(Error::Operation)?,
    ))
}
pub(super) fn call_wait(id: u64) -> Result<u64> {
    let call = call(id)?;
    insert(Owner::Outcome(
        outcomes::wait(&call).map_err(Error::Operation)?,
    ))
}
pub(super) fn call_cancel(id: u64) -> Result<()> {
    call(id)?.native.cancel();
    Ok(())
}
pub(super) fn outcome_info(id: u64) -> Result<u64> {
    insert(Owner::Bytes(outcome(id)?.info().map_err(Error::Operation)?))
}
pub(super) fn outcome_receipt(id: u64) -> Result<u64> {
    outcome(id)?
        .receipt
        .as_ref()
        .map(|receipt| insert(Owner::Receipt(receipt.clone())))
        .transpose()
        .map(|value| value.unwrap_or(0))
}
pub(super) fn receipt_bytes(id: u64, projection: u8) -> Result<u64> {
    insert(Owner::Bytes(
        receipt(id)?.bytes(projection).map_err(Error::Operation)?,
    ))
}
pub(super) fn receiver_open(
    options: &[u8],
    genesis: &[u8],
    pins: &[u8],
    intent: &[u8],
) -> Result<u64> {
    insert(Owner::Receiver(
        receiver::Receiver::open(options, genesis, pins, intent).map_err(Error::Context)?,
    ))
}
pub(super) fn receiver_verify(id: u64, bytes: &[u8], execution: bool) -> Result<u64> {
    let receiver = receiver(id)?;
    let outcome = if execution {
        receiver.receipt(bytes)
    } else {
        receiver.verify_next(bytes)
    };
    insert(Owner::Outcome(outcome))
}
pub(super) fn inbox_open(options: &[u8]) -> Result<u64> {
    insert(Owner::Inbox(
        outcomes::Inbox::open(options).map_err(Error::Operation)?,
    ))
}
pub(super) fn inbox_credit(id: u64, proof: u64, customer: &[u8], destination: &[u8]) -> Result<u8> {
    let inbox = inbox(id)?;
    let receipt = receipt(proof)?;
    inbox
        .credit(receipt.as_ref(), customer, destination)
        .map_err(Error::Operation)
}
pub(super) fn inbox_notification(
    id: u64,
    proof: u64,
    customer: &[u8],
    destination: &[u8],
) -> Result<u64> {
    let inbox = inbox(id)?;
    let receipt = receipt(proof)?;
    inbox
        .notification(receipt.as_ref(), customer, destination)
        .map_err(Error::Operation)?
        .map(|bytes| insert(Owner::Bytes(bytes)))
        .transpose()
        .map(|value| value.unwrap_or(0))
}
pub(super) fn inbox_acknowledge(
    id: u64,
    proof: u64,
    customer: &[u8],
    destination: &[u8],
) -> Result<()> {
    let inbox = inbox(id)?;
    let receipt = receipt(proof)?;
    inbox
        .acknowledge(receipt.as_ref(), customer, destination)
        .map_err(Error::Operation)
}
pub(super) fn bytes(id: u64) -> Result<WorkflowBytes> {
    match registry::get(id, Kind::Bytes).map_err(Error::Registry)? {
        Owner::Bytes(bytes) => Ok(bytes),
        _ => Err(Error::Invalid),
    }
}
pub(super) fn close(id: u64, kind: u8) -> Result<()> {
    let kind = match kind {
        0 => Kind::Session,
        1 => Kind::Operation,
        2 => Kind::Call,
        3 => Kind::Outcome,
        4 => Kind::Receipt,
        5 => Kind::Inbox,
        6 => Kind::Receiver,
        7 => Kind::Bytes,
        8 => Kind::LinkedReturn,
        _ => return Err(Error::Invalid),
    };
    registry::close(id, kind).map_err(Error::Registry)
}
fn boundary(f: impl FnOnce() -> Result<()>) -> c_int {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(Ok(())) => 0,
        Ok(Err(original)) => code(&original),
        Err(_) => INTERNAL,
    }
}
unsafe fn input(ptr: *const u8, len: c_ulong, maximum: usize) -> Result<Zeroizing<Vec<u8>>> {
    let len = usize::try_from(len).map_err(|_| Error::Invalid)?;
    if len > maximum || (len != 0 && ptr.is_null()) {
        return Err(Error::Invalid);
    }
    let mut bytes = Zeroizing::new(Vec::new());
    bytes
        .try_reserve_exact(len)
        .map_err(Error::InputAllocation)?;
    if len != 0 {
        // SAFETY: The C caller guarantees immutable readable input for this call;
        // length/null checks precede the sole copy and no borrowed pointer escapes.
        bytes.extend_from_slice(unsafe { std::slice::from_raw_parts(ptr, len) });
    }
    Ok(bytes)
}
unsafe fn handle_out(out: *mut u64, f: impl FnOnce() -> Result<u64>) -> Result<()> {
    if out.is_null() {
        return Err(Error::Invalid);
    }
    // SAFETY: The C caller guarantees a non-overlapping writable output slot.
    unsafe {
        *out = 0;
    }
    let handle = f()?;
    unsafe {
        *out = handle;
    }
    Ok(())
}

/// Exact first-release native payment adapter revision.
#[unsafe(no_mangle)]
pub extern "C" fn connect_norito_native_payment_revision_v1() -> u32 {
    1
}

/// Bind explicit software signer, independently pinned genesis, and original local custody.
/// # Safety
/// Inputs must be readable and immutable for their lengths; outputs must be writable
/// and must not overlap inputs. No borrowed pointer survives this synchronous call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_native_payment_session_open_v1(
    config: *const u8,
    config_len: c_ulong,
    genesis: *const u8,
    genesis_len: c_ulong,
    pins: *const u8,
    pins_len: c_ulong,
    key: *const u8,
    key_len: c_ulong,
    token: *const u8,
    token_len: c_ulong,
    finality_key: *const u8,
    finality_key_len: c_ulong,
    out: *mut u64,
) -> c_int {
    boundary(|| unsafe {
        handle_out(out, || {
            session_open(
                &input(config, config_len, 1024 * 1024)?,
                &input(genesis, genesis_len, 8 * 1024 * 1024)?,
                &input(pins, pins_len, 1024 * 1024)?,
                &input(key, key_len, 16384)?,
                &input(token, token_len, 65536)?,
                &input(finality_key, finality_key_len, 32)?,
            )
        })
    })
}

/// Bind exact payment terms and fees without starting a paid call.
/// # Safety
/// Inputs must be readable and immutable for their lengths; outputs must be writable
/// and must not overlap inputs. No borrowed pointer survives this synchronous call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_native_payment_operation_create_v1(
    id: u64,
    intent: *const u8,
    intent_len: c_ulong,
    fees: *const u8,
    fees_len: c_ulong,
    out: *mut u64,
) -> c_int {
    boundary(|| unsafe {
        handle_out(out, || {
            operation_create(
                id,
                &input(intent, intent_len, 1024 * 1024)?,
                &input(fees, fees_len, 1024 * 1024)?,
            )
        })
    })
}

/// Return an owned original result; absent receipt is zero. Waiting retains native admission through worker teardown.
/// # Safety
/// Inputs must be readable and immutable for their lengths; outputs must be writable
/// and must not overlap inputs. No borrowed pointer survives this synchronous call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_native_payment_operation_id_v1(
    id: u64,
    out: *mut u64,
) -> c_int {
    boundary(|| unsafe { handle_out(out, || operation_id(id)) })
}

/// Return an owned original result; absent receipt is zero. Waiting retains native admission through worker teardown.
/// # Safety
/// Inputs must be readable and immutable for their lengths; outputs must be writable
/// and must not overlap inputs. No borrowed pointer survives this synchronous call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_native_payment_call_wait_v1(
    id: u64,
    out: *mut u64,
) -> c_int {
    boundary(|| unsafe { handle_out(out, || call_wait(id)) })
}

/// Return an owned original result; absent receipt is zero. Waiting retains native admission through worker teardown.
/// # Safety
/// Inputs must be readable and immutable for their lengths; outputs must be writable
/// and must not overlap inputs. No borrowed pointer survives this synchronous call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_native_payment_outcome_info_v1(
    id: u64,
    out: *mut u64,
) -> c_int {
    boundary(|| unsafe { handle_out(out, || outcome_info(id)) })
}

/// Return an owned original result; absent receipt is zero. Waiting retains native admission through worker teardown.
/// # Safety
/// Inputs must be readable and immutable for their lengths; outputs must be writable
/// and must not overlap inputs. No borrowed pointer survives this synchronous call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_native_payment_outcome_receipt_v1(
    id: u64,
    out: *mut u64,
) -> c_int {
    boundary(|| unsafe { handle_out(out, || outcome_receipt(id)) })
}

/// Construct one original future under the named authorization; no execution occurs before wait.
/// # Safety
/// Inputs must be readable and immutable for their lengths; outputs must be writable
/// and must not overlap inputs. No borrowed pointer survives this synchronous call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_native_payment_start_submit_v1(
    id: u64,
    options: *const u8,
    options_len: c_ulong,
    out: *mut u64,
) -> c_int {
    boundary(|| unsafe { handle_out(out, || start(id, 0, &input(options, options_len, 4096)?)) })
}

/// Construct one original future under the named authorization; no execution occurs before wait.
/// # Safety
/// Inputs must be readable and immutable for their lengths; outputs must be writable
/// and must not overlap inputs. No borrowed pointer survives this synchronous call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_native_payment_start_resume_v1(
    id: u64,
    options: *const u8,
    options_len: c_ulong,
    out: *mut u64,
) -> c_int {
    boundary(|| unsafe { handle_out(out, || start(id, 1, &input(options, options_len, 4096)?)) })
}

/// Construct one original future under the named authorization; no execution occurs before wait.
/// # Safety
/// Inputs must be readable and immutable for their lengths; outputs must be writable
/// and must not overlap inputs. No borrowed pointer survives this synchronous call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_native_payment_start_recover_v1(
    id: u64,
    options: *const u8,
    options_len: c_ulong,
    out: *mut u64,
) -> c_int {
    boundary(|| unsafe { handle_out(out, || start(id, 2, &input(options, options_len, 4096)?)) })
}

/// Request observation cancellation; this does not cancel a possible ledger effect or promise prompt wait completion.
#[unsafe(no_mangle)]
pub extern "C" fn connect_norito_native_payment_call_cancel_v1(id: u64) -> c_int {
    boundary(|| call_cancel(id))
}

/// Export informational receipt bytes without serializing verification authority.
/// # Safety
/// Inputs must be readable and immutable for their lengths; outputs must be writable
/// and must not overlap inputs. No borrowed pointer survives this synchronous call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_native_payment_receipt_bytes_v1(
    id: u64,
    projection: u8,
    out: *mut u64,
) -> c_int {
    boundary(|| unsafe { handle_out(out, || receipt_bytes(id, projection)) })
}

/// Bind receiver-only original Global trust and independently expected complete payment terms.
/// # Safety
/// Inputs must be readable and immutable for their lengths; outputs must be writable
/// and must not overlap inputs. No borrowed pointer survives this synchronous call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_native_payment_receiver_open_v1(
    options: *const u8,
    options_len: c_ulong,
    genesis: *const u8,
    genesis_len: c_ulong,
    pins: *const u8,
    pins_len: c_ulong,
    intent: *const u8,
    intent_len: c_ulong,
    out: *mut u64,
) -> c_int {
    boundary(|| unsafe {
        handle_out(out, || {
            receiver_open(
                &input(options, options_len, 4096)?,
                &input(genesis, genesis_len, 8 * 1024 * 1024)?,
                &input(pins, pins_len, 1024 * 1024)?,
                &input(intent, intent_len, 1024 * 1024)?,
            )
        })
    })
}

/// Verify one bounded original proof/evidence input, preserving typed local refusal in the outcome.
/// # Safety
/// Inputs must be readable and immutable for their lengths; outputs must be writable
/// and must not overlap inputs. No borrowed pointer survives this synchronous call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_native_payment_receiver_verify_next_v1(
    id: u64,
    evidence: *const u8,
    evidence_len: c_ulong,
    out: *mut u64,
) -> c_int {
    boundary(|| unsafe {
        handle_out(out, || {
            receiver_verify(id, &input(evidence, evidence_len, 36 * 1024 * 1024)?, false)
        })
    })
}

/// Verify one bounded original proof/evidence input, preserving typed local refusal in the outcome.
/// # Safety
/// Inputs must be readable and immutable for their lengths; outputs must be writable
/// and must not overlap inputs. No borrowed pointer survives this synchronous call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_native_payment_receiver_receipt_v1(
    id: u64,
    evidence: *const u8,
    evidence_len: c_ulong,
    out: *mut u64,
) -> c_int {
    boundary(|| unsafe {
        handle_out(out, || {
            receiver_verify(id, &input(evidence, evidence_len, 36 * 1024 * 1024)?, true)
        })
    })
}

/// Open receiver-owned durable credit and notification uniqueness custody.
/// # Safety
/// Inputs must be readable and immutable for their lengths; outputs must be writable
/// and must not overlap inputs. No borrowed pointer survives this synchronous call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_native_payment_inbox_open_v1(
    options: *const u8,
    options_len: c_ulong,
    out: *mut u64,
) -> c_int {
    boundary(|| unsafe { handle_out(out, || inbox_open(&input(options, options_len, 8192)?)) })
}

/// Record one immutable credit; status is reset to unknown 255 before work, then 0=new, 1=duplicate pending, 2=duplicate acknowledged.
/// # Safety
/// Inputs must be readable and immutable for their lengths; outputs must be writable
/// and must not overlap inputs. No borrowed pointer survives this synchronous call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_native_payment_inbox_credit_v1(
    id: u64,
    proof: u64,
    customer: *const u8,
    customer_len: c_ulong,
    destination: *const u8,
    destination_len: c_ulong,
    out: *mut u8,
) -> c_int {
    boundary(|| unsafe {
        if out.is_null() {
            return Err(Error::Invalid);
        }
        *out = 255;
        let status = inbox_credit(
            id,
            proof,
            &input(customer, customer_len, 1024)?,
            &input(destination, destination_len, 16384)?,
        )?;
        *out = status;
        Ok(())
    })
}

/// Read the pending notification; authenticated absence returns zero.
/// # Safety
/// Inputs must be readable and immutable for their lengths; outputs must be writable
/// and must not overlap inputs. No borrowed pointer survives this synchronous call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_native_payment_inbox_notification_v1(
    id: u64,
    proof: u64,
    customer: *const u8,
    customer_len: c_ulong,
    destination: *const u8,
    destination_len: c_ulong,
    out: *mut u64,
) -> c_int {
    boundary(|| unsafe {
        handle_out(out, || {
            inbox_notification(
                id,
                proof,
                &input(customer, customer_len, 1024)?,
                &input(destination, destination_len, 16384)?,
            )
        })
    })
}

/// Acknowledge notification under the same original verified receipt and immutable bank mapping.
/// # Safety
/// Inputs must be readable and immutable for their lengths; outputs must be writable
/// and must not overlap inputs. No borrowed pointer survives this synchronous call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_native_payment_inbox_acknowledge_v1(
    id: u64,
    proof: u64,
    customer: *const u8,
    customer_len: c_ulong,
    destination: *const u8,
    destination_len: c_ulong,
) -> c_int {
    boundary(|| unsafe {
        inbox_acknowledge(
            id,
            proof,
            &input(customer, customer_len, 1024)?,
            &input(destination, destination_len, 16384)?,
        )
    })
}

/// Close only this owner type; accepted work retains its original independent Arc.
#[unsafe(no_mangle)]
pub extern "C" fn connect_norito_native_payment_session_close_v1(id: u64) -> c_int {
    boundary(|| close(id, 0))
}

/// Close only this owner type; accepted work retains its original independent Arc.
#[unsafe(no_mangle)]
pub extern "C" fn connect_norito_native_payment_operation_close_v1(id: u64) -> c_int {
    boundary(|| close(id, 1))
}

/// Close only this owner type; accepted work retains its original independent Arc.
#[unsafe(no_mangle)]
pub extern "C" fn connect_norito_native_payment_call_close_v1(id: u64) -> c_int {
    boundary(|| close(id, 2))
}

/// Close only this owner type; accepted work retains its original independent Arc.
#[unsafe(no_mangle)]
pub extern "C" fn connect_norito_native_payment_outcome_close_v1(id: u64) -> c_int {
    boundary(|| close(id, 3))
}

/// Close only this owner type; accepted work retains its original independent Arc.
#[unsafe(no_mangle)]
pub extern "C" fn connect_norito_native_payment_receipt_close_v1(id: u64) -> c_int {
    boundary(|| close(id, 4))
}

/// Close only this owner type; accepted work retains its original independent Arc.
#[unsafe(no_mangle)]
pub extern "C" fn connect_norito_native_payment_inbox_close_v1(id: u64) -> c_int {
    boundary(|| close(id, 5))
}

/// Close only this owner type; accepted work retains its original independent Arc.
#[unsafe(no_mangle)]
pub extern "C" fn connect_norito_native_payment_receiver_close_v1(id: u64) -> c_int {
    boundary(|| close(id, 6))
}

/// Close only this owner type; accepted work retains its original independent Arc.
#[unsafe(no_mangle)]
pub extern "C" fn connect_norito_native_payment_bytes_close_v1(id: u64) -> c_int {
    boundary(|| close(id, 7))
}

/// Copy original funded output into caller storage. A short buffer reports required bytes without allocating or copying.
/// # Safety
/// Inputs must be readable and immutable for their lengths; outputs must be writable
/// and must not overlap inputs. No borrowed pointer survives this synchronous call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_native_payment_bytes_read_v1(
    id: u64,
    destination: *mut u8,
    capacity: c_ulong,
    required: *mut c_ulong,
) -> c_int {
    boundary(|| unsafe {
        if required.is_null() {
            return Err(Error::Invalid);
        }
        *required = 0;
        let original = bytes(id)?;
        *required = c_ulong::try_from(original.len()).map_err(|_| Error::Invalid)?;
        let capacity = usize::try_from(capacity).map_err(|_| Error::Invalid)?;
        if capacity < original.len() {
            return Err(Error::OutputCapacity);
        }
        if !original.is_empty() {
            if destination.is_null() {
                return Err(Error::Invalid);
            }
            std::ptr::copy_nonoverlapping(original.as_ref().as_ptr(), destination, original.len());
        }
        Ok(())
    })
}

/// Bind canonical full reverse terms from an original verified receipt and receiver signer; no paid effect.
/// # Safety
/// Input spans must be immutable/readable and output slots writable and nonoverlapping for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_native_payment_full_return_create_v1(
    id: u64,
    original: u64,
    expiry: *const u8,
    expiry_len: c_ulong,
    fees: *const u8,
    fees_len: c_ulong,
    out: *mut u64,
) -> c_int {
    boundary(|| unsafe {
        handle_out(out, || {
            full_return_create(
                id,
                original,
                &input(expiry, expiry_len, 20)?,
                &input(fees, fees_len, 1024 * 1024)?,
            )
        })
    })
}

/// Project one original linked full-return owner; no informational bytes create receipt authority.
/// # Safety
/// Input spans must be immutable/readable and output slots writable and nonoverlapping for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_native_payment_operation_return_terms_v1(
    id: u64,
    out: *mut u64,
) -> c_int {
    boundary(|| unsafe { handle_out(out, || operation_return_terms(id)) })
}

/// Project one original linked full-return owner; no informational bytes create receipt authority.
/// # Safety
/// Input spans must be immutable/readable and output slots writable and nonoverlapping for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_native_payment_outcome_linked_return_v1(
    id: u64,
    out: *mut u64,
) -> c_int {
    boundary(|| unsafe { handle_out(out, || outcome_linked_return(id)) })
}

/// Project one original linked full-return owner; no informational bytes create receipt authority.
/// # Safety
/// Input spans must be immutable/readable and output slots writable and nonoverlapping for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_native_payment_linked_return_original_v1(
    id: u64,
    out: *mut u64,
) -> c_int {
    boundary(|| unsafe { handle_out(out, || linked_return_receipt(id, true)) })
}

/// Project one original linked full-return owner; no informational bytes create receipt authority.
/// # Safety
/// Input spans must be immutable/readable and output slots writable and nonoverlapping for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_native_payment_linked_return_reverse_v1(
    id: u64,
    out: *mut u64,
) -> c_int {
    boundary(|| unsafe { handle_out(out, || linked_return_receipt(id, false)) })
}

/// Project one original linked full-return owner; no informational bytes create receipt authority.
/// # Safety
/// Input spans must be immutable/readable and output slots writable and nonoverlapping for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_native_payment_linked_return_link_v1(
    id: u64,
    out: *mut u64,
) -> c_int {
    boundary(|| unsafe { handle_out(out, || linked_return_link(id)) })
}

/// Verify the exact signed full-return link between two already verified successful native receipts.
/// # Safety
/// Input spans must be immutable/readable and output slots writable and nonoverlapping for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_native_payment_full_return_verify_v1(
    original: u64,
    reverse: u64,
    expiry: *const u8,
    expiry_len: c_ulong,
    fees: *const u8,
    fees_len: c_ulong,
    out: *mut u64,
) -> c_int {
    boundary(|| unsafe {
        handle_out(out, || {
            full_return_verify(
                original,
                reverse,
                &input(expiry, expiry_len, 20)?,
                &input(fees, fees_len, 1024 * 1024)?,
            )
        })
    })
}

/// Close this linked owner without changing either original successful payment.
#[unsafe(no_mangle)]
pub extern "C" fn connect_norito_native_payment_linked_return_close_v1(id: u64) -> c_int {
    boundary(|| close(id, 8))
}

#[cfg(test)]
mod tests;
