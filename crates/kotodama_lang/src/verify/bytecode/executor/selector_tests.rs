//! Conservative stack and control-flow joins on the selector retry.

use super::super::tests::compiled;
use super::*;
use crate::{
    compiler::CompilerOptions, semantic::TypedItem, session::run_with_compiler_stack,
    verify::effectful_functions,
};

fn jump(target: usize) -> Op {
    Op::Jump {
        link: 0,
        target: Some(target),
    }
}

fn root_path(state: State, test: FormulaId) -> Path {
    let mut path = Path {
        state,
        present: BTreeMap::new(),
        registers: vec![Word::Unspecified; REGISTERS],
        regions: Vec::new(),
        frames: vec![Frame {
            callable: 0,
            top: 0,
            base: -WORD,
            words: BTreeMap::new(),
            arguments: None,
            results: Table {
                space: Space::Stack,
                start: 0,
                words: 1,
            },
            written: BTreeMap::new(),
            return_to: None,
        }],
        at: 0,
        pending_query: None,
        replay_at: usize::MAX,
        forks: Vec::new(),
    };
    path.registers[0] = Word::Const(0);
    path.set(1, Word::Bool(test));
    path.set(2, Word::Address(Space::Stack, -WORD));
    path
}

#[test]
fn short_circuit_requires_a_real_common_test() {
    let mut code = [
        Op::LiteralPointer { rd: 11, index: 0 },
        Op::Syscall(syscalls::SYSCALL_INT_EQ),
        Op::Branch {
            op: control::BEQ,
            lhs: 10,
            rhs: 0,
            target: Some(4),
        },
        Op::Jump {
            link: 0,
            target: Some(7),
        },
        Op::Immediate {
            op: arithmetic::ADDI,
            rd: 5,
            rs1: 0,
            imm: 0,
        },
        Op::Immediate {
            op: arithmetic::ADDI,
            rd: 6,
            rs1: 5,
            imm: 0,
        },
        Op::Branch {
            op: control::BNE,
            lhs: 6,
            rhs: 0,
            target: Some(8),
        },
        Op::Jump {
            link: 0,
            target: Some(6),
        },
        Op::Halt,
    ];
    assert!(boolean_selector(&code, 2));
    assert!(!boolean_selector(&code[..7], 2));
    code[7] = Op::Jump {
        link: 0,
        target: Some(8),
    };
    assert!(!boolean_selector(&code, 2));
}

#[test]
fn direct_c10_selectors_keep_the_same_join_and_both_successors() {
    let branch = |target| Op::Branch {
        op: control::BNE,
        lhs: 10,
        rhs: 0,
        target: Some(target),
    };
    let literal = |rd| Op::LiteralPointer { rd, index: 0 };
    let imm = |rd, rs1| Op::Immediate {
        op: arithmetic::ADDI,
        rd,
        rs1,
        imm: 0,
    };
    let mut code = [
        literal(11),
        Op::Syscall(syscalls::SYSCALL_INT_EQ),
        branch(6),
        imm(5, 0),
        imm(10, 5),
        branch(7),
        jump(5),
        Op::Halt,
    ];
    assert_eq!(forward_arms(&code, 2), Some((3, 6)));
    assert!(boolean_selector(&code, 2));
    assert!(row_guard_meeting(&code, 2, 5));
    assert!(!row_guard_meeting(&code, 2, 6));
    let mut paired = [
        branch(2),
        jump(5),
        imm(5, 0),
        imm(10, 5),
        branch(6),
        jump(4),
        Op::Halt,
    ];
    assert!(row_guard_meeting(&paired, 0, 4));
    assert!(!row_guard_meeting(&paired, 0, 3));
    paired[4] = Op::Halt;
    assert!(!row_guard_meeting(&paired, 0, 4));
    assert!(!row_guard_meeting(&paired, usize::MAX, 4));
    code[6] = jump(4);
    assert!(!boolean_selector(&code, 2));
    assert!(literal_selector(
        &[branch(3), literal(2), Op::Halt, literal(2), jump(2)],
        0
    ));
    assert!(!literal_selector(
        &[branch(3), literal(2), Op::Halt, literal(4), jump(2)],
        0
    ));
    assert_eq!(
        forward_arms(&[branch(2), jump(3), Op::Halt, Op::Halt], 0),
        Some((2, 3))
    );
    assert_eq!(forward_arms(&[branch(2), jump(3)], 0), None);
    assert_eq!(forward_arms(&[branch(0), Op::Halt], 0), None);
    assert_eq!(forward_arms(&code, usize::MAX), None);
}

