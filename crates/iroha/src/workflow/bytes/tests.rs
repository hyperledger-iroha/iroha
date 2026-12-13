//! Exact shared-byte custody, refusal and original-wire controls.

use super::*;
use crate::workflow::contract::MAX_WORKFLOW_TRANSACTION_BYTES_V1;

#[test]
fn copies_and_cross_thread_clones_keep_exact_credit_until_final_owner() {
    for source in [Vec::new(), vec![17_u8; 8193]] {
        let exact = WorkflowBytes::allocation_bytes(source.len()).unwrap();
        let pool = AllocationBudget::new(exact);
        let first = WorkflowBytes::copy_from(&source, source.len(), &pool).unwrap();
        assert_eq!(pool.reserved_bytes(), exact);
        assert_eq!(first.as_slice(), source);
        let clone = first.clone();
        assert!(WorkflowBytes::ptr_eq(&first, &clone));
        assert!(clone.belongs_to(&pool));
        std::thread::scope(|scope| {
            let final_owner = scope
                .spawn(move || {
                    assert_eq!(clone.as_slice(), source);
                    clone
                })
                .join()
                .unwrap();
            drop(first);
            assert_eq!(pool.reserved_bytes(), exact);
            drop(final_owner);
        });
        assert_eq!(pool.reserved_bytes(), 0);
    }
}

#[test]
fn exact_maximum_shared_original_pool_refuses_one_byte_short_and_competing_call() {
    let maximum = MAX_WORKFLOW_TRANSACTION_BYTES_V1;
    let source = vec![29_u8; maximum];
    let exact = WorkflowBytes::allocation_bytes(maximum).unwrap();
    let short = AllocationBudget::new(exact - 1);
    assert!(matches!(
        WorkflowBytes::copy_from(&source, maximum, &short),
        Err(WorkflowBytesError::Admission(_))
    ));
    assert_eq!(short.reserved_bytes(), 0);
    let pool = AllocationBudget::new(exact);
    let original = WorkflowBytes::copy_from(&source, maximum, &pool).unwrap();
    assert!(WorkflowBytes::copy_from(&source, maximum, &pool).is_err());
    assert_eq!(pool.reserved_bytes(), exact);
    let queued_dispatch = original.clone();
    drop(original);
    assert!(WorkflowBytes::copy_from(&source, maximum, &pool).is_err());
    assert_eq!(queued_dispatch.as_slice(), source);
    drop(queued_dispatch);
    assert_eq!(pool.reserved_bytes(), 0);
    let retry = WorkflowBytes::copy_from(&source, maximum, &pool).unwrap();
    assert_eq!(retry.len(), maximum);
    assert_eq!(pool.peak_reserved_bytes(), exact);
}

#[test]
fn moving_original_charged_output_keeps_same_backing_and_refuses_foreign_pool() {
    let size = 4096;
    let exact = WorkflowBytes::allocation_bytes(size).unwrap();
    let original = AllocationBudget::new(exact);
    let foreign = AllocationBudget::new(exact);
    let mut body = ChargedBuffer::new(size, &original).unwrap();
    body.append(&[13_u8; 4096]).unwrap();
    let pointer = body.as_slice().as_ptr();
    let bytes = WorkflowBytes::from_buffer(body, size, &original).unwrap();
    assert_eq!(bytes.as_slice().as_ptr(), pointer);
    assert_eq!(original.reserved_bytes(), exact);
    assert!(!bytes.belongs_to(&foreign));
    drop(bytes);
    assert_eq!(original.reserved_bytes(), 0);
    let mut body = ChargedBuffer::new(size, &original).unwrap();
    body.append(&[13_u8; 4096]).unwrap();
    assert!(matches!(
        WorkflowBytes::from_buffer(body, size, &foreign),
        Err(WorkflowBytesError::ForeignPool)
    ));
    assert_eq!(original.reserved_bytes(), 0);
    assert_eq!(foreign.reserved_bytes(), 0);
}

#[test]
fn canonical_encoding_preserves_original_byte_field_and_frame_identity() {
    let input = vec![3_u8; 257];
    let ordinary = norito::encode_canonical(&input).unwrap();
    let graph_bytes = WorkflowBytes::allocation_bytes(input.len()).unwrap();
    let wire_bytes = WorkflowBytes::allocation_bytes(ordinary.len()).unwrap();
    let pool = AllocationBudget::new(graph_bytes + wire_bytes);
    let retained = WorkflowBytes::copy_from(&input, input.len(), &pool).unwrap();
    let output = WorkflowBytes::encode(&input, ordinary.len(), &pool).unwrap();
    assert_eq!(output.as_slice(), ordinary);
    assert_eq!(pool.reserved_bytes(), graph_bytes + wire_bytes);
    drop(retained);
    assert_eq!(pool.reserved_bytes(), wire_bytes);
    assert_eq!(output.as_slice(), ordinary);
    drop(output);
    assert_eq!(pool.reserved_bytes(), 0);
}
