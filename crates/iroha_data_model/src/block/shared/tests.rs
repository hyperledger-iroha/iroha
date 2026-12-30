//! Original graph, source-preserving refusal and final physical-control custody.

use super::*;
use crate::block::output_test_support as fixture;

#[test]
fn shared_block_moves_original_graph_and_retains_credit_through_final_clone() {
    let block = fixture::proposal(2);
    let original = block.external_entrypoints_slice().as_ptr();
    let wire = block.encode_wire().unwrap();
    let bytes = SharedSignedBlock::allocation_layout().size();
    let budget = AllocationBudget::new(bytes);
    let foreign = AllocationBudget::new(bytes);
    let shared = SharedSignedBlock::try_new(block, &budget).unwrap();
    assert_eq!(shared.external_entrypoints_slice().as_ptr(), original);
    assert_eq!(shared.encode_wire().unwrap(), wire);
    assert!(shared.belongs_to(&budget));
    assert!(!shared.belongs_to(&foreign));
    let final_owner = shared.clone();
    assert!(SharedSignedBlock::ptr_eq(&shared, &final_owner));
    assert_eq!(shared, final_owner);
    drop(shared);
    assert_eq!(budget.reserved_bytes(), bytes);
    assert!(matches!(
        budget.try_reserve_bytes(1),
        Err(AllocationRefusal::Capacity { .. })
    ));
    assert_eq!(final_owner.external_entrypoints_slice().as_ptr(), original);
    drop(final_owner);
    assert_eq!(budget.reserved_bytes(), 0);
}

#[test]
fn shared_block_refusal_returns_same_graph_and_prepaid_shortage_preserves_parent() {
    let block = fixture::proposal(1);
    let original = block.external_entrypoints_slice().as_ptr();
    let bytes = SharedSignedBlock::allocation_layout().size();
    let budget = AllocationBudget::new(bytes);
    let held = budget.try_reserve_bytes(bytes).unwrap();
    let (block, error) = SharedSignedBlock::try_new(block, &budget).unwrap_err();
    assert!(matches!(
        error,
        SharedBlockAdmissionError::Admission(AllocationRefusal::Capacity { .. })
    ));
    assert_eq!(block.external_entrypoints_slice().as_ptr(), original);
    drop(held);
    let mut parent = budget.try_reserve_bytes(bytes - 1).unwrap();
    let (block, error) = SharedSignedBlock::from_reservation(block, &mut parent).unwrap_err();
    assert!(matches!(
        error,
        SharedBlockAdmissionError::Allocation(PrepaidSharedError::Reservation(_))
    ));
    assert_eq!(parent.remaining_bytes(), bytes - 1);
    assert_eq!(block.external_entrypoints_slice().as_ptr(), original);
    drop(parent);
    let mut parent = budget.try_reserve_bytes(bytes).unwrap();
    let shared = SharedSignedBlock::from_reservation(block, &mut parent).unwrap();
    assert_eq!(parent.remaining_bytes(), 0);
    assert_eq!(shared.external_entrypoints_slice().as_ptr(), original);
    drop(shared);
    assert_eq!(budget.reserved_bytes(), 0);
}

#[test]
fn prepaid_shared_block_shell_can_be_cancelled_or_initialized_without_new_admission() {
    let bytes = SharedSignedBlock::allocation_layout().size();
    let budget = AllocationBudget::new(bytes);
    let shell = SharedSignedBlock::reserve(&budget).unwrap();
    assert_eq!(budget.reserved_bytes(), bytes);
    drop(shell);
    assert_eq!(budget.reserved_bytes(), 0);
    let block = fixture::proposal(1);
    let original = block.external_entrypoints_slice().as_ptr();
    let shell = SharedSignedBlock::reserve(&budget).unwrap();
    budget.set_limit_bytes(0);
    let shared = shell.initialize(block);
    assert_eq!(shared.external_entrypoints_slice().as_ptr(), original);
    assert!(shared.belongs_to(&budget));
    assert_eq!(budget.reserved_bytes(), bytes);
    drop(shared);
    assert_eq!(budget.reserved_bytes(), 0);
}

use crate::block::{PreparedSignatureBlockError, PreparedSignedBlockSignaturesDecode};

