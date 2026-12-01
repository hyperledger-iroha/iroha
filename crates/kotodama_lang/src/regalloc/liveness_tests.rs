//! Register liveness across control-flow edges and argument-register clobbers.

use super::*;

/// Follow outgoing edges until a use reads the incoming value or a definition kills it.
fn reaches_use(
    start: usize,
    value: Temp,
    successors: &[&[usize]],
    uses: &[HashSet<Temp>],
    defs: &[HashSet<Temp>],
) -> bool {
    let mut pending = vec![start];
    let mut visited = vec![false; successors.len()];
    while let Some(block) = pending.pop() {
        if visited[block] {
            continue;
        }
        visited[block] = true;
        if uses[block].contains(&value) {
            return true;
        }
        if !defs[block].contains(&value) {
            pending.extend_from_slice(successors[block]);
        }
    }
    false
}

#[test]
fn live_in_matches_forward_use_before_definition_from_every_block() {
    // Block 0 enters the cycle 1/2/3 through either 1 or 2. Block 4 has duplicate
    // self edges, 5/6 form a disconnected path, and 7 is an isolated return.
    let successors: &[&[usize]] = &[&[1, 2], &[3, 4], &[3], &[1, 2], &[4, 4], &[6], &[], &[]];
    let mut predecessors = vec![Vec::new(); successors.len()];
    for (block, &targets) in successors.iter().enumerate() {
        for &target in targets {
            predecessors[target].push(block);
        }
    }
    let [sparse, shared, unused] = [usize::MAX - 1, 3, 0].map(Temp);
    for use_block in 0..successors.len() {
        for def_block in 0..successors.len() {
            let mut uses = vec![HashSet::new(); successors.len()];
            let mut defs = uses.clone();
            uses[use_block].insert(sparse);
            defs[def_block].insert(sparse);
            uses[3].insert(shared);
            uses[6].insert(shared);
            defs[1].insert(shared);
            defs[0].insert(unused);
            let expected: Vec<HashSet<_>> = (0..successors.len())
                .map(|start| {
                    [sparse, shared, unused]
                        .into_iter()
                        .filter(|&value| reaches_use(start, value, successors, &uses, &defs))
                        .collect()
                })
                .collect();
            assert_eq!(
                compute_live_in(uses, &defs, &predecessors),
                expected,
                "sparse value used in block {use_block} and defined in block {def_block}"
            );
        }
    }
    assert!(compute_live_in(vec![], &[], &[]).is_empty());
    let local = HashSet::from([sparse]);
    assert_eq!(
        compute_live_in(
            vec![local.clone()],
            &[HashSet::from([sparse, unused])],
            &[vec![0]]
        ),
        vec![local]
    );
}

#[test]
fn successors_preserve_branch_order_and_skip_only_missing_labels() {
    let [current, other, missing] = [700, 12, usize::MAX].map(Label);
    let indices = HashMap::from([(current, 1), (other, 0)]);
    let branch = |then_bb, else_bb| Terminator::Branch {
        cond: Temp(0),
        then_bb,
        else_bb,
    };
    for (terminator, expected) in [
        (branch(current, other), vec![1, 0]),
        (branch(current, current), vec![1, 1]),
        (branch(missing, other), vec![0]),
        (branch(other, missing), vec![0]),
        (branch(missing, missing), vec![]),
        (Terminator::Jump(current), vec![1]),
        (Terminator::Jump(missing), vec![]),
        (Terminator::Return(None), vec![]),
        (Terminator::Return2(Temp(0), Temp(1)), vec![]),
        (Terminator::ReturnN(vec![Temp(0)]), vec![]),
    ] {
        let block = BasicBlock {
            label: current,
            instrs: vec![],
            terminator,
        };
        assert_eq!(
            block_successors(&block, &indices).collect::<Vec<_>>(),
            expected
        );
    }
}