#[test]
fn repeated_exit_keeps_the_guarded_path_on_either_edge() {
    run_with_compiler_stack(|| {
        let (program, bytes) = compiled(
            "seiyaku Scratch { view fn one() authorize(anyone) -> int { 1 } }",
            CompilerOptions::default(),
        );
        let TypedItem::Function(f) = &program.items[0];
        let mut image = Image::load(&bytes).expect("admitted");
        for taken in [false, true] {
            for op in [control::BNE, control::BEQ] {
                // The arm of the outer branch at 1 can either join at
                // 6 or leave through a shared backward target at 0.
                image.code = vec![
                    Op::Halt,
                    Op::Branch {
                        op: control::BEQ,
                        lhs: 1,
                        rhs: 0,
                        target: Some(6),
                    },
                    Op::Branch {
                        op,
                        lhs: 3,
                        rhs: 0,
                        target: Some(4),
                    },
                    jump(if taken { 6 } else { 0 }),
                    jump(if taken { 0 } else { 6 }),
                    Op::Halt,
                    Op::Halt,
                    jump(0),
                    jump(0),
                    jump(0),
                ];
                let mut machine = Machine::new(&program, effectful_functions(&program));
                machine.execute_exactly();
                let state = machine.exact_entry(f).expect("initial");
                machine.join_effects = true;
                machine.repeated_calls = true;
                let test = machine.arena.bool_var("outer");
                let leave = machine.arena.bool_var("leave");
                let yes = machine.arena.not(test);
                let mut path = root_path(state, test);
                path.at = 1;
                path.set(3, Word::Bool(leave));
                let mut exec = Executor::new(&mut machine, &image);
                let mut checks = Vec::new();
                let mut waiting = Vec::new();
                let joined = exec
                    .join_return(&path, yes, &mut 0, &mut checks, &mut waiting)
                    .expect("common continuation");
                assert_eq!(joined.at, 6);
                assert!(checks.is_empty());
                assert_eq!(waiting.len(), 1);
                let (mut other, _) = waiting.pop().unwrap();
                assert_eq!(other.at, 2);
                assert_eq!(other.forks.len(), 2);
                assert_eq!(other.forks[0], test);
                let next = match exec.step(&mut other, image.code[2]) {
                    Ok(Flow::Next) => 3,
                    Ok(Flow::Jump(pc)) => pc,
                    _ => panic!("the saved guard must resolve the branch"),
                };
                assert_eq!(next, if taken { 4 } else { 3 });
                other.at = next;
                assert!(matches!(
                    exec.step(&mut other, image.code[next]),
                    Ok(Flow::Jump(0))
                ));
            }
        }
    })
    .expect("compiler stack");
}

#[test]
fn repeated_dispatch_tests_the_selected_integer() {
    run_with_compiler_stack(|| {
        use super::super::image::Literal;
        use iroha_primitives::numeric_abi::IntValueV1;
        let (program, bytes) = compiled(
            "seiyaku Scratch { view fn one() authorize(anyone) -> int { 1 } }",
            CompilerOptions::default(),
        );
        let mut image = Image::load(&bytes).expect("admitted");
        image.literals = ["1", "2"]
            .map(|value| Literal::Pointer {
                kind: PointerType::Int,
                payload: IntValueV1::try_new(value.parse().expect("integer"))
                    .expect("fits")
                    .encode_frame()
                    .expect("canonical"),
            })
            .to_vec();
        let branch = |lhs, target| Op::Branch {
            op: control::BEQ,
            lhs,
            rhs: 0,
            target: Some(target),
        };
        image.code = vec![
            branch(1, 6),
            Op::LiteralPointer { rd: 10, index: 0 },
            Op::LiteralPointer { rd: 11, index: 1 },
            Op::Syscall(syscalls::SYSCALL_INT_EQ),
            branch(10, 5),
            Op::Halt,
            Op::LiteralPointer { rd: 10, index: 1 },
            jump(2),
        ];
        let TypedItem::Function(f) = &program.items[0];
        let mut machine = Machine::new(&program, effectful_functions(&program));
        machine.execute_exactly();
        let state = machine.exact_entry(f).expect("initial");
        machine.join_effects = true;
        machine.repeated_calls = true;
        let open = machine.arena.bool_var("open");
        let closed = machine.arena.not(open);
        let expected = machine.arena.ite(open, Poly::int(1), Poly::int(2));
        let test = machine.arena.eq(&expected, &Poly::int(2));
        let path = root_path(state, open);
        let mut exec = Executor::new(&mut machine, &image);
        exec.selectors = true;
        let mut joined = exec
            .join_store(&path, closed, &mut 0)
            .expect("literal join");
        assert_eq!(joined.at, 2);
        assert_eq!(
            joined.registers[10],
            Word::scalar(PointerType::Int, expected)
        );
        for pc in 2..4 {
            assert!(matches!(
                exec.step(&mut joined, image.code[pc]),
                Ok(Flow::Next)
            ));
            joined.at += 1;
        }
        assert_eq!(joined.registers[10], Word::Bool(test));
        assert!(joined.forks.is_empty());
    })
    .expect("compiler stack");
}

