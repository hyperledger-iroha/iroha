//! Raw C ownership/bounds controls; these do not establish real-network settlement readiness.
use super::*;
use iroha_allocation::AllocationBudget;

#[test]
fn c_output_handles_reset_before_invalid_input_and_wrong_handle_types_refuse() {
    let mut out = 42;
    // The oversized extent is rejected before reading the deliberately tiny source.
    let invalid = [0_u8];
    assert_eq!(
        unsafe { connect_norito_native_payment_inbox_open_v1(invalid.as_ptr(), 8193, &mut out) },
        INVALID
    );
    assert_eq!(out, 0);
    out = 42;
    assert_eq!(
        unsafe { connect_norito_native_payment_inbox_open_v1(std::ptr::null(), 1, &mut out) },
        INVALID
    );
    assert_eq!(out, 0);
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("inbox");
    let config = norito::json::to_vec(&norito::json!({
        "path": (path.to_str().unwrap()), "allocation_budget_bytes": 4096, "account_chain_discriminant": 753,
    })).unwrap();
    assert_eq!(
        unsafe {
            connect_norito_native_payment_inbox_open_v1(
                config.as_ptr(),
                config.len() as c_ulong,
                &mut out,
            )
        },
        0
    );
    let inbox = out;
    assert!(inbox > 0);
    out = 42;
    assert_eq!(
        unsafe { connect_norito_native_payment_outcome_receipt_v1(inbox, &mut out) },
        CLOSED
    );
    assert_eq!(out, 0);
    assert_eq!(
        connect_norito_native_payment_receipt_close_v1(inbox),
        CLOSED
    );
    assert_eq!(connect_norito_native_payment_inbox_close_v1(inbox), 0);
    assert_eq!(connect_norito_native_payment_inbox_close_v1(inbox), CLOSED);
}

#[test]
fn output_copy_keeps_original_pool_and_short_buffers_never_partially_write() {
    let pool = AllocationBudget::new(4096);
    let original = WorkflowBytes::copy_from(&[1, 2, 3], 3, &pool).unwrap();
    let charge = pool.reserved_bytes();
    let handle = insert(Owner::Bytes(original)).unwrap();
    let mut destination = [9; 3];
    let mut required = 99;
    assert_eq!(
        unsafe {
            connect_norito_native_payment_bytes_read_v1(
                handle,
                std::ptr::null_mut(),
                0,
                &mut required,
            )
        },
        RESOURCE
    );
    assert_eq!(required, 3);
    assert_eq!(
        unsafe {
            connect_norito_native_payment_bytes_read_v1(
                handle,
                destination.as_mut_ptr(),
                2,
                &mut required,
            )
        },
        RESOURCE
    );
    assert_eq!(destination, [9; 3]);
    assert_eq!(pool.reserved_bytes(), charge);
    assert_eq!(
        unsafe {
            connect_norito_native_payment_bytes_read_v1(
                handle,
                destination.as_mut_ptr(),
                3,
                &mut required,
            )
        },
        0
    );
    assert_eq!(destination, [1, 2, 3]);
    assert_eq!(connect_norito_native_payment_bytes_close_v1(handle), 0);
    assert_eq!(pool.reserved_bytes(), 0);
    required = 99;
    assert_eq!(
        unsafe {
            connect_norito_native_payment_bytes_read_v1(
                handle,
                destination.as_mut_ptr(),
                3,
                &mut required,
            )
        },
        CLOSED
    );
    assert_eq!(required, 0);
}

#[test]
fn zero_and_wrong_owner_never_start_or_cancel_a_paid_call() {
    for start in [
        connect_norito_native_payment_start_submit_v1,
        connect_norito_native_payment_start_resume_v1,
        connect_norito_native_payment_start_recover_v1,
    ] {
        let mut output = 99;
        let options = b"{}";
        assert_eq!(
            unsafe { start(0, options.as_ptr(), options.len() as c_ulong, &mut output) },
            CLOSED
        );
        assert_eq!(output, 0);
    }
    assert_eq!(connect_norito_native_payment_call_cancel_v1(0), CLOSED);
    let mut output = 99;
    assert_eq!(
        unsafe { connect_norito_native_payment_call_wait_v1(0, &mut output) },
        CLOSED
    );
    assert_eq!(output, 0);
}

#[test]
fn constructor_original_decode_refusal_stays_local_through_terminal_status() {
    let frame = norito::encode_canonical(&vec![1_u8; 32]).unwrap();
    let limits = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX);
    let attempt = norito::with_decode_limits_scope(limits, || {
        norito::core::classify_decode_attempt(|| norito::decode_canonical::<Vec<u8>>(&frame))
    })
    .unwrap_err();
    let captured = attempt.local_refusal().unwrap();
    let error = Error::Context(context::ContextError::Finality(Box::new(attempt.into())));
    assert_eq!(code(&error), RESOURCE);
    let Error::Context(context::ContextError::Finality(source)) = error else {
        panic!("source erased")
    };
    let iroha_data_model::sumeragi_finality::FinalityReadError::DecodeResource(retained) = *source
    else {
        panic!("source reclassified")
    };
    assert_eq!(retained.local_refusal(), Some(captured));
    let malformed = context::bounded_json::<norito::json::Value>(b"{").unwrap_err();
    assert_eq!(context_code(&malformed), INVALID);
    let invalid_pins = context::original_pins(b"{").unwrap_err();
    assert!(matches!(invalid_pins, context::ContextError::Json(_)));
    assert_eq!(context_code(&invalid_pins), INVALID);
    assert_eq!(
        context_code(&context::ContextError::Json(
            norito::json::Error::DecodeResourceLimit
        )),
        RESOURCE
    );
}

#[test]
fn linked_return_c_exports_reset_outputs_and_refuse_forged_owners() {
    let projections: [unsafe extern "C" fn(u64, *mut u64) -> c_int; 5] = [
        connect_norito_native_payment_operation_return_terms_v1,
        connect_norito_native_payment_outcome_linked_return_v1,
        connect_norito_native_payment_linked_return_original_v1,
        connect_norito_native_payment_linked_return_reverse_v1,
        connect_norito_native_payment_linked_return_link_v1,
    ];
    for project in projections {
        let mut out = 42;
        assert_eq!(unsafe { project(0, &mut out) }, CLOSED);
        assert_eq!(out, 0);
    }
    let expiry = b"100";
    let fee = b"{}";
    let constructors: [unsafe extern "C" fn(
        u64,
        u64,
        *const u8,
        c_ulong,
        *const u8,
        c_ulong,
        *mut u64,
    ) -> c_int; 2] = [
        connect_norito_native_payment_full_return_create_v1,
        connect_norito_native_payment_full_return_verify_v1,
    ];
    for construct in constructors {
        let mut out = 42;
        assert_eq!(
            unsafe { construct(0, 0, expiry.as_ptr(), 3, fee.as_ptr(), 2, &mut out) },
            CLOSED
        );
        assert_eq!(out, 0);
        out = 42;
        assert_eq!(
            unsafe { construct(0, 0, expiry.as_ptr(), 21, fee.as_ptr(), 2, &mut out) },
            INVALID
        );
        assert_eq!(out, 0);
    }
    assert_eq!(
        connect_norito_native_payment_linked_return_close_v1(0),
        CLOSED
    );
}