#[test]
fn clobber_scan_keeps_successor_values_and_releases_disconnected_staged_operands() {
    let live_after_call = Temp(17);
    let staged_only = Temp(23);
    let call = |args| Instr::Call {
        dest: None,
        callee: "callee".into(),
        args,
    };
    let function = Function {
        name: "clobber_blocks".into(),
        params: vec![],
        entry: Label(0),
        location: crate::ast::SourceLocation { line: 1, column: 1 },
        blocks: vec![
            BasicBlock {
                label: Label(0),
                instrs: vec![call(vec![])],
                terminator: Terminator::Jump(Label(1)),
            },
            BasicBlock {
                label: Label(1),
                instrs: vec![],
                terminator: Terminator::Return(Some(live_after_call)),
            },
            BasicBlock {
                label: Label(2),
                instrs: vec![call(vec![staged_only])],
                terminator: Terminator::Return(None),
            },
        ],
    };
    let (_, clobbers) = collect_allocation_inputs(&function);
    assert_eq!(clobbers.forbidden_homes, HashSet::from([live_after_call]));
}

#[test]
fn split_clusters_include_the_final_call_and_split_after_an_initial_call() {
    let value = Temp(0);
    let add = |dest| Instr::Binary {
        dest,
        op: crate::ast::BinaryOp::Add,
        left: value,
        right: value,
    };
    let call = || Instr::Call {
        dest: None,
        callee: "callee".into(),
        args: vec![value, value],
    };
    let function = Function {
        name: "adjacent_clobbers".into(),
        params: vec![],
        entry: Label(0),
        location: crate::ast::SourceLocation { line: 1, column: 1 },
        blocks: vec![BasicBlock {
            label: Label(0),
            instrs: vec![add(Temp(1)), call(), call(), add(Temp(2))],
            terminator: Terminator::Return(None),
        }],
    };
    let home = Allocation {
        regs: HashMap::new(),
        stack: HashMap::from([(value, 0)]),
        frame_size: 16,
    };
    let (_, clobbers) = collect_allocation_inputs(&function);
    assert_eq!(clobbers.positions, [1, 2]);
    let spans: Vec<_> = collect_split_candidates(&function, &home, &clobbers)
        .into_iter()
        .map(|candidate| (candidate.start, candidate.end, candidate.use_count))
        .collect();
    assert_eq!(spans, [(0, 1, 4), (2, 2, 2), (3, 3, 2)]);
}

#[test]
fn singleton_returns_and_self_loop_preserve_intervals_and_call_clobbers() {
    // At position zero the smaller result ID sorts before the first operand.
    let [argument, result, copy] = [91, 37, 3].map(Temp);
    let entry = Label(19);
    for (terminator, ends) in [
        (Terminator::Return(None), [0, 1, 1]),
        (Terminator::Return(Some(argument)), [2, 1, 1]),
        (Terminator::Return2(result, copy), [0, 2, 2]),
        (Terminator::ReturnN(vec![copy, argument, result]), [2, 2, 2]),
        // The next iteration reads the staged argument again.
        (Terminator::Jump(entry), [2, 1, 1]),
    ] {
        let function = Function {
            name: "singleton".into(),
            params: vec![],
            entry,
            location: crate::ast::SourceLocation { line: 1, column: 1 },
            blocks: vec![BasicBlock {
                label: entry,
                instrs: vec![
                    Instr::Call {
                        dest: Some(result),
                        callee: "callee".into(),
                        args: vec![argument],
                    },
                    Instr::Copy {
                        dest: copy,
                        src: result,
                    },
                ],
                terminator,
            }],
        };
        let (intervals, clobbers) = collect_allocation_inputs(&function);
        let spans: Vec<_> = intervals
            .iter()
            .map(|iv| (iv.temp, iv.start, iv.end))
            .collect();
        assert_eq!(
            spans,
            [
                (result, 0, ends[1]),
                (argument, 0, ends[0]),
                (copy, 1, ends[2])
            ]
        );
        let forbidden = if ends[0] == 2 {
            HashSet::from([argument])
        } else {
            HashSet::new()
        };
        assert_eq!(clobbers.forbidden_homes, forbidden);
        assert_eq!(clobbers.positions, [0]);
    }
}