#[test]
fn nested_selector_meets_before_the_enclosing_guard() {
    run_with_compiler_stack(|| {
        let (program, bytes) = compiled(
            "seiyaku Scratch { view fn one() authorize(anyone) -> int { 1 } }",
            CompilerOptions::default(),
        );
        let mut image = Image::load(&bytes).expect("admitted");
        let branch = |lhs, target| Op::Branch {
            op: control::BEQ,
            lhs,
            rhs: 0,
            target: Some(target),
        };
        let literal = |imm| Op::Immediate {
            op: arithmetic::ADDI,
            rd: 6,
            rs1: 0,
            imm,
        };
        // At 1 both arms set r6. The outer edge 0 -> 8 bypasses
        // the selector and also resumes at 4. The guard at 5 must
        // observe the value chosen at the enclosing join.
        image.code = vec![
            branch(1, 8),
            branch(3, 6),
            literal(1),
            jump(4),
            Op::Immediate {
                op: arithmetic::ADDI,
                rd: 8,
                rs1: 6,
                imm: 0,
            },
            branch(8, 9),
            literal(0),
            jump(4),
            jump(4),
            Op::Halt,
        ];
        let TypedItem::Function(f) = &program.items[0];
        let mut machine = Machine::new(&program, effectful_functions(&program));
        machine.execute_exactly();
        let state = machine.exact_entry(f).expect("initial");
        machine.join_effects = true;
        machine.repeated_calls = true;
        let outer = machine.arena.bool_var("outer");
        let inner = machine.arena.bool_var("inner");
        let yes = machine.arena.not(outer);
        let select = machine.arena.not(inner);
        let mut path = root_path(state, outer);
        path.set(3, Word::Bool(inner));
        path.set(6, Word::Const(2));
        path.set(8, Word::Const(42));
        let mut exec = Executor::new(&mut machine, &image);
        exec.selectors = true;
        let mut local = path.clone();
        local.at = 1;
        assert_eq!(
            exec.join_store(&local, select, &mut 0).expect("guard").at,
            5
        );
        let bounded = exec
            .join_store_to(&local, select, &mut 0, Some(4))
            .expect("bounded join");
        assert_eq!(bounded.at, 4);
        assert_eq!(bounded.registers[8], Word::Const(42));
        let mut checks = Vec::new();
        let mut waiting = Vec::new();
        let merged = exec
            .join_return(&path, yes, &mut 0, &mut checks, &mut waiting)
            .expect("same outer continuation");
        assert_eq!(merged.at, 4);
        assert_eq!(merged.registers[8], Word::Const(42));
        assert!(checks.is_empty() && waiting.is_empty());
    })
    .expect("compiler stack");
}

#[test]
fn only_an_overwrite_makes_a_partial_spill_readable() {
    partial_spill(false);
    partial_spill(true);
}

fn partial_spill(direct: bool) {
    run_with_compiler_stack(move || {
        let (program, bytes) = compiled(
            "seiyaku Scratch { view fn one() authorize(anyone) -> int { 1 } }",
            CompilerOptions::default(),
        );
        let mut image = Image::load(&bytes).expect("admitted");
        // Branch at 0. The left side writes a temporary, the right
        // side jumps to 3 without initializing it. Both must meet at 3.
        image.code = vec![
            Op::Branch {
                op: control::BEQ,
                lhs: 1,
                rhs: 0,
                target: Some(2),
            },
            Op::Jump {
                link: 0,
                target: Some(4),
            },
            Op::Store {
                value: 3,
                base: 2,
                offset: 0,
            },
            Op::Halt,
            Op::Jump {
                link: 0,
                target: Some(3),
            },
        ];
        if direct {
            // The direct target skips a fallthrough copy and the spill.
            image.code[0] = Op::Branch {
                op: control::BNE,
                lhs: 1,
                rhs: 0,
                target: Some(4),
            };
            image.code[1] = Op::Immediate {
                op: arithmetic::ADDI,
                rd: 3,
                rs1: 3,
                imm: 0,
            };
        }
        let TypedItem::Function(f) = &program.items[0];
        let mut machine = Machine::new(&program, effectful_functions(&program));
        machine.execute_exactly();
        machine.join_exits = true;
        machine.source_retry = true;
        machine.guarded_returns = true;
        let state = machine.exact_entry(f).expect("initial");
        let test = machine.arena.bool_var("selector");
        let yes = machine.arena.not(test);
        let mut path = root_path(state, test);
        path.set(3, Word::Const(42));
        let mut exec = Executor::new(&mut machine, &image);
        let mut checks = Vec::new();
        let mut waiting = Vec::new();
        let mut steps = 0;
        assert!(
            exec.join_return(&path, yes, &mut steps, &mut checks, &mut waiting)
                .is_none()
        );
        exec.selectors = true;
        let mut merged = exec
            .join_return(&path, yes, &mut steps, &mut checks, &mut waiting)
            .expect("same local continuation");
        assert_eq!(merged.at, 3);
        assert!(waiting.is_empty() && checks.is_empty());
        assert_eq!(merged.forks, path.forks);
        assert!(matches!(
            exec.load(&merged, Space::Stack, -WORD),
            Err(Stop::Unsupported(_))
        ));
        assert!(matches!(
            exec.table_word(&merged, 1, Space::Stack, -WORD),
            Err(Stop::Unsupported(_))
        ));
        for (x, y) in [
            (Word::MaybeUnset, Word::Const(9)),
            (Word::Const(9), Word::MaybeUnset),
        ] {
            assert_eq!(exec.join_word(yes, test, x, &y), Word::MaybeUnset);
        }
        assert!(
            exec.store(&mut merged, Space::Stack, -WORD, Word::Const(7))
                .is_ok()
        );
        assert!(matches!(
            exec.load(&merged, Space::Stack, -WORD),
            Ok(Word::Const(7))
        ));
        assert!(matches!(
            exec.table_word(&merged, 1, Space::Stack, -WORD),
            Ok(Word::Const(7))
        ));
    })
    .expect("compiler stack");
}

