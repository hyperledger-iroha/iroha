//! Mobile payment sessions shared by the C and JNI adapters.
//!
//! Only this owner opens the mobile transport and retains workflow and finality capabilities.
//! Adapters exchange bounded inputs, typed handles and funded read-only projections.
#![forbid(unsafe_code)]

mod context;
mod outcomes;
mod receiver;
mod registry;
mod runtime;

use iroha_payment::workflow::WorkflowBytes;
use registry::{Kind, Owner};
use std::ffi::c_int;
use std::sync::Arc;

/// Invalid request or buffer.
pub const INVALID: c_int = -1;

/// Closed handle or wrong owner type.
pub const CLOSED: c_int = -2;

/// Local capacity or allocation refusal.
pub const RESOURCE: c_int = -3;

/// Work cannot be accepted in the current context.
pub const BUSY: c_int = -4;

/// Internal failure at an adapter boundary.
pub const INTERNAL: c_int = -100;
#[derive(Debug)]
enum Reason {
    Context(context::ContextError),
    Operation(outcomes::Error),
    Registry(registry::RegistryError),
    InputAllocation(std::collections::TryReserveError),
    Invalid,
    OutputCapacity,
}
/// Payment failure with the original payment or allocation error held privately.
#[derive(Debug)]
pub struct Error(Reason);

impl From<Reason> for Error {
    fn from(reason: Reason) -> Self {
        Self(reason)
    }
}
impl Error {
    /// The foreign input or output span is invalid.
    pub const INVALID_INPUT: Self = Self(Reason::Invalid);
    /// The caller's output buffer is too short for the original bytes.
    pub const OUTPUT_CAPACITY: Self = Self(Reason::OutputCapacity);
    /// Preserve a refused allocation from an adapter's input snapshot.
    pub fn input_allocation(source: std::collections::TryReserveError) -> Self {
        Self(Reason::InputAllocation(source))
    }
}

/// A completed operation or an original local failure.
pub type Result<T> = std::result::Result<T, Error>;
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

