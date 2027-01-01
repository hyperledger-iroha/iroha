//! Borrowed-name lookup, bounded traversal and exact original-pool custody.

use super::*;
use crate::encoding::wide as enc;
use crate::error::{VmDeferral, VmTrap};
use crate::instruction::wide;
use iroha_allocation::AllocationRefusal;

fn descriptor(name: &str, entry_pc: u64) -> EmbeddedEntrypointDescriptor {
    EmbeddedEntrypointDescriptor {
        name: name.into(),
        kind: iroha_data_model::smart_contract::manifest::EntryPointKind::Kotoage,
        params: Vec::new(),
        argument_schema: None,
        return_type: None,
        return_schema: None,
        authorization:
            iroha_data_model::smart_contract::manifest::EntrypointAuthorizationV1::Anyone,
        read_keys: Vec::new(),
        write_keys: Vec::new(),
        access_hints_complete: None,
        access_hints_skipped: Vec::new(),
        triggers: Vec::new(),
        entry_pc,
    }
}

fn encoded(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|word| word.to_le_bytes()).collect()
}

fn instruction_graph(bytes: &[u8]) -> (ValidatedInstructions<'_>, PreparedControlFlow) {
    let instructions = ValidatedInstructions::new(bytes).unwrap();
    let graph =
        PreparedControlFlow::from_decoded(&instructions.iter().collect::<Vec<_>>(), None).unwrap();
    (instructions, graph)
}

#[test]
fn sorted_indexes_borrow_original_names_and_reset_private_reachability() {
    let bytes = encoded(&[
        enc::encode_branch(wide::control::BEQ, 2, 3, 2),
        enc::encode_offset24(wide::control::JMP, -1),
        enc::encode_scall(crate::syscalls::SYSCALL_GET_PRIVATE_INPUT),
        enc::encode_halt(),
    ]);
    let (instructions, graph) = instruction_graph(&bytes);
    let descriptors = [
        descriptor("zeta", 0),
        descriptor("alpha", 12),
        descriptor("middle", 4),
    ];
    let budget = AllocationBudget::new(4096);
    for budget in [None, Some(&budget)] {
        let index = Entrypoints::prepare(&descriptors, instructions, &graph, 40, budget).unwrap();
        assert_eq!(index.len(), 3);
        for (name, original, pc, private) in [
            ("alpha", 1, 52, false),
            ("middle", 2, 44, true),
            ("zeta", 0, 40, true),
        ] {
            let entry = index.get(&descriptors, name).unwrap();
            assert_eq!(entry.descriptor_index, original);
            assert_eq!(entry.absolute_pc, pc);
            assert_eq!(entry.requires_private_inputs, private);
        }
        assert!(index.get(&descriptors, "absent").is_none());
    }
    assert_eq!(budget.reserved_bytes(), 0);
}

#[test]
fn duplicate_successors_cycles_and_indirect_edges_do_not_grow_the_queue() {
    let bytes = encoded(&[
        enc::encode_branch(wide::control::BEQ, 2, 3, 1),
        enc::encode_offset24(wide::control::JMP, -1),
        enc::encode_rr(wide::control::JALR, 0, 1, 0),
        enc::encode_scall(crate::syscalls::SYSCALL_GET_PRIVATE_INPUT),
        enc::encode_halt(),
    ]);
    let (instructions, graph) = instruction_graph(&bytes);
    let descriptors = [
        descriptor("cycle", 0),
        descriptor("indirect", 8),
        descriptor("private", 12),
    ];
    let bytes = std::mem::size_of::<EntrypointIndex>() * descriptors.len();
    let scratch = std::mem::size_of::<Visit>() * instructions.len();
    let budget = AllocationBudget::new(bytes + scratch);
    let index = Entrypoints::prepare(&descriptors, instructions, &graph, 0, Some(&budget)).unwrap();
    assert!(
        !index
            .get(&descriptors, "cycle")
            .unwrap()
            .requires_private_inputs
    );
    assert!(
        !index
            .get(&descriptors, "indirect")
            .unwrap()
            .requires_private_inputs
    );
    assert!(
        index
            .get(&descriptors, "private")
            .unwrap()
            .requires_private_inputs
    );
    assert_eq!(budget.peak_reserved_bytes(), bytes + scratch);
    assert_eq!(
        budget.reserved_bytes(),
        bytes,
        "traversal scratch must be gone before publication"
    );
    drop(index);
    assert_eq!(budget.reserved_bytes(), 0);
}