#[test]
fn nested_read_stops_at_the_local_meeting_and_preserves_both_values() {
    run_with_compiler_stack(|| {
        let (program, bytes) = compiled(
            "seiyaku Lookup {
                state StateMap<int, int> slots;
                view fn one() authorize(anyone) -> int { slots.get(7).unwrap_or(0) }
            }",
            CompilerOptions::default(),
        );
        let mut image = Image::load(&bytes).expect("admitted");
        let set = |imm| Op::Immediate {
            op: arithmetic::ADDI,
            rd: 7,
            rs1: 0,
            imm,
        };
        let trap = Op::Load {
            rd: 8,
            base: 2,
            offset: 0,
        };
        // The outer false edge supplies 42. The other edge supplies
        // 19 or 23 according to membership. The first common instruction
        // reads an uninitialized word and belongs to the continuation.
        image.code = vec![
            Op::Branch {
                op: control::BEQ,
                lhs: 1,
                rhs: 0,
                target: Some(2),
            },
            jump(4),
            set(42),
            trap,
            Op::Syscall(syscalls::SYSCALL_STATE_GET),
            Op::Branch {
                op: control::BEQ,
                lhs: 10,
                rhs: 0,
                target: Some(8),
            },
            set(19),
            jump(3),
            set(23),
            jump(3),
            Op::Halt,
        ];
        let TypedItem::Function(f) = &program.items[0];
        let mut machine = Machine::new(&program, effectful_functions(&program));
        machine.execute_exactly();
        machine.join_exits = true;
        machine.source_retry = true;
        machine.guarded_returns = true;
        let state = machine.exact_entry(f).expect("initial");
        let test = machine.arena.bool_var("read");
        let skip = machine.arena.not(test);
        let mut path = root_path(state, test);
        path.set(
            10,
            Word::handle(Handle::Path {
                state: "slots".into(),
                key: Some(vec![Poly::int(7)]),
            }),
        );
        let mut exec = Executor::new(&mut machine, &image);
        exec.selectors = true;
        let mut query = path.clone();
        query.at = 4;
        query.assume_fork(test);
        let Err(Stop::Fork(present)) = exec.step(&mut query, image.code[4]) else {
            panic!("membership must be undecided");
        };
        let absent = exec.machine.arena.not(present);
        let mut steps = 0;
        assert!(exec.join_read(&query, present, &mut steps).is_none());
        let mut checks = Vec::new();
        let mut waiting = Vec::new();
        let mut merged = exec
            .join_return(&path, skip, &mut steps, &mut checks, &mut waiting)
            .expect("both read arms meet the skip edge");
        assert_eq!(merged.at, 3);
        assert_eq!(merged.forks, path.forks);
        let result = &merged.registers[7];
        assert_eq!(result.resolve(&[skip]), Ok(&Word::Const(42)));
        assert_eq!(result.resolve(&[test, present]), Ok(&Word::Const(19)));
        assert_eq!(result.resolve(&[test, absent]), Ok(&Word::Const(23)));
        assert!(matches!(
            exec.step(&mut merged, image.code[3]),
            Err(Stop::Trap(_))
        ));
        assert!(waiting.is_empty() && checks.is_empty());

        // A trap before convergence, or a jump to a different endpoint,
        // must discard the entire attempted join and allow ordinary splitting.
        for bad in [trap, jump(10)] {
            image.code[8] = bad;
            let mut exec = Executor::new(&mut machine, &image);
            exec.selectors = true;
            assert!(
                exec.join_return(&path, skip, &mut steps, &mut checks, &mut waiting)
                    .is_none()
            );
            assert!(waiting.is_empty() && checks.is_empty());
        }
    })
    .expect("compiler stack");
}