/// Project the original error onto the shared C and JNI status codes.
pub fn code(error: &Error) -> c_int {
    match &error.0 {
        Reason::Invalid => INVALID,
        Reason::Context(source) => context_code(source),
        Reason::OutputCapacity => RESOURCE,
        Reason::Registry(registry::RegistryError::Closed | registry::RegistryError::WrongKind) => {
            CLOSED
        }
        Reason::Registry(registry::RegistryError::Full) => RESOURCE,
        Reason::Registry(registry::RegistryError::Poisoned) => INTERNAL,
        Reason::InputAllocation(original) => {
            let _ = original;
            RESOURCE
        }
        Reason::Operation(original) => match original {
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
    registry::insert(owner).map_err(|source| Error(Reason::Registry(source)))
}
macro_rules! getter {
    ($name:ident, $variant:ident, $type:path) => {
        fn $name(id: u64) -> Result<Arc<$type>> {
            match registry::get(id, Kind::$variant).map_err(Reason::Registry)? {
                Owner::$variant(owner) => Ok(owner),
                _ => Err(Error::INVALID_INPUT),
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

/// Authenticate genesis and bind the runtime-only signing inputs to a payment session.
pub fn session_open(
    config: &[u8],
    genesis: &[u8],
    pins: &[u8],
    key: &[u8],
    token: &[u8],
    finality_key: &[u8],
) -> Result<u64> {
    insert(Owner::Session(
        context::open(config, genesis, pins, key, token, finality_key).map_err(Reason::Context)?,
    ))
}

/// Bind payment terms and fee limits without submitting anything.
pub fn operation_create(id: u64, intent: &[u8], fees: &[u8]) -> Result<u64> {
    insert(Owner::Operation(
        context::payment(session(id)?, intent, fees).map_err(Reason::Context)?,
    ))
}

/// Bind the full reverse payment to a verified original receipt.
pub fn full_return_create(id: u64, original: u64, expiry: &[u8], fees: &[u8]) -> Result<u64> {
    let session = session(id)?;
    let original = receipt(original)?;
    insert(Owner::Operation(
        context::full_return(session, original.as_ref(), expiry, fees).map_err(Reason::Context)?,
    ))
}

/// Return reviewable full-return terms or zero for a forward payment.
pub fn operation_return_terms(id: u64) -> Result<u64> {
    let operation = operation(id)?;
    let context::OperationKind::FullReturn(original) = &operation.original else {
        return Ok(0);
    };
    let _guard = iroha_data_model::account::address::ChainDiscriminantGuard::enter(
        operation.session.discriminant,
    );
    let request = original.request();
    let intent = norito::json::to_value(request.payment().intent())
        .map_err(|source| Reason::Operation(outcomes::Error::Json(source)))?;
    let fee_payment = norito::json::to_value(request.payment().fee_payment())
        .map_err(|source| Reason::Operation(outcomes::Error::Json(source)))?;
    let link = norito::json::to_value(request.link())
        .map_err(|source| Reason::Operation(outcomes::Error::Json(source)))?;
    let value = norito::json!({"intent": intent, "fee_payment": fee_payment, "link": link});
    insert(Owner::Bytes(
        outcomes::json_bytes(&value, &operation.session.pool).map_err(Reason::Operation)?,
    ))
}

/// Retain the verified return link when present, otherwise return zero.
pub fn outcome_linked_return(id: u64) -> Result<u64> {
    outcome(id)?
        .linked_return
        .as_ref()
        .map(|value| insert(Owner::LinkedReturn(value.clone())))
        .transpose()
        .map(|value| value.unwrap_or(0))
}

/// Retain the requested original or reverse receipt from a verified link.
pub fn linked_return_receipt(id: u64, original: bool) -> Result<u64> {
    insert(Owner::Receipt(linked_return(id)?.receipt(original)))
}

/// Retain the serialized business link for a verified return.
pub fn linked_return_link(id: u64) -> Result<u64> {
    insert(Owner::Bytes(
        linked_return(id)?.link().map_err(Reason::Operation)?,
    ))
}

/// Verify two independently authenticated receipts against the original reverse terms.
pub fn full_return_verify(original: u64, reverse: u64, expiry: &[u8], fees: &[u8]) -> Result<u64> {
    let original = receipt(original)?;
    let request = context::full_return_request(&original, expiry, fees).map_err(Reason::Context)?;
    let linked = request
        .verify_return((*receipt(reverse)?.original).clone())
        .map_err(|original| Reason::Context(context::ContextError::Payment(Box::new(original))))?;
    insert(Owner::LinkedReturn(Arc::new(outcomes::LinkedReturn {
        original: Arc::new(linked),
        pool: original.pool.clone(),
        discriminant: original.discriminant,
    })))
}

/// Retain the exact workflow identity of an operation.
pub fn operation_id(id: u64) -> Result<u64> {
    let operation = operation(id)?;
    retain_output(
        operation.original.id().to_hex().as_bytes(),
        64,
        &operation.session.pool,
    )
}

/// Retain only ordinary output bytes under an explicit pool and size limit.
/// A byte handle cannot be used as a payment, operation or receipt.
pub fn retain_output(
    input: &[u8],
    limit: usize,
    pool: &iroha_allocation::AllocationBudget,
) -> Result<u64> {
    let bytes = WorkflowBytes::copy_from(input, limit, pool)
        .map_err(|error| Reason::Operation(outcomes::Error::Bytes(error)))?;
    insert(Owner::Bytes(bytes))
}

/// Accept one submit, resume or read-only recovery call under the session budget.
pub fn start(id: u64, action: u8, options: &[u8]) -> Result<u64> {
    let action = match action {
        0 => outcomes::Action::Submit,
        1 => outcomes::Action::Resume,
        2 => outcomes::Action::Recover,
        _ => return Err(Error::INVALID_INPUT),
    };
    insert(Owner::Call(
        outcomes::start(operation(id)?, action, options).map_err(Reason::Operation)?,
    ))
}

/// Wait once for an accepted call and retain the original outcome.
pub fn call_wait(id: u64) -> Result<u64> {
    let call = call(id)?;
    insert(Owner::Outcome(
        outcomes::wait(&call).map_err(Reason::Operation)?,
    ))
}

/// Request observation cancellation without asserting a ledger outcome.
pub fn call_cancel(id: u64) -> Result<()> {
    call(id)?.native.cancel();
    Ok(())
}

/// Retain the public outcome description.
pub fn outcome_info(id: u64) -> Result<u64> {
    insert(Owner::Bytes(
        outcome(id)?.info().map_err(Reason::Operation)?,
    ))
}

/// Retain a verified receipt when present, otherwise return zero.
pub fn outcome_receipt(id: u64) -> Result<u64> {
    outcome(id)?
        .receipt
        .as_ref()
        .map(|receipt| insert(Owner::Receipt(receipt.clone())))
        .transpose()
        .map(|value| value.unwrap_or(0))
}

/// Retain the selected projection of an authenticated receipt.
pub fn receipt_bytes(id: u64, projection: u8) -> Result<u64> {
    insert(Owner::Bytes(
        receipt(id)?.bytes(projection).map_err(Reason::Operation)?,
    ))
}

/// Open an independent receipt verifier from pinned genesis and payment terms.
pub fn receiver_open(options: &[u8], genesis: &[u8], pins: &[u8], intent: &[u8]) -> Result<u64> {
    insert(Owner::Receiver(
        receiver::Receiver::open(options, genesis, pins, intent).map_err(Reason::Context)?,
    ))
}

/// Verify the next proof or execution evidence against the receiver’s current prefix.
pub fn receiver_verify(id: u64, bytes: &[u8], execution: bool) -> Result<u64> {
    let receiver = receiver(id)?;
    let outcome = if execution {
        receiver.receipt(bytes)
    } else {
        receiver.verify_next(bytes)
    };
    insert(Owner::Outcome(outcome))
}

/// Open an inbox with explicit storage and allocation limits.
pub fn inbox_open(options: &[u8]) -> Result<u64> {
    insert(Owner::Inbox(
        outcomes::Inbox::open(options).map_err(Reason::Operation)?,
    ))
}

/// Credit a customer from a verified original receipt at most once.
pub fn inbox_credit(id: u64, proof: u64, customer: &[u8], destination: &[u8]) -> Result<u8> {
    let inbox = inbox(id)?;
    let receipt = receipt(proof)?;
    inbox
        .credit(receipt.as_ref(), customer, destination)
        .map_err(|source| Error(Reason::Operation(source)))
}

/// Retain a pending inbox notification or return zero.
pub fn inbox_notification(id: u64, proof: u64, customer: &[u8], destination: &[u8]) -> Result<u64> {
    let inbox = inbox(id)?;
    let receipt = receipt(proof)?;
    inbox
        .notification(receipt.as_ref(), customer, destination)
        .map_err(Reason::Operation)?
        .map(|bytes| insert(Owner::Bytes(bytes)))
        .transpose()
        .map(|value| value.unwrap_or(0))
}

/// Acknowledge a notification for the original credit and customer.
pub fn inbox_acknowledge(id: u64, proof: u64, customer: &[u8], destination: &[u8]) -> Result<()> {
    let inbox = inbox(id)?;
    let receipt = receipt(proof)?;
    inbox
        .acknowledge(receipt.as_ref(), customer, destination)
        .map_err(|source| Error(Reason::Operation(source)))
}

/// Borrow a funded output through its retained owner without exposing workflow capabilities.
pub fn bytes(id: u64) -> Result<impl AsRef<[u8]>> {
    match registry::get(id, Kind::Bytes).map_err(Reason::Registry)? {
        Owner::Bytes(bytes) => Ok(bytes),
        _ => Err(Error::INVALID_INPUT),
    }
}

/// Release one handle of the specified kind. An accepted call retains its own owners.
pub fn close(id: u64, kind: u8) -> Result<()> {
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
        _ => return Err(Error::INVALID_INPUT),
    };
    registry::close(id, kind).map_err(|source| Error(Reason::Registry(source)))
}

#[cfg(test)]
mod tests;