#[test]
fn original_pool_refusals_refund_index_and_retry_the_same_descriptors() {
    let bytes = encoded(&[enc::encode_halt()]);
    let (instructions, graph) = instruction_graph(&bytes);
    let descriptors = [descriptor("run", 0)];
    let bytes = std::mem::size_of::<EntrypointIndex>();
    let scratch = std::mem::size_of::<Visit>();
    let budget = AllocationBudget::new(0);
    assert!(matches!(
        Entrypoints::prepare(&descriptors, instructions, &graph, 0, Some(&budget),),
        Err(VMError::Deferred(VmDeferral::AllocationDeferred(
            AllocationRefusal::ExceedsLimit { .. }
        )))
    ));
    assert_eq!(budget.peak_reserved_bytes(), 0);
    budget.set_limit_bytes(bytes + scratch - 1);
    assert!(
        matches!(Entrypoints::prepare(&descriptors, instructions, &graph, 0, Some(&budget)), Err(VMError::Deferred(VmDeferral::AllocationDeferred(AllocationRefusal::Capacity { requested_bytes, .. }))) if requested_bytes == scratch)
    );
    assert_eq!(budget.peak_reserved_bytes(), bytes);
    assert_eq!(budget.reserved_bytes(), 0);
    budget.set_limit_bytes(bytes + scratch);
    let occupied = budget.try_reserve_bytes(bytes + scratch).unwrap();
    assert!(matches!(
        Entrypoints::prepare(&descriptors, instructions, &graph, 0, Some(&budget),),
        Err(VMError::Deferred(VmDeferral::AllocationDeferred(
            AllocationRefusal::Capacity { .. }
        )))
    ));
    drop(occupied);
    let index = Entrypoints::prepare(&descriptors, instructions, &graph, 0, Some(&budget)).unwrap();
    assert_eq!(budget.reserved_bytes(), bytes);
    budget.set_limit_bytes(0);
    assert_eq!(budget.reserved_bytes(), bytes);
    drop(index);
    assert_eq!(budget.reserved_bytes(), 0);
}

#[test]
fn malformed_indexes_refund_both_allocations_and_empty_index_needs_no_credit() {
    let bytes = encoded(&[enc::encode_halt()]);
    let (instructions, graph) = instruction_graph(&bytes);
    let budget = AllocationBudget::new(4096);
    for (descriptors, base) in [
        (vec![descriptor("same", 0), descriptor("same", 0)], 0),
        (vec![descriptor("bad", 2)], 0),
        (vec![descriptor("overflow", 4)], u64::MAX),
    ] {
        assert!(matches!(
            Entrypoints::prepare(&descriptors, instructions, &graph, base, Some(&budget),),
            Err(VMError::Trap(VmTrap::DecodeError))
        ));
        assert_eq!(budget.reserved_bytes(), 0);
    }
    let zero = AllocationBudget::new(0);
    let index = Entrypoints::prepare(&[], instructions, &graph, 0, Some(&zero)).unwrap();
    assert_eq!(index.len(), 0);
    assert_eq!(zero.peak_reserved_bytes(), 0);
}

/// The forward walk that one entrypoint defines.
fn walk_reaches_private_input(
    instructions: ValidatedInstructions<'_>,
    graph: &PreparedControlFlow,
    entry_pc: u64,
) -> bool {
    let mut seen = std::collections::BTreeSet::new();
    let mut pending = vec![entry_pc];
    while let Some(pc) = pending.pop() {
        if !seen.insert(pc) {
            continue;
        }
        let op = instructions
            .get(instructions.index_of(pc).unwrap())
            .unwrap();
        if wide::decoded_syscall_number(op.inst) == Some(crate::syscalls::SYSCALL_GET_PRIVATE_INPUT)
        {
            return true;
        }
        pending.extend(graph.node(pc).unwrap().successors());
    }
    false
}