#[test]
fn conditional_delete_replays_the_missing_key_from_the_option_tag() {
    use crate::verify::state::SymMap;

    fn resume(exec: &mut Executor<'_, '_>, path: &mut Path) -> Stepped<End> {
        for _ in 0..8 {
            match exec.step(path, exec.image.code[path.at])? {
                Flow::Next => path.at += 1,
                Flow::Jump(pc) => path.at = pc,
                Flow::End(end) => return Ok(*end),
            }
        }
        panic!("unexpectedly long alternate");
    }

    run_with_compiler_stack(|| {
        let (program, bytes) = compiled(
            "seiyaku Release {
                permission Operator;
                state StateMap<int, int> slots;
                kotoage fn pop() authorize(Operator) -> bool {
                    let _ = slots.remove(7);
                    return slots.contains(7);
                }
            }",
            CompilerOptions::default(),
        );
        let mut image = Image::load(&bytes).expect("admitted");
        let zero = |lhs, target| Op::Branch {
            op: control::BEQ,
            lhs,
            rhs: 0,
            target: Some(target),
        };
        let copy = |rd, rs1| Op::Immediate {
            op: arithmetic::ADDI,
            rd,
            rs1,
            imm: 0,
        };
        // Only the present arm switches r8 to the "some" tag and
        // executes DEL. Both reach the tag load at 9. Beyond the tag,
        // the missing-key continuation can trap or return normally.
        image.code = vec![
            zero(6, 2),
            jump(4),
            copy(7, 0),
            Op::Halt,
            Op::Syscall(syscalls::SYSCALL_STATE_GET),
            zero(10, 9),
            copy(8, 9),
            copy(10, 4),
            Op::Syscall(syscalls::SYSCALL_STATE_DEL),
            Op::Load {
                rd: 7,
                base: 8,
                offset: 0,
            },
            zero(7, 12),
            jump(3),
            zero(5, 14),
            Op::Halt,
            Op::Store {
                value: 7,
                base: 12,
                offset: 0,
            },
            copy(10, 12),
            Op::JumpRegister {
                link: 0,
                base: 1,
                offset: 0,
            },
            // A nearby error stub is a hint only. Neither exit uses it.
            copy(11, 0),
            Op::LiteralPointer { rd: 10, index: 0 },
            Op::Syscall(syscalls::SYSCALL_CONTRACT_ABORT),
        ];
        let TypedItem::Function(f) = &program.items[0];
        let mut machine = Machine::new(&program, effectful_functions(&program));
        machine.execute_exactly();
        machine.join_exits = true;
        machine.guarded_returns = true;
        machine.join_deletes = true;
        let state = machine.exact_entry(f).expect("initial");
        let test = machine.arena.bool_var("remove");
        let skip = machine.arena.not(test);
        let halt = machine.arena.bool_var("halt");
        let finish = machine.arena.not(halt);
        let key = vec![Poly::int(7)];
        let old = &state.durable.maps["slots"];
        let present = old.contains(&mut machine.arena, &key, &mut Vec::new());
        let absent = machine.arena.not(present);
        let removed = old.remove(&mut machine.arena, &key);
        let at_tag = SymMap::ite(&mut machine.arena, present, &removed, old);
        let after = SymMap::ite(&mut machine.arena, test, &at_tag, old);
        let mut path = root_path(state, test);
        path.set(1, Word::Return(None));
        let lookup = Word::handle(Handle::Path {
            state: "slots".into(),
            key: Some(key),
        });
        path.set(4, lookup.clone());
        path.set(5, Word::Bool(halt));
        path.set(6, Word::Bool(test));
        for (register, tag) in [(8, 0), (9, 1)] {
            let region = path.allocate(Access::Heap, WORD);
            path.regions[region].words.insert(0, Word::Const(tag));
            path.set(register, Word::Address(Space::Region(region), 0));
        }
        path.set(10, lookup);
        path.set(11, Word::Const(1));
        path.set(12, Word::Address(Space::Stack, 0));
        path.set(31, Word::Address(Space::Stack, 0));

        let mut exec = Executor::new(&mut machine, &image);
        exec.selectors = true;
        let mut checks = Vec::new();
        let mut waiting = Vec::new();
        let joined = exec
            .join_return(&path, skip, &mut 0, &mut checks, &mut waiting)
            .expect("present and skipped paths meet");
        assert_eq!(joined.at, 3);
        assert_eq!(joined.state.durable.maps["slots"], after);
        assert!(checks.is_empty());
        assert_eq!(waiting.len(), 1);
        let (mut missing, root) = waiting.pop().expect("missing-key continuation");
        assert!(!root);
        // Splitting at the original GET would have pc 4 and the old map.
        assert_eq!(missing.at, 9);
        assert_eq!(missing.forks, [test, absent]);
        assert_eq!(missing.state.durable.maps["slots"], at_tag);
        assert!(matches!(resume(&mut exec, &mut missing), Err(Stop::Fork(f)) if f == finish));
        assert_eq!(missing.at, 12);
        let mut paths = Vec::new();
        exec.split(&missing, finish, &mut |p| paths.push(p));
        let [mut traps, mut returns]: [Path; 2] = paths.try_into().expect("both exits");
        assert_eq!(traps.forks, [test, absent, halt]);
        assert!(matches!(resume(&mut exec, &mut traps), Err(Stop::Trap(_))));
        assert_eq!(traps.at, 13);
        assert_eq!(returns.forks, [test, absent, finish]);
        let Ok(End::Return { state, value, .. }) = resume(&mut exec, &mut returns) else {
            panic!("missing key must also admit the normal return");
        };
        assert_eq!(value, Value::Bool(exec.machine.arena.falsity()));
        assert_eq!(state.durable.maps["slots"], at_tag);
    })
    .expect("compiler stack");
}

