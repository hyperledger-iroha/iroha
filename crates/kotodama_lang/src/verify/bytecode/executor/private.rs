//! A private summary is valid at an ordinary call only after a separate
//! comparison of the child with arbitrary arguments and a fixed snapshot.
//! This module handles the private ABI. The caller owns that comparison
//! and the shared opaque success/failure relation.

use super::super::syscalls::is_numeric;
use super::*;

const SAVED: &[usize] = &[2, 3, 4, 5, 6, 7, 8, 9, 23, 24];
// Distinct from every return address obtainable by executing guest code.
const LINK: usize = usize::MAX;

pub(super) fn read_only(number: u32) -> bool {
    is_numeric(number)
        || matches!(
            number,
            syscalls::SYSCALL_STATE_GET
                | syscalls::SYSCALL_STATE_HAS
                | syscalls::SYSCALL_STATE_VALUE_ENCODE
                | syscalls::SYSCALL_STATE_VALUE_DECODE
                | syscalls::SYSCALL_BUILD_PATH_KEY_NORITO
                | syscalls::SYSCALL_STATE_PATH_FROM_NAME
                | syscalls::SYSCALL_INPUT_PUBLISH_TLV
                | syscalls::SYSCALL_CONTRACT_ABORT
                | syscalls::SYSCALL_ALLOC
                | syscalls::SYSCALL_TLV_EQ
        )
}

fn numeric_leaf(layout: &Layout) -> bool {
    matches!(
        layout,
        Layout::Pointer(PointerType::Int | PointerType::Decimal | PointerType::Quantity)
    )
}

fn complete(state: &State, present: &BTreeMap<String, bool>) -> bool {
    present.len() == state.durable.scalars.len()
        && state
            .durable
            .scalars
            .keys()
            .all(|name| present.get(name) == Some(&true))
}

impl Executor<'_, '_> {
    /// Require a flat ABI in both directions. In particular no memory
    /// allocation can be reachable by dereferencing an incoming value or
    /// escape through a result. Keep the actual callable layout for decode.
    fn private_layout(&self, position: usize) -> Stepped<(Vec<Layout>, Layout)> {
        let (args, result) = self.callable(position)?;
        let result_ok = numeric_leaf(&result)
            || matches!(&result, Layout::Product(items) if !items.is_empty() && items.iter().all(numeric_leaf));
        if args.is_empty() || !args.iter().all(numeric_leaf) || !result_ok {
            return unsupported("a private summary requires scalar numeric arguments and results");
        }
        Ok((args, result))
    }

    /// Same instruction, path, branch and check accounting as the normal run.
    /// In particular the body and all callees execute in full, including all
    /// guards for traps and declared failures.
    pub(in crate::verify::bytecode) fn run_private(
        mut self,
        pc: u64,
        entry: &State,
        arguments: &[Value],
        present: BTreeMap<String, bool>,
        frame: PrivateFrame,
    ) -> Modelled<Run> {
        if !self.machine.is_exact()
            || self.machine.track_rows
            || self.machine.private_lists
            || !entry.lists.is_empty()
            || !entry.commit.is_empty()
            || !entry.handles.is_empty()
            || !complete(entry, &present)
        {
            return Err(Unsupported::new(
                "a private proof needs a complete typed snapshot",
            ));
        }
        self.private_frame = Some(frame);
        let run = self.run(pc, entry, arguments, present.clone())?;
        for end in &run.ends {
            match &end.what {
                End::Return {
                    state,
                    present: result,
                    ..
                } => {
                    if state.durable != entry.durable
                        || state.commit != entry.commit
                        || !state.lists.is_empty()
                        || result != &present
                    {
                        return Err(Unsupported::new(
                            "a private helper changed the entry snapshot",
                        ));
                    }
                }
                // A foreign frame trap must never be treated as an
                // equivalent source fault. Keep checked arithmetic faults in
                // Run.checks and nominal aborts in Run.ends.
                End::Trap { at, reason, .. } => {
                    return Err(Unsupported::new(format!(
                        "a private helper traps at instruction {at}: {reason}"
                    )));
                }
                End::Reject { .. } | End::Unreachable { .. } => {}
            }
        }
        Ok(run)
    }

