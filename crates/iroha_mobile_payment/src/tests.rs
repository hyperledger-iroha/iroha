//! Original owner failure projections.
use super::*;

#[test]
fn constructor_original_decode_refusal_stays_local_through_terminal_status() {
    let frame = norito::encode_canonical(&vec![1_u8; 32]).unwrap();
    let limits = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX);
    let attempt = norito::with_decode_limits_scope(limits, || {
        norito::core::classify_decode_attempt(|| norito::decode_canonical::<Vec<u8>>(&frame))
    })
    .unwrap_err();
    let captured = attempt.local_refusal().unwrap();
    let error = Error(Reason::Context(context::ContextError::Finality(Box::new(
        attempt.into(),
    ))));
    assert_eq!(code(&error), RESOURCE);
    let Error(Reason::Context(context::ContextError::Finality(source))) = error else {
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
fn projection_handles_retain_their_allocation_and_cannot_authorize_a_call() {
    let pool = iroha_allocation::AllocationBudget::new(4096);
    assert!(retain_output(&[1, 2, 3], 2, &pool).is_err());
    assert_eq!(pool.reserved_bytes(), 0);
    let id = retain_output(&[1, 2, 3], 3, &pool).unwrap();
    let retained = bytes(id).unwrap();
    assert_eq!(code(&call_wait(id).unwrap_err()), CLOSED);
    close(id, 7).unwrap();
    assert_eq!(retained.as_ref(), &[1, 2, 3]);
    assert!(pool.reserved_bytes() >= 3);
    assert!(bytes(id).is_err());
    drop(retained);
    assert_eq!(pool.reserved_bytes(), 0);
}

#[test]
fn adapter_refusals_preserve_capacity_and_invalid_input_status() {
    let refused = Vec::<u8>::new().try_reserve_exact(usize::MAX).unwrap_err();
    assert_eq!(code(&Error::input_allocation(refused)), RESOURCE);
    assert_eq!(code(&Error::OUTPUT_CAPACITY), RESOURCE);
    assert_eq!(code(&Error::INVALID_INPUT), INVALID);
}