#[test]
fn path_overflow_restarts_with_partial_spill_joins() {
    run_with_compiler_stack(|| {
        // Eleven independent one-sided spills exceed the 1,024-path limit
        // on both earlier attempts. Only the final retry can join them.
        let (program, bytes) = compiled(
            "seiyaku Retry {
                view fn choose(bool b0, bool b1, bool b2, bool b3, bool b4, bool b5,
                               bool b6, bool b7, bool b8, bool b9, bool b10)
                    authorize(anyone) -> bool { b10 }
            }",
            CompilerOptions::default(),
        );
        let TypedItem::Function(f) = &program.items[0];
        let mut machine = Machine::new(&program, effectful_functions(&program));
        machine.execute_exactly();
        machine.source_retry = true;
        machine.join_exits = true;
        let entry = machine.exact_entry(f).expect("initial");
        let args: Vec<_> = f
            .params
            .iter()
            .map(|name| entry.locals[name].clone())
            .collect();
        assert!(!machine.guarded_returns);
        let mut image = Image::load(&bytes).expect("admitted");
        let pc = image.interface.callables[0].entry_pc;
        image.interface.callables[0].frame_bytes = 96;
        let start = image.index(pc).expect("callable");
        image.code.truncate(start);
        let skips = start + 4 * args.len() + 4;
        for i in 0..args.len() {
            let at = image.code.len();
            let offset = i64::try_from(i).expect("small index") * WORD;
            image.code.extend([
                Op::Load {
                    rd: 5,
                    base: 10,
                    offset,
                },
                Op::Branch {
                    op: control::BEQ,
                    lhs: 5,
                    rhs: 0,
                    target: Some(at + 3),
                },
                jump(skips + i),
                Op::Store {
                    value: 5,
                    base: 31,
                    offset: -WORD - offset,
                },
            ]);
        }
        // Return the final argument. Each skip jumps past its own store.
        image.code.extend([
            Op::Store {
                value: 5,
                base: 12,
                offset: 0,
            },
            Op::Immediate {
                op: arithmetic::ADDI,
                rd: 10,
                rs1: 12,
                imm: 0,
            },
            Op::Immediate {
                op: arithmetic::ADDI,
                rd: 11,
                rs1: 0,
                imm: 1,
            },
            Op::JumpRegister {
                link: 0,
                base: 1,
                offset: 0,
            },
        ]);
        image
            .code
            .extend((0..args.len()).map(|i| jump(start + 4 * (i + 1))));
        let run = Executor::new(&mut machine, &image)
            .run(pc, &entry, &args, BTreeMap::new())
            .expect("the selector retry should fit");
        assert!(machine.guarded_returns);
        assert_eq!(run.ends.len(), 1);
        assert!(run.ends[0].forks.is_empty());
        let End::Return { value, .. } = &run.ends[0].what else {
            panic!("expected a return");
        };
        assert_eq!(value, &args[10]);
    })
    .expect("compiler stack");
}