    /// Place the two tables into the synthetic caller, with its top at
    /// zero. All accesses above the child's own frame must go through the
    /// checked tables. Stack displacements and same-space equality are
    /// invariant under translation. A temporary above the synthetic caller
    /// is only usable through a displacement back into the live stack.
    /// Its potential non-nullness in a deeper frame supplies no premise.
    pub(super) fn enter_private(
        &mut self,
        path: &mut Path,
        values: &[Value],
        frame: PrivateFrame,
    ) -> Stepped<()> {
        let target = path.at;
        let Some(&position) = self.by_entry.get(&target) else {
            return unsupported("a private entry is not a callable");
        };
        let (args, result) = self.private_layout(position)?;
        let count = signed(args.len())?;
        let width = signed(result.width())?;
        let fits = |offset: i64, words: i64| {
            offset >= 0
                && offset % WORD == 0
                && words <= (frame.caller_bytes - offset) / WORD
                && offset < frame.caller_bytes
        };
        if !path.frames.is_empty()
            || !path.regions.is_empty()
            || values.len() != args.len()
            || !(1..=i64::from(u32::MAX)).contains(&frame.caller_bytes)
            || frame.caller_bytes % WORD != 0
            || !fits(frame.arg_offset, count)
            || !fits(frame.result_offset, width)
        {
            return unsupported("invalid private parent frame or arguments");
        }
        let base = -frame.caller_bytes;
        let input = base + frame.arg_offset;
        let output = base + frame.result_offset;
        let mut parent = Frame {
            callable: position,
            top: 0,
            base,
            words: BTreeMap::new(),
            arguments: None,
            results: Table {
                space: Space::Stack,
                start: 0,
                words: 0,
            },
            written: BTreeMap::new(),
            return_to: None,
        };
        let mut words = Vec::new();
        for (layout, value) in args.iter().zip(values) {
            self.encode(path, layout, value, &mut words)?;
        }
        for (index, word) in words.into_iter().enumerate() {
            parent.words.insert(input + signed(index)? * WORD, word);
        }
        path.frames.push(parent);
        for i in 1..REGISTERS {
            path.set(i, Word::OpaqueRegister(i));
        }
        path.set(10, Word::Address(Space::Stack, input));
        path.set(11, Word::Const(count.unsigned_abs()));
        path.set(12, Word::Address(Space::Stack, output));
        path.set(13, Word::Const(width.unsigned_abs()));
        path.set(31, Word::Address(Space::Stack, base));
        path.at = LINK - 1;
        let entered = self.call(path, target);
        path.at = target;
        if entered? != values || self.get_private_frame(path)? != frame {
            return unsupported("a private entry does not round-trip through the ABI");
        }
        Ok(())
    }

    /// The child has already been pushed by the ordinary call validator,
    /// so the sizes, initialization, separation, boundaries and types of
    /// the tables have been checked on this particular incoming path.
    pub(super) fn get_private_frame(&self, path: &Path) -> Stepped<PrivateFrame> {
        let [.., parent, child] = path.frames.as_slice() else {
            return unsupported("a summary needs an active private call");
        };
        let Some(args) = child.arguments else {
            return unsupported("a summary needs an argument table");
        };
        self.private_layout(child.callable)?;
        // A proof-only sentinel must never substitute for a real link.
        // Check this is still the call-entry cut, before overwriting r10/r11.
        let return_to = if self.private_frame.is_some() {
            LINK
        } else {
            path.at + 1
        };
        if parent.base != child.top
            || args.space != Space::Stack
            || child.results.space != Space::Stack
            || child.return_to != Some(return_to)
            || path.get(1)? != &Word::Return(Some(return_to))
            || path.get(10)? != &Word::Address(Space::Stack, args.start)
            || path.get(11)? != &Word::Const(args.words.unsigned_abs())
            || path.get(12)? != &Word::Address(Space::Stack, child.results.start)
            || path.get(13)? != &Word::Const(child.results.words.unsigned_abs())
            || path.get(31)? != &Word::Address(Space::Stack, child.top)
            || !child.written.is_empty()
            || !child.words.is_empty()
            || path.pending_query.is_some()
            || !complete(&path.state, &path.present)
            || !self.machine.is_exact()
            || self.machine.private_lists
            || self.machine.track_rows
            || path.regions.iter().any(|r| r.list.is_some())
        {
            return unsupported("a summary needs a fresh scalar call frame");
        }
        Ok(PrivateFrame {
            caller_bytes: parent.top - parent.base,
            arg_offset: args.start - parent.base,
            result_offset: child.results.start - parent.base,
        })
    }