#[test]
fn amx_shared_wire_keeps_exact_table_storage_until_last_reader() {
    for executed in [false, true] {
        let mut block = fixture::proposal(2);
        let mut expected = vec![std::mem::size_of_val(block.external_entrypoints_slice())];
        if executed {
            fixture::install_network(&mut block, vec![Ok(Vec::new()), Ok(Vec::new())]).unwrap();
            expected.extend([
                std::mem::size_of_val(block.execution_outputs()),
                iroha_crypto::MerkleTree::<crate::block::execution_output::ExecutionOutputV1>::application_node_allocation_bytes(block.execution_outputs().len()).unwrap(),
                0,
            ]);
        }
        let wire = block.encode_wire().unwrap();
        let budget = AllocationBudget::new(usize::MAX);
        let mut input = ChargedBuffer::new(wire.len(), &budget).unwrap();
        input.append(&wire).unwrap();
        let mut decoder = PreparedSignedBlockSignaturesDecode::new(&budget).unwrap();
        let foreign = AllocationBudget::new(usize::MAX);
        assert!(matches!(
            decoder.decode_shared_wire(&input, SharedSignedBlock::reserve(&foreign).unwrap()),
            Err(PreparedSignatureBlockError::Source)
        ));
        assert_eq!(foreign.reserved_bytes(), 0);
        let before = budget.reserved_bytes();
        let shell = SharedSignedBlock::reserve(&budget).unwrap();
        budget.set_limit_bytes(budget.reserved_bytes() + 4 * size_of::<AllocationCharge>() - 1);
        assert!(matches!(
            decoder.decode_shared_wire(&input, shell),
            Err(PreparedSignatureBlockError::Storage(_))
        ));
        assert_eq!(budget.reserved_bytes(), before);
        // Even a refusal before the first field binds this continuation to its
        // original bytes. A second storage refusal must not mask substitution.
        input.as_mut_slice()[0] ^= 1;
        assert!(matches!(
            decoder.decode_shared_wire(&input, SharedSignedBlock::reserve(&budget).unwrap()),
            Err(PreparedSignatureBlockError::SourceChanged)
        ));
        input.as_mut_slice()[0] ^= 1;
        budget.set_limit_bytes(usize::MAX);
        let shared = decoder
            .decode_shared_wire(&input, SharedSignedBlock::reserve(&budget).unwrap())
            .unwrap();
        assert_eq!(input.as_slice(), wire);
        assert_eq!(shared.encode_wire().unwrap(), wire);
        assert_eq!(*shared, block);
        assert!(shared.belongs_to(&budget));
        let charges = shared.0.tables.as_ref().unwrap().as_slice();
        assert_eq!(
            charges
                .iter()
                .map(|c| c.layout().size())
                .collect::<Vec<_>>(),
            expected
        );
        drop(input);
        drop(decoder);
        let retained = budget.reserved_bytes();
        assert!(
            retained
                >= SharedSignedBlock::allocation_layout().size()
                    + expected.iter().sum::<usize>()
                    + 4 * size_of::<AllocationCharge>()
        );
        let reader = shared.clone();
        drop(shared);
        assert_eq!(budget.reserved_bytes(), retained);
        assert_eq!(reader.encode_wire().unwrap(), wire);
        drop(reader);
        assert_eq!(budget.reserved_bytes(), 0);
    }
}

#[test]
fn amx_shared_wire_partial_refusal_preserves_original_source_and_retry() {
    let mut block = fixture::proposal(8);
    fixture::install_network(&mut block, vec![Ok(Vec::new()); 8]).unwrap();
    let wire = block.encode_wire().unwrap();
    let mut limit = usize::MAX;
    for measure in [true, false] {
        let budget = AllocationBudget::new(limit);
        let mut input = ChargedBuffer::new(wire.len(), &budget).unwrap();
        input.append(&wire).unwrap();
        let mut decoder = PreparedSignedBlockSignaturesDecode::new(&budget).unwrap();
        let result =
            decoder.decode_shared_wire(&input, SharedSignedBlock::reserve(&budget).unwrap());
        if measure {
            drop(result.unwrap());
            limit = budget.peak_reserved_bytes() - 1;
        } else {
            assert!(matches!(
                result,
                Err(PreparedSignatureBlockError::Storage(_))
            ));
            assert_eq!(input.as_slice(), wire);
            budget.set_limit_bytes(usize::MAX);
            input.as_mut_slice()[0] ^= 1;
            assert!(matches!(
                decoder.decode_shared_wire(&input, SharedSignedBlock::reserve(&budget).unwrap()),
                Err(PreparedSignatureBlockError::SourceChanged)
            ));
            input.as_mut_slice()[0] ^= 1;
            let shared = decoder
                .decode_shared_wire(&input, SharedSignedBlock::reserve(&budget).unwrap())
                .unwrap();
            assert_eq!(shared.encode_wire().unwrap(), wire);
        }
        drop(decoder);
        drop(input);
        assert_eq!(budget.reserved_bytes(), 0);
    }
}