#[test]
fn sealed_private_list_checks_type_addresses_and_publication() {
    run_with_compiler_stack(|| {
        let (program, bytes) = compiled(
            "seiyaku Scratch { view fn one() authorize(anyone) -> int { 1 } }",
            CompilerOptions::default(),
        );
        let image = Image::load(&bytes).expect("admitted");
        let TypedItem::Function(f) = &program.items[0];
        let mut machine = Machine::new(&program, effectful_functions(&program));
        machine.execute_exactly();
        let state = machine.exact_entry(f).expect("initial");
        machine.private_lists = true;
        let test = machine.arena.bool_var("append");
        let mut short = root_path(state, test);
        let mut exec = Executor::new(&mut machine, &image);
        let i = short.allocate(Access::Heap, 48);
        let region = Space::Region(i);
        exec.store(&mut short, region, 0, Word::Const(0))
            .unwrap_or_else(|_| panic!("unexpected verifier failure"));
        exec.store(&mut short, region, 8, Word::Const(2))
            .unwrap_or_else(|_| panic!("unexpected verifier failure"));
        let old = short.regions.clone();
        let mut long = short.clone();
        let key = Word::scalar(PointerType::Int, Poly::int(7));
        let value = Word::scalar(PointerType::Int, Poly::int(11));
        exec.store(&mut long, region, 0, Word::Const(1))
            .unwrap_or_else(|_| panic!("unexpected verifier failure"));
        exec.store(&mut long, region, 16, key.clone())
            .unwrap_or_else(|_| panic!("unexpected verifier failure"));
        assert!(
            exec.merge_shape(&old, &long, &mut short.clone(), test, false)
                .is_none()
        );
        exec.store(&mut long, region, 24, value.clone())
            .unwrap_or_else(|_| panic!("unexpected verifier failure"));
        exec.merge_shape(&old, &long, &mut short, test, false)
            .expect("compatible heap arms");
        let Word::Number(count) = exec
            .load(&short, region, 0)
            .unwrap_or_else(|_| panic!("unexpected verifier failure"))
        else {
            panic!("missing count")
        };
        assert_eq!(
            count,
            exec.machine.arena.ite(test, Poly::int(1), Poly::zero())
        );
        assert_eq!(upper_len(&exec.machine.arena, &count), Some(1));
        let increment = count.add(&Poly::int(1));
        assert_eq!(upper_len(&exec.machine.arena, &increment), Some(2));
        let again = exec.machine.arena.bool_var("again");
        let shared = exec
            .machine
            .arena
            .ite(again, increment.clone(), count.clone());
        assert_eq!(upper_len(&exec.machine.arena, &shared), Some(2));
        let unknown = Poly::term(
            exec.machine
                .arena
                .var("unknown", crate::verify::value::SCALAR_SORT),
        );
        assert!(upper_len(&exec.machine.arena, &unknown).is_none());
        assert!(upper_len(&exec.machine.arena, &Poly::int(-1)).is_none());
        assert!(upper_len(&exec.machine.arena, &count.sub(&Poly::int(1))).is_none());
        let alias = Word::Address(region, 0);
        let item = Layout::Pointer(PointerType::Int);
        let layout = Layout::List {
            element: Box::new(Layout::Product(vec![item.clone(), item.clone()])),
            capacity: 2,
        };
        let wrong = Layout::List {
            element: Box::new(item),
            capacity: 2,
        };
        let unsupported =
            |result: Stepped<()>| assert!(matches!(result, Err(Stop::Unsupported(_))));
        exec.validate_shape(&mut short, &layout, &mut [alias.clone()].into_iter())
            .unwrap_or_else(|_| panic!("unexpected verifier failure"));
        unsupported(exec.validate_shape(&mut short, &wrong, &mut [alias.clone()].into_iter()));
        unsupported(
            exec.decode(&mut short, &layout, &mut [alias.clone()].into_iter())
                .map(drop),
        );
        unsupported(exec.table_word(&short, 1, region, 16).map(drop));
        unsupported(exec.load(&short, region, 16).map(drop));
        unsupported(exec.store(&mut short, region, 16, key.clone()));
        unsupported(exec.store(&mut short, region, 8, Word::Const(3)));
        unsupported(exec.write_slot(&mut short, i, Poly::zero(), 16, &key));
        unsupported(exec.write_slot(&mut short, i, count.clone(), 24, &value));
        unsupported(exec.write_slot(
            &mut short,
            i,
            count.clone(),
            16,
            &Word::scalar(PointerType::AccountId, Poly::zero()),
        ));
        // An untyped store has no reason to trap on a malformed literal.
        // A failed proof of the envelope type must stop the comparison.
        let invalid = Word::handle(Handle::Literal {
            kind: PointerType::Int,
            payload: vec![],
        });
        unsupported(exec.write_slot(&mut short, i, count.clone(), 16, &invalid));
        let mut slot = short.clone();
        slot.set(3, Word::Slot(i, count.clone(), 24));
        slot.set(4, key.clone());
        let store = |offset| Op::Store {
            base: 3,
            value: 4,
            offset,
        };
        assert!(matches!(
            exec.step(&mut slot, store(i64::MAX)),
            Err(Stop::Unsupported(reason)) if reason == "an address overflows"
        ));
        assert!(matches!(exec.step(&mut slot, store(-8)), Ok(Flow::Next)));
        exec.write_slot(&mut short, i, count.clone(), 16, &key)
            .unwrap_or_else(|_| panic!("unexpected verifier failure"));
        unsupported(exec.store(&mut short, region, 0, Word::Number(increment.clone())));
        unsupported(exec.validate_shape(&mut short, &layout, &mut [alias.clone()].into_iter()));
        exec.write_slot(&mut short, i, count.clone(), 24, &value)
            .unwrap_or_else(|_| panic!("unexpected verifier failure"));
        unsupported(exec.store(&mut short, region, 0, Word::Number(count.clone())));
        exec.store(&mut short, region, 0, Word::Number(increment.clone()))
            .unwrap_or_else(|_| panic!("unexpected verifier failure"));
        exec.validate_shape(&mut short, &layout, &mut [alias].into_iter())
            .unwrap_or_else(|_| panic!("unexpected verifier failure"));
        unsupported(exec.write_slot(&mut short, i, increment, 16, &key));
        unsupported(exec.write_slot(&mut short, i, count, 16, &key));
    })
    .expect("compiler stack");
}

