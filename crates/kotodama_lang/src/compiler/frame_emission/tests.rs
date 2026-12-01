//! Exact saved-slot geometry, conservative scope and whole-artifact attribution.
use super::*;
use crate::session::{CompileOutput, CompileRequest, CompilerSession};

pub(super) fn compile(source: &str, scalar: bool) -> CompileOutput {
    crate::session::run_with_compiler_stack(|| {
        let build = || {
            CompilerSession::c10()
                .build(CompileRequest {
                    source,
                    source_name: Some("frame_emission.ko"),
                })
                .expect("complete canonical compiler validation")
        };
        if scalar {
            with_scalar_frame_emission(build)
        } else {
            build()
        }
    })
    .expect("canonical compiler stack")
}
pub(super) fn assert_metadata(before: &CompileOutput, after: &CompileOutput) {
    super::super::single_use_private::assert_public_metadata(before, after);
    let geometry = |output: &CompileOutput| {
        output
            .report
            .budget_report
            .iter()
            .map(|function| {
                let callable = output
                    .contract_interface
                    .callables
                    .iter()
                    .find(|callable| callable.entry_pc == function.pc_start)
                    .unwrap();
                (
                    function.function_name.clone(),
                    (
                        function.frame_bytes,
                        callable.arguments.clone(),
                        callable.results.clone(),
                    ),
                )
            })
            .collect::<BTreeMap<_, _>>()
    };
    assert_eq!(
        before.report.budget_report.len(),
        after.report.budget_report.len()
    );
    assert_eq!(
        before.contract_interface.callables.len(),
        after.contract_interface.callables.len()
    );
    assert_eq!(
        geometry(before),
        geometry(after),
        "every exact retained root, frame and full argument/result schema remains"
    );
    assert_eq!(
        before.report.access_hint_diagnostics,
        after.report.access_hint_diagnostics
    );
}
#[test]
fn saved_register_windows_keep_every_ordered_memory_access_and_amortize_literal_growth() {
    let registers = [2, 3, 4, 5, 6, 7, 8, 9, 23, 24];
    // The first saved slot beyond the signed 14-bit displacement of SP.
    let base = usize::try_from(IMM14_MAX).unwrap() + 1;
    for restore in [false, true] {
        let mut scalar = Vec::new();
        let scalar_literals = LiteralPool::new(Isa::C10);
        with_scalar_frame_emission(|| {
            emit_saved_registers(
                Isa::C10,
                &mut scalar,
                &scalar_literals,
                &registers,
                base,
                restore,
            )
        })
        .unwrap();
        let mut windows = Vec::new();
        let window_literals = LiteralPool::new(Isa::C10);
        emit_saved_registers(
            Isa::C10,
            &mut windows,
            &window_literals,
            &registers,
            base,
            restore,
        )
        .unwrap();
        let opcode = if restore {
            instruction::wide::memory::LOAD64
        } else {
            instruction::wide::memory::STORE64
        };
        let instructions = |code: &[u8], opcode: u8| {
            code.as_chunks::<4>()
                .0
                .iter()
                .map(|bytes| u32::from_le_bytes(*bytes))
                .filter(|word| instruction::wide::opcode(*word) == opcode)
                .collect::<Vec<_>>()
        };
        assert_eq!(instructions(&scalar, opcode).len(), registers.len());
        assert_eq!(instructions(&windows, opcode).len(), registers.len());
        assert_eq!(
            instructions(&scalar, instruction::wide::memory::LDI64).len(),
            registers.len()
        );
        assert_eq!(
            instructions(&windows, instruction::wide::memory::LDI64).len(),
            1
        );
        assert_eq!(scalar.len() - windows.len(), (registers.len() - 1) * 8);
        let window_anchor = i64::try_from(base).unwrap() - i64::from(IMM14_MIN);
        let keys = window_literals.finish([]).unwrap();
        assert_eq!(keys.len(), 1);
        assert_eq!(keys[0], DataKey::I64(window_anchor));
        let words = windows
            .as_chunks::<4>()
            .0
            .iter()
            .map(|bytes| u32::from_le_bytes(*bytes))
            .collect::<Vec<_>>();
        assert_eq!(
            words[0],
            encoding::wide::encode_literal(instruction::wide::memory::LDI64, LITERAL_SHIFT_REG, 0)
        );
        assert_eq!(
            words[1],
            encoding::wide::encode_rr(
                instruction::wide::arithmetic::ADD,
                27,
                regalloc::SP_REG as u8,
                LITERAL_SHIFT_REG
            )
        );
        let expected = registers
            .iter()
            .enumerate()
            .map(|(index, register)| {
                let relative =
                    i16::try_from(i64::try_from(base + index * 8).unwrap() - window_anchor)
                        .unwrap();
                if restore {
                    encode_load64_rv(*register, 27, relative).unwrap()
                } else {
                    encode_store64_rv(27, *register, relative).unwrap()
                }
            })
            .collect::<Vec<_>>();
        assert_eq!(
            instructions(&windows, opcode),
            expected,
            "every exact slot, source/destination register and memory-access order"
        );
    }
    // Three direct slots, or three slots straddling the displacement limit with one or two
    // large slots: fewer than four large accesses never open a window.
    for base in [0, base - 24, base - 16, base - 8] {
        let mut scalar = Vec::new();
        let a = LiteralPool::new(Isa::C10);
        with_scalar_frame_emission(|| {
            emit_saved_registers(Isa::C10, &mut scalar, &a, &registers[..3], base, false)
        })
        .unwrap();
        let mut ordinary = Vec::new();
        let b = LiteralPool::new(Isa::C10);
        emit_saved_registers(Isa::C10, &mut ordinary, &b, &registers[..3], base, false).unwrap();
        assert_eq!(scalar, ordinary);
        let scalar_keys = a.finish([]).unwrap();
        let ordinary_keys = b.finish([]).unwrap();
        assert!(scalar_keys.iter().eq(ordinary_keys.iter()));
    }
}
#[test]
fn saved_slot_overflow_and_reserved_scratch_aliases_refuse_before_emission() {
    let mut cases = vec![(&[27u8][..], 0), (&[2, 3][..], usize::MAX)];
    if let Ok(large_signed_base) = usize::try_from(i64::MAX - 64) {
        cases.push((&[2, 3, 4, 5][..], large_signed_base));
    }
    for (registers, base) in cases {
        let mut code = Vec::new();
        let literals = LiteralPool::new(Isa::C10);
        assert!(
            emit_saved_registers(Isa::C10, &mut code, &literals, registers, base, false).is_err()
        );
        assert!(code.is_empty());
        assert!(literals.finish([]).unwrap().is_empty());
    }
}
#[test]
fn scalar_frame_comparison_scope_restores_after_nested_unwind() {
    assert!(!retain_scalar());
    with_scalar_frame_emission(|| {
        assert!(retain_scalar());
        assert!(
            std::panic::catch_unwind(|| with_scalar_frame_emission(|| panic!("scope unwind")))
                .is_err()
        );
        assert!(retain_scalar());
    });
    assert!(!retain_scalar());
}
#[test]
fn canonical_dlmm_frame_emission_measures_same_compiler_full_artifact_and_exact_abi() {
    let source = include_str!("../../../../iroha_core/src/validation_fee/fixtures/dlmm_pool.ko");
    let before = compile(source, true);
    let after = compile(source, false);
    assert_metadata(&before, &after);
    let old = ProgramMetadata::parse(&before.artifact).unwrap();
    let new = ProgramMetadata::parse(&after.artifact).unwrap();
    assert!(after.artifact.len() < before.artifact.len());
    let code = &after.artifact[new.code_offset..];
    for name in [
        "bin_price",
        "min_quantity",
        "swap_output_from_gross",
        "native_range_governor_tick",
    ] {
        let budget = after
            .report
            .budget_report
            .iter()
            .find(|f| f.function_name == name)
            .unwrap();
        let words = code[budget.pc_start as usize..budget.pc_end as usize]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|word| u32::from_le_bytes(*word))
            .collect::<Vec<_>>();
        assert_eq!(words.last(), Some(&Isa::C10.encode_return()), "{name}");
        let sp_adjustment = words.len() - 2;
        assert_eq!(
            instruction::wide::opcode(words[sp_adjustment]),
            instruction::wide::arithmetic::ADDI
        );
        let restores = words[..sp_adjustment]
            .iter()
            .rev()
            .take_while(|word| {
                instruction::wide::opcode(**word) == instruction::wide::memory::LOAD64
            })
            .count();
        assert!(restores >= 2, "{name} shares saved-register restores");
        let restore_start = sp_adjustment - restores;
        let publishes_result_count = |word| {
            instruction::wide::opcode(word) == instruction::wide::memory::LDI64
                && Isa::C10.rd(word) == 11
        };
        let is_jump = |word| {
            instruction::wide::opcode(word) == instruction::wide::control::JAL
                && Isa::C10.rd(word) == 0
        };
        let last = words[restore_start - 1];
        let return_jumps = words[..restore_start]
            .windows(2)
            .enumerate()
            .filter(|(at, pair)| {
                publishes_result_count(pair[0])
                    && is_jump(pair[1])
                    && (at + 1).checked_add_signed(Isa::C10.jal_offset(pair[1]) as isize)
                        == Some(restore_start)
            })
            .map(|(at, _)| at + 1)
            .collect::<Vec<_>>();
        if name == "min_quantity" {
            let pc = |word: usize| budget.pc_start + 4 * word as u64;
            let restore_pc = pc(restore_start);
            assert_eq!(return_jumps.len(), 1);
            for (word, expected) in [
                (return_jumps[0], "return left;"),
                (restore_start - 1, "return right;"),
            ] {
                let statement = after
                    .report
                    .statement_map
                    .iter()
                    .find(|entry| entry.pc_start <= pc(word) && pc(word) < entry.pc_end)
                    .expect("each source return owns its final emitted word");
                assert_eq!(statement.function_name, name);
                let span = &statement.source;
                assert_eq!(
                    &source[span.byte_start as usize..span.byte_end as usize],
                    expected
                );
            }
            // Multiple returns share the restores. Their instructions have function provenance.
            assert!(after.report.statement_map.iter().all(|statement| {
                statement.pc_end <= restore_pc || statement.pc_start >= budget.pc_end
            }));
            let symbolized = after.report.symbolized_source_map();
            let restore = symbolized
                .iter()
                .find(|entry| entry.pc_start == restore_pc && entry.pc_end == budget.pc_end)
                .expect("generated restore through JALR has one function source range");
            assert_eq!(restore.function_name, name);
            assert_eq!(Some(&restore.source), budget.source.as_ref());
            let next_callable = after
                .contract_interface
                .callables
                .iter()
                .map(|callable| callable.entry_pc)
                .filter(|&start| start > budget.pc_start)
                .min();
            assert_eq!(next_callable, Some(budget.pc_end));
        }
        if name == "native_range_governor_tick" {
            // The final block jumps back into the loop. No return can fall through it.
            assert!(is_jump(last) && Isa::C10.jal_offset(last) < 0);
            assert_eq!(
                return_jumps.len(),
                3,
                "{name} must keep all three return jumps"
            );
        } else {
            assert!(
                publishes_result_count(last),
                "{name} final return falls through"
            );
            assert!(
                !return_jumps.is_empty(),
                "{name} earlier return must jump to the restore"
            );
        }
    }
    eprintln!(
        "dlmm_frame_emission before_bytes={} after_bytes={} saved_bytes={} before_code={} after_code={} before_cntr={} after_cntr={} before_ltlb={} after_ltlb={} before_hash={} after_hash={}",
        before.artifact.len(),
        after.artifact.len(),
        before.artifact.len() - after.artifact.len(),
        before.artifact.len() - old.code_offset,
        after.artifact.len() - new.code_offset,
        before.contract_interface.encode_section().len(),
        after.contract_interface.encode_section().len(),
        old.code_offset - old.header_len - before.contract_interface.encode_section().len(),
        new.code_offset - new.header_len - after.contract_interface.encode_section().len(),
        before.report.artifact_hash,
        after.report.artifact_hash
    );
}

#[test]
fn shared_epilogue_labels_preserve_return_roots_and_refuse_label_overflow() {
    let mut function = ir::Function {
        name: "same_return_restore".to_owned(),
        params: Vec::new(),
        blocks: [3, 7]
            .map(|label| ir::BasicBlock {
                label: ir::Label(label),
                instrs: Vec::new(),
                terminator: Terminator::Return(None),
            })
            .into(),
        entry: ir::Label(3),
        location: crate::ast::SourceLocation { line: 1, column: 1 },
    };
    assert_eq!(shared_epilogue_label(&function, 2), Some(8));
    assert_eq!(shared_epilogue_label(&function, 1), None);
    assert_eq!(
        with_scalar_frame_emission(|| shared_epilogue_label(&function, 2)),
        None
    );
    function.blocks[1].label = ir::Label(usize::MAX);
    assert_eq!(shared_epilogue_label(&function, 2), None);
    function.blocks[1].terminator = Terminator::Jump(ir::Label(3));
    assert_eq!(shared_epilogue_label(&function, 2), None);
}