#[test]
fn one_backward_pass_agrees_with_a_walk_on_random_programs() {
    // xorshift64, so a failure names a reproducible program.
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut draw = |bound: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        usize::try_from(state % bound as u64).unwrap()
    };
    let mut seen = [0_usize; 2];
    for _ in 0..20_000 {
        let length = 2 + draw(11);
        let mut words: Vec<u32> = (0..length - 1)
            .map(|index| {
                let offset = i32::try_from(draw(length)).unwrap() - i32::try_from(index).unwrap();
                match draw(12) {
                    0..=2 => {
                        enc::encode_branch(wide::control::BEQ, 1, 2, i16::try_from(offset).unwrap())
                    }
                    3 => enc::encode_jump(wide::control::JAL, 0, offset),
                    4 => enc::encode_jump(wide::control::JAL, 1, offset),
                    5 => enc::encode_offset24(wide::control::JALS, offset),
                    6 => enc::encode_offset24(wide::control::JMP, offset),
                    7 => enc::encode_halt(),
                    8 => enc::encode_ri(wide::control::JALR, 0, 1, 0),
                    9 => enc::encode_scall(crate::syscalls::SYSCALL_GET_PRIVATE_INPUT),
                    _ => enc::encode_ri(wide::arithmetic::ADDI, 2, 2, 1),
                }
            })
            .collect();
        words.push(enc::encode_halt());
        let bytes = encoded(&words);
        let (instructions, graph) = instruction_graph(&bytes);
        let descriptors: Vec<_> = (0..length)
            .map(|index| descriptor(&format!("entry_{index:02}"), index as u64 * 4))
            .collect();
        let index = Entrypoints::prepare(&descriptors, instructions, &graph, 0, None).unwrap();
        for descriptor in &descriptors {
            let expected = walk_reaches_private_input(instructions, &graph, descriptor.entry_pc);
            let entry = index.get(&descriptors, &descriptor.name).unwrap();
            assert_eq!(
                entry.requires_private_inputs, expected,
                "{} of {words:08x?}",
                descriptor.name
            );
            seen[usize::from(expected)] += 1;
        }
    }
    assert!(seen.iter().all(|count| *count > 10_000), "{seen:?}");
}

#[test]
fn entrypoints_sharing_one_large_helper_do_not_each_walk_it() {
    const ENTRYPOINTS: usize = 8_192;
    const HELPER: usize = 200_000;
    // The private input at the end keeps every walk from stopping early.
    let mut words = Vec::with_capacity(ENTRYPOINTS * 2 + HELPER);
    for index in 0..ENTRYPOINTS {
        let offset = i32::try_from((ENTRYPOINTS - index) * 2).unwrap();
        words.push(enc::encode_offset24(wide::control::JALS, offset));
        words.push(enc::encode_halt());
    }
    words.extend(std::iter::repeat_n(
        enc::encode_ri(wide::arithmetic::ADDI, 2, 2, 1),
        HELPER - 2,
    ));
    words.push(enc::encode_scall(
        crate::syscalls::SYSCALL_GET_PRIVATE_INPUT,
    ));
    words.push(enc::encode_ri(wide::control::JALR, 0, 1, 0));
    let bytes = encoded(&words);
    let (instructions, graph) = instruction_graph(&bytes);
    let descriptors: Vec<_> = (0..ENTRYPOINTS)
        .map(|index| descriptor(&format!("entry_{index:04}"), index as u64 * 8))
        .collect();
    let started = std::time::Instant::now();
    let index = Entrypoints::prepare(&descriptors, instructions, &graph, 0, None).unwrap();
    // A walk per entrypoint visits 1.6 billion instructions.
    assert!(started.elapsed() < std::time::Duration::from_secs(10));
    assert!(
        index
            .0
            .values()
            .iter()
            .all(|entry| entry.requires_private_inputs)
    );
}

#[test]
fn overlapping_roots_distinguish_cycles_from_private_input_paths() {
    let bytes = encoded(&[
        enc::encode_branch(wide::control::BEQ, 2, 3, 2),
        enc::encode_offset24(wide::control::JMP, 1),
        enc::encode_offset24(wide::control::JMP, -1),
        enc::encode_branch(wide::control::BEQ, 2, 3, 2),
        enc::encode_offset24(wide::control::JMP, 1),
        enc::encode_scall(crate::syscalls::SYSCALL_GET_PRIVATE_INPUT),
        enc::encode_halt(),
    ]);
    let (instructions, graph) = instruction_graph(&bytes);
    let descriptors = [
        descriptor("cycle", 0),
        descriptor("inside_cycle", 4),
        // Both the direct branch and the path through PC 16 reach the syscall.
        descriptor("branch", 12),
        descriptor("fallthrough", 16),
        descriptor("unrelated", 24),
        descriptor("again", 12),
    ];
    let budget = AllocationBudget::new(4096);
    for pool in [None, Some(&budget)] {
        let index = Entrypoints::prepare(&descriptors, instructions, &graph, 0, pool).unwrap();
        for (descriptor, expected) in descriptors
            .iter()
            .zip([false, false, true, true, false, true])
        {
            assert_eq!(
                index
                    .get(&descriptors, &descriptor.name)
                    .unwrap()
                    .requires_private_inputs,
                expected,
                "{}",
                descriptor.name
            );
        }
    }
    assert_eq!(budget.reserved_bytes(), 0);
}