#[test]
fn guarded_private_rows_require_a_live_complete_field() {
    run_with_compiler_stack(|| {
        let (program, bytes) = compiled(
            "seiyaku Scratch { view fn one() authorize(anyone) -> int { 1 } }",
            CompilerOptions::default(),
        );
        let image = Image::load(&bytes).expect("admitted");
        let TypedItem::Function(f) = &program.items[0];
        let mut machine = Machine::new(&program, effectful_functions(&program));
        machine.execute_exactly();
        let state = machine.exact_entry(f).expect("initial");
        machine.private_lists = true;
        machine.track_rows = true;
        let test = machine.arena.bool_var("append");
        let other = machine.arena.not(test);
        let mut a = root_path(state, test);
        let mut exec = Executor::new(&mut machine, &image);
        let i = a.allocate(Access::Heap, 48);
        let region = Space::Region(i);
        a.set(3, Word::Address(region, 0));
        let load = |offset| Op::Load { rd: 4, base: 3, offset };
        assert!(exec.store(&mut a, region, 0, Word::Const(0)).is_ok());
        assert!(exec.store(&mut a, region, 8, Word::Const(2)).is_ok());
        let mut b = a.clone();
        a.assume_fork(test);
        b.assume_fork(other);
        let key = Word::scalar(PointerType::Int, Poly::int(7));
        let fee = Word::scalar(PointerType::Quantity, Poly::int(13));
        assert!(exec.store(&mut a, region, 0, Word::Const(1)).is_ok());
        assert!(exec.store(&mut a, region, 16, key.clone()).is_ok());
        assert!(exec.store(&mut a, region, 24, fee.clone()).is_ok());

        // Mere convergence is insufficient. Failed joins leave both inputs intact.
        let mut wrong = b.clone();
        wrong.at += 1;
        assert!(exec.join_rows(&a, &wrong, 0).is_none());
        assert!(exec.join_rows(&a, &a, 0).is_none());
        wrong = b.clone();
        wrong.state.path.pop();
        assert!(exec.join_rows(&a, &wrong, 0).is_none());
        wrong = b.clone();
        wrong.present.insert("extra".to_owned(), true);
        assert!(exec.join_rows(&a, &wrong, 0).is_none());

        // Equal counts cannot stand in for equal fees. Only the first
        // arm reaches the fault check. Its original prefix must survive
        // the join and the continuation must keep the guarded condition.
        let mut first = a.clone();
        let mut second = b.clone();
        let different = Word::scalar(PointerType::Quantity, Poly::int(31));
        assert!(exec.store(&mut second, region, 0, Word::Const(1)).is_ok());
        assert!(exec.store(&mut second, region, 16, key.clone()).is_ok());
        assert!(exec.store(&mut second, region, 24, different).is_ok());
        let prefix = first.state.path.clone();
        let valid = exec.machine.arena.bool_var("valid");
        exec.machine.condition(&mut first.state, valid, Failure::Fault("fee".into()));
        let mut paired = exec.join_rows(&first, &second, 0).expect("two live rows");
        let check = exec.machine.checks.last().expect("guarded fee check");
        assert_eq!(check.prefix, prefix);
        assert_eq!(check.condition, valid);
        let guard = exec.machine.arena.implies(test, valid);
        assert!(paired.state.path.contains(&guard));
        assert!(!paired.state.path.contains(&valid));
        assert!(matches!(exec.step(&mut paired, load(24)), Ok(Flow::Next)));
        let amount = exec.machine.arena.ite(test, Poly::int(13), Poly::int(31));
        assert_eq!(paired.registers[4], Word::scalar(PointerType::Quantity, amount));

        let mut merged = exec.join_rows(&a, &b, 0).expect("complementary rows");
        let len = exec.machine.arena.ite(test, Poly::int(1), Poly::zero());
        assert!(matches!(exec.step(&mut merged, load(16)), Err(Stop::Unsupported(_))));
        let live = exec.machine.arena.lt(&Poly::zero(), &len);
        merged.assume_fork(live);
        assert!(matches!(exec.step(&mut merged, load(16)), Ok(Flow::Next)));
        let k = exec.machine.arena.ite(test, Poly::int(7), Poly::zero());
        assert_eq!(merged.registers[4], Word::scalar(PointerType::Int, k));
        assert!(matches!(exec.step(&mut merged, load(24)), Ok(Flow::Next)));
        let v = exec.machine.arena.ite(test, Poly::int(13), Poly::zero());
        assert_eq!(merged.registers[4], Word::scalar(PointerType::Quantity, v));
        for off in [17,32,48] {
            assert!(matches!(exec.load_slot(&merged, i, off), Err(Stop::Unsupported(_))));
        }
        assert!(matches!(exec.table_word(&merged, 1, region, 16), Err(Stop::Unsupported(_))));
        let before = merged.clone();
        let new_fee = Word::scalar(PointerType::Quantity, Poly::int(19));
        assert!(exec.write_slot(&mut merged, i, len.clone(), 16, &key).is_ok());
        assert!(matches!(exec.step(&mut merged, load(16)), Err(Stop::Unsupported(_))));
        assert!(exec.write_slot(&mut merged, i, len.clone(), 24, &new_fee).is_ok());
        assert!(matches!(exec.step(&mut merged, load(24)), Err(Stop::Unsupported(_))));
        let next = len.add(&Poly::int(1));
        assert!(exec.store(&mut merged, region, 0, Word::Number(next.clone())).is_ok());
        // After appending, the first row being live says nothing about
        // the second one. In contrast, 0 < old is exactly 1 < old + 1.
        let mut missing_guard = merged.clone();
        missing_guard.state.path.pop();
        missing_guard.forks.pop();
        missing_guard.assume_fork(exec.machine.arena.lt(&Poly::zero(), &next));
        assert!(matches!(exec.step(&mut missing_guard, load(40)), Err(Stop::Unsupported(_))));
        let live2 = exec.machine.arena.lt(&Poly::int(1), &next);
        assert_eq!(live, live2);
        assert!(matches!(exec.step(&mut merged, load(40)), Ok(Flow::Next)));
        let slot = exec.machine.arena.eq(&len, &Poly::int(1));
        let v = exec.machine.arena.ite(slot, Poly::int(19), Poly::zero());
        assert_eq!(merged.registers[4], Word::scalar(PointerType::Quantity, v));
        assert!(matches!(exec.load_slot(&before, i, 24), Ok(original) if original == before.registers[4]));
        assert!(matches!(exec.below(&Word::Const(2), &Word::Number(next), true), Ok(c) if c == exec.machine.arena.falsity()));
    }).expect("compiler stack");
}
