//! C marshalling for native payment handles. The mobile payment owner holds all workflow capabilities.
use iroha_mobile_payment::*;
use libc::{c_int, c_ulong};
use zeroize::Zeroizing;

fn boundary(f: impl FnOnce() -> Result<()>) -> c_int {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(Ok(())) => 0,
        Ok(Err(original)) => code(&original),
        Err(_) => INTERNAL,
    }
}
unsafe fn input(ptr: *const u8, len: c_ulong, maximum: usize) -> Result<Zeroizing<Vec<u8>>> {
    let len = usize::try_from(len).map_err(|_| Error::INVALID_INPUT)?;
    if len > maximum || (len != 0 && ptr.is_null()) {
        return Err(Error::INVALID_INPUT);
    }
    let mut bytes = Zeroizing::new(Vec::new());
    bytes
        .try_reserve_exact(len)
        .map_err(Error::input_allocation)?;
    if len != 0 {
        // SAFETY: The C caller guarantees immutable readable input for this call;
        // length/null checks precede the sole copy and no borrowed pointer escapes.
        bytes.extend_from_slice(unsafe { std::slice::from_raw_parts(ptr, len) });
    }
    Ok(bytes)
}
unsafe fn handle_out(out: *mut u64, f: impl FnOnce() -> Result<u64>) -> Result<()> {
    if out.is_null() {
        return Err(Error::INVALID_INPUT);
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
            return Err(Error::INVALID_INPUT);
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
            return Err(Error::INVALID_INPUT);
        }
        *required = 0;
        let owned = bytes(id)?;
        let original = owned.as_ref();
        *required = c_ulong::try_from(original.len()).map_err(|_| Error::INVALID_INPUT)?;
        let capacity = usize::try_from(capacity).map_err(|_| Error::INVALID_INPUT)?;
        if capacity < original.len() {
            return Err(Error::OUTPUT_CAPACITY);
        }
        if !original.is_empty() {
            if destination.is_null() {
                return Err(Error::INVALID_INPUT);
            }
            std::ptr::copy_nonoverlapping(original.as_ptr(), destination, original.len());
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