    /// leave already verified r1, r10, r11, r31 and every result.
    /// No individual input register is known, even if a caller happens
    /// to have the same value in two registers.
    pub(super) fn check_private_exit(&self, path: &Path, frame: &Frame) -> Stepped<()> {
        if frame.return_to != Some(LINK)
            || path.pending_query.is_some()
            || SAVED
                .iter()
                .any(|&i| path.registers[i] != Word::OpaqueRegister(i))
        {
            return unsupported("a private helper did not restore every saved register");
        }
        Ok(())
    }

    /// Successful arm of a previously validated summary, after call and
    /// the caller's shared check. Scratch may be overwritten, never read
    /// until redefined. No heap alias or unverified scratch value survives.
    pub(super) fn replay_private(
        &mut self,
        path: &mut Path,
        target: usize,
        frame: PrivateFrame,
        value: &Value,
    ) -> Stepped<Flow> {
        if self.private_frame.is_some() || self.get_private_frame(path)? != frame {
            return unsupported("private proof does not match this caller frame");
        }
        let Some(child) = path.frames.last() else {
            return unsupported("a private proof needs a child frame");
        };
        if self.by_entry.get(&target) != Some(&child.callable) {
            return unsupported("private proof does not match the entered callable");
        }
        let (_, layout) = self.private_layout(child.callable)?;
        let results = child.results;
        let mut words = Vec::new();
        self.encode(path, &layout, value, &mut words)?;
        if signed(words.len())? != results.words {
            return unsupported("a private result has an unexpected width");
        }
        for (index, word) in words.into_iter().enumerate() {
            self.store(
                path,
                results.space,
                results.start + signed(index)? * WORD,
                word,
            )?;
        }
        for i in 2..REGISTERS {
            if !SAVED.contains(&i) && !matches!(i, 10 | 11 | 31) {
                path.set(i, Word::OpaqueRegister(i));
            }
        }
        path.set(10, Word::Address(results.space, results.start));
        path.set(11, Word::Const(results.words.unsigned_abs()));
        self.leave(path)
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::tests::compiled;
    use super::*;
    use crate::{
        compiler::CompilerOptions, semantic::TypedItem, session::run_with_compiler_stack,
        verify::effectful_functions,
    };

    const FRAME: PrivateFrame = PrivateFrame {
        arg_offset: 0,
        result_offset: 8,
        caller_bytes: 32,
    };
    const FIXTURE: &str =
        "seiyaku Proof { view fn echo(int x) authorize(anyone) -> int { return x; } }";

    #[test]
    fn private_frame_checks_individual_registers_bounds_and_readonly_calls() {
        run_with_compiler_stack(|| {
            for options in [CompilerOptions::default(), CompilerOptions::c10()] {
                let (program, bytes) = compiled(FIXTURE, options);
                let mut image = Image::load(&bytes).expect("admitted");
                let TypedItem::Function(f) = &program.items[0];
                let execute = |image: &Image, frame| {
                    let mut machine = Machine::new(&program, effectful_functions(&program));
                    machine.execute_exactly();
                    let entry = machine.exact_entry(f)?;
                    let arg = entry.locals["x"].clone();
                    let run = Executor::new(&mut machine, image).run_private(
                        image.interface.callables[0].entry_pc,
                        &entry,
                        std::slice::from_ref(&arg),
                        BTreeMap::new(),
                        frame,
                    )?;
                    assert_eq!(run.ends.len(), 1);
                    assert!(
                        matches!(&run.ends[0].what, End::Return { value, .. } if *value == arg)
                    );
                    Ok::<_, Unsupported>(())
                };
                // The emitted callable uses its actual layout and prologue.
                execute(&image, FRAME).expect("int identity");
                // A small decoded fixture fixes the locations of individual
                // operations independently of the optimizing compiler.
                image.interface.callables[0].entry_pc = 0;
                image.interface.callables[0].frame_bytes = 32;
                let add = |rd, rs1, imm| Op::Immediate {
                    op: arithmetic::ADDI,
                    rd,
                    rs1,
                    imm,
                };
                let spill = |value| Op::Store {
                    value,
                    base: 31,
                    offset: 0,
                };
                let store = |base, offset| Op::Store {
                    value: 2,
                    base,
                    offset,
                };
                image.code = vec![
                    add(31, 31, -32),
                    spill(2),
                    Op::Load {
                        rd: 2,
                        base: 10,
                        offset: 0,
                    },
                    store(12, 0),
                    Op::Load {
                        rd: 2,
                        base: 31,
                        offset: 0,
                    },
                    add(10, 12, 0),
                    add(31, 31, 32),
                    Op::JumpRegister {
                        link: 0,
                        base: 1,
                        offset: 0,
                    },
                ];
                execute(&image, FRAME).expect("checked child with spill");
                for frame in [
                    PrivateFrame {
                        arg_offset: 8,
                        ..FRAME
                    },
                    PrivateFrame {
                        result_offset: 12,
                        ..FRAME
                    },
                    PrivateFrame {
                        result_offset: 32,
                        ..FRAME
                    },
                    PrivateFrame {
                        arg_offset: -8,
                        ..FRAME
                    },
                ] {
                    assert!(execute(&image, frame).is_err());
                }
                for (pc, op) in [
                    (1, spill(3)),     // cross-restore two arbitrary values
                    (1, add(5, 2, 0)), // observe an unclassified register
                    (
                        2,
                        Op::Load {
                            rd: 2,
                            base: 10,
                            offset: 16,
                        },
                    ), // foreign local
                    (3, store(10, 0)), // overwrite argument
                    (3, store(10, 16)), // overwrite foreign local
                    (3, add(12, 12, 0)), // omit result
                    (4, add(2, 0, 0)), // clobber saved register
                    (4, Op::Syscall(syscalls::SYSCALL_STATE_SET)),
                    (5, add(10, 10, 0)),  // displaced return table
                    (6, add(31, 31, 24)), // displaced stack
                ] {
                    let old = std::mem::replace(&mut image.code[pc], op);
                    assert!(execute(&image, FRAME).is_err(), "instruction {pc}: {op:?}");
                    image.code[pc] = old;
                }
            }
        })
        .expect("compiler stack");
    }

    #[test]
    fn private_frame_rejection_paths_still_enforce_the_memory_boundary() {
        let source = r"
seiyaku Ranges {
    error enum RangeError { Negative = 1 }
    view fn increase(int x) authorize(anyone) -> int {
        require(x >= 0, RangeError::Negative);
        return x + 1;
    }
}";
        run_with_compiler_stack(|| {
            for options in [CompilerOptions::default(), CompilerOptions::c10()] {
                let (program, bytes) = compiled(source, options);
                let mut image = Image::load(&bytes).expect("admitted");
                let TypedItem::Function(f) = &program.items[0];
                let execute = |image: &Image| {
                    let mut machine = Machine::new(&program, effectful_functions(&program));
                    machine.execute_exactly();
                    let entry = machine.exact_entry(f)?;
                    Executor::new(&mut machine, image).run_private(
                        image.interface.callables[0].entry_pc,
                        &entry,
                        &[entry.locals["x"].clone()],
                        BTreeMap::new(),
                        FRAME,
                    )
                };
                let abort = Op::Syscall(syscalls::SYSCALL_CONTRACT_ABORT);
                let at = image
                    .code
                    .iter()
                    .position(|op| *op == abort)
                    .expect("nominal abort");
                let block = image.code.len();
                image.code[at] = Op::Jump {
                    link: 0,
                    target: Some(block),
                };
                image.code.push(Op::Immediate {
                    op: arithmetic::ADDI,
                    rd: 0,
                    rs1: 0,
                    imm: 0,
                });
                image.code.push(abort);
                let run = execute(&image).expect("both exit kinds");
                assert!(
                    run.ends
                        .iter()
                        .any(|end| matches!(end.what, End::Reject { .. }))
                );
                assert!(
                    run.ends
                        .iter()
                        .any(|end| matches!(end.what, End::Return { .. }))
                );
                assert!(
                    run.checks
                        .iter()
                        .any(|c| matches!(c.what.failure, Failure::Fault(_)))
                );
                // Only the failing arm touches the synthetic caller's
                // locals. The error must not hide a bad earlier access.
                let offset = i64::from(image.interface.callables[0].frame_bytes) + 16;
                for op in [
                    Op::Load {
                        rd: 0,
                        base: 31,
                        offset,
                    },
                    Op::Store {
                        value: 0,
                        base: 31,
                        offset,
                    },
                    Op::Syscall(syscalls::SYSCALL_STATE_DEL),
                    Op::Syscall(syscalls::SYSCALL_CALL_CONTRACT),
                ] {
                    image.code[block] = op;
                    assert!(execute(&image).is_err(), "accepted {op:?} before rejection");
                }
            }
        })
        .expect("compiler stack");
    }

    #[test]
    fn private_frame_replay_uses_exact_live_layout_and_forgets_scratch() {
        run_with_compiler_stack(|| {
            let (program, bytes) = compiled(FIXTURE, CompilerOptions::default());
            let image = Image::load(&bytes).expect("admitted");
            let target = image.index(image.interface.callables[0].entry_pc).unwrap();
            let TypedItem::Function(f) = &program.items[0];
            let mut machine = Machine::new(&program, effectful_functions(&program));
            machine.execute_exactly();
            let state = machine.exact_entry(f).expect("entry");
            let value = state.locals["x"].clone();
            let input = Word::scalar(PointerType::Int, value.scalar().unwrap().clone());
            // Top below zero models a caller that itself has callers.
            let mut path = Path {
                state,
                present: BTreeMap::new(),
                registers: vec![Word::Unspecified; REGISTERS],
                regions: Vec::new(),
                frames: vec![Frame {
                    callable: 0,
                    top: -128,
                    base: -160,
                    words: BTreeMap::from([
                        (-160, input.clone()),
                        (-152, Word::Const(42)),
                        (-144, Word::Const(9)),
                    ]),
                    arguments: None,
                    results: Table {
                        space: Space::Stack,
                        start: -128,
                        words: 0,
                    },
                    written: BTreeMap::new(),
                    return_to: None,
                }],
                at: 3,
                pending_query: None,
                replay_at: usize::MAX,
                forks: vec![],
            };
            path.registers[0] = Word::Const(0);
            path.set(2, Word::Const(27));
            path.set(10, Word::Address(Space::Stack, -160));
            path.set(11, Word::Const(1));
            path.set(12, Word::Address(Space::Stack, -152));
            path.set(13, Word::Const(1));
            path.set(21, Word::Const(55));
            path.set(31, Word::Address(Space::Stack, -160));
            let mut exec = Executor::new(&mut machine, &image);
            let args = exec.call(&mut path, target).ok().expect("real call");
            assert_eq!(args, vec![value.clone()]);
            assert_eq!(exec.get_private_frame(&path).ok(), Some(FRAME));
            for reg in [1, 10, 11, 12, 13, 31] {
                let mut stale = path.clone();
                stale.set(reg, Word::Const(0));
                assert!(
                    exec.replay_private(&mut stale, target, FRAME, &value)
                        .is_err()
                );
            }
            let mut pending = path.clone();
            pending.pending_query = Some(Box::new(value.clone()));
            assert!(exec.get_private_frame(&pending).is_err());
            let mut absent = path.clone();
            absent
                .state
                .durable
                .scalars
                .insert("omitted".to_owned(), value.clone());
            assert!(exec.get_private_frame(&absent).is_err());
            absent.present.insert("omitted".to_owned(), false);
            assert!(exec.get_private_frame(&absent).is_err());
            let wrong = PrivateFrame {
                result_offset: 16,
                ..FRAME
            };
            assert!(
                exec.replay_private(&mut path.clone(), target, wrong, &value)
                    .is_err()
            );
            assert!(
                exec.replay_private(&mut path.clone(), target + 1, FRAME, &value)
                    .is_err()
            );
            assert!(
                exec.replay_private(&mut path.clone(), target, FRAME, &Value::Unit)
                    .is_err()
            );
            assert!(matches!(
                exec.replay_private(&mut path, target, FRAME, &value),
                Ok(Flow::Jump(4))
            ));
            assert_eq!(path.frames.len(), 1);
            assert_eq!(path.frames[0].words[&-152], input);
            assert_eq!(path.frames[0].words[&-144], Word::Const(9));
            assert_eq!(path.registers[2], Word::Const(27));
            assert_eq!(path.registers[10], Word::Address(Space::Stack, -152));
            assert_eq!(path.registers[11], Word::Const(1));
            assert_eq!(path.registers[31], Word::Address(Space::Stack, -160));
            assert!(path.get(21).is_err());
            // A scratch word remains unobservable after a raw local copy.
            let save = Op::Store {
                value: 21,
                base: 31,
                offset: 24,
            };
            let load = Op::Load {
                rd: 19,
                base: 31,
                offset: 24,
            };
            assert!(matches!(exec.step(&mut path, save), Ok(Flow::Next)));
            assert!(matches!(exec.step(&mut path, load), Ok(Flow::Next)));
            assert!(path.get(19).is_err());
            path.set(19, Word::Const(123));
            assert!(matches!(path.get(19), Ok(Word::Const(123))));
        })
        .expect("compiler stack");
    }
}
