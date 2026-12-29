#[test]
fn lower_get_or_on_state_map_reads_without_writing() {
    let src = "state StateMap<int, int> balances; fn f() -> int { return balances.get_or(key: 1, default: 7); }";
    let prog = parse(src).unwrap();
    let typed = analyze(&prog).unwrap();
    let ir = lower(&typed).expect("lower");
    let f = &ir.functions[0];
    let mut state_gets = 0;
    let mut state_sets = 0;
    for bb in &f.blocks {
        for instr in &bb.instrs {
            match instr {
                Instr::StateGet { .. } => state_gets += 1,
                Instr::StateSet { .. } => state_sets += 1,
                _ => {}
            }
        }
    }
    assert!(
        state_gets >= 1,
        "expected get_or durable path to read state"
    );
    assert_eq!(state_sets, 0, "get_or must not mutate durable state");
}

#[test]
fn scalar_state_map_get_reuses_presence_blob() {
    let src = "state StateMap<int, int> balances; fn f() { let _value = balances.get(1); }";
    let typed = analyze(&parse(src).expect("parse StateMap.get")).expect("analyze");
    let ir = lower(&typed).expect("lower");
    let state_gets = ir.functions[0]
        .blocks
        .iter()
        .flat_map(|block| &block.instrs)
        .filter(|instruction| matches!(instruction, Instr::StateGet { .. }))
        .count();
    assert_eq!(state_gets, 1, "presence and scalar value share one read");
}

#[test]
fn scalar_state_map_remove_reads_and_deletes_once() {
    let src = "state StateMap<int, int> balances; fn f() { let _value = balances.remove(1); }";
    let typed = analyze(&parse(src).expect("parse StateMap.remove")).expect("analyze");
    let ir = lower(&typed).expect("lower");
    let instructions = ir.functions[0]
        .blocks
        .iter()
        .flat_map(|block| &block.instrs)
        .collect::<Vec<_>>();
    assert_eq!(
        instructions
            .iter()
            .filter(|instruction| matches!(instruction, Instr::StateGet { .. }))
            .count(),
        1
    );
    assert_eq!(
        instructions
            .iter()
            .filter(|instruction| matches!(instruction, Instr::StateDel { .. }))
            .count(),
        1
    );
}

#[test]
fn lower_state_struct_ident_decodes_one_schema_bound_record() {
    let src = include_str!(
        "../../test_sources/lower_state_struct_ident_decodes_one_schema_bound_record_1.ko"
    );
    let prog = parse(src).unwrap();
    let typed = analyze(&prog).unwrap();
    let ir = lower(&typed).expect("lower");
    let main_fn = ir.functions.iter().find(|f| f.name == "main").unwrap();

    let mut saw_tuple_pack = false;
    let mut root_paths = Vec::new();
    let mut saw_legacy_name_root = false;
    let mut saw_aggregate_decode = false;
    let mut state_get_paths = Vec::new();

    for bb in &main_fn.blocks {
        for instr in &bb.instrs {
            match instr {
                Instr::TuplePack { .. } => saw_tuple_pack = true,
                Instr::DataRef {
                    dest,
                    kind: DataRefKind::NoritoBytes,
                    value,
                    ..
                } => {
                    if let Some(encoded) = value
                        .strip_prefix("0x")
                        .and_then(|raw| hex::decode(raw).ok())
                        && let Ok(path) =
                            ivm_abi::codec::decode_canonical_norito::<StatePath>(&encoded)
                        && path.as_ref() == "ledger"
                    {
                        root_paths.push(*dest);
                    }
                }
                Instr::DataRef {
                    kind: DataRefKind::Name,
                    value,
                    ..
                } if value == "ledger" => saw_legacy_name_root = true,
                Instr::DirectHelperSyscall { syscall, .. }
                    if *syscall == ivm_abi::syscalls::SYSCALL_STATE_VALUE_DECODE =>
                {
                    saw_aggregate_decode = true;
                }
                Instr::StateGet { path, .. } => state_get_paths.push(*path),
                _ => {}
            }
        }
    }

    assert!(
        saw_tuple_pack,
        "expected TuplePack when reconstructing struct state"
    );
    assert!(
        !saw_legacy_name_root,
        "durable ledger root must not use the retired Name transport"
    );
    assert_eq!(
        root_paths.len(),
        1,
        "durable ledger root must have one canonical NoritoBytes(StatePath) literal"
    );
    assert_eq!(
        state_get_paths, root_paths,
        "the one durable read must consume the canonical ledger StatePath"
    );
    assert!(saw_aggregate_decode, "missing aggregate state decoder");
    assert_eq!(
        state_get_paths.len(),
        1,
        "aggregate state must be read exactly once"
    );
}

#[test]
fn named_struct_literal_lowers_in_declaration_order() {
    let program = parse(include_str!(
        "../../test_sources/named_struct_literal_lowers_in_declaration_order_1.ko"
    ))
    .expect("parse named struct literal");
    let typed = analyze(&program).expect("analyze named struct literal");
    let lowered = lower(&typed).expect("lower named struct literal");
    let main = lowered
        .functions
        .iter()
        .find(|function| function.name == "main")
        .expect("main function");
    let constants = main
        .blocks
        .iter()
        .flat_map(|block| &block.instrs)
        .filter_map(|instruction| match instruction {
            Instr::DataRef {
                dest,
                kind: DataRefKind::Int,
                value,
            } => Some((*dest, value.as_str())),
            _ => None,
        })
        .collect::<HashMap<_, _>>();
    let items = main
        .blocks
        .iter()
        .flat_map(|block| &block.instrs)
        .find_map(|instruction| match instruction {
            Instr::TuplePack { items, .. } if items.len() == 2 => Some(items),
            _ => None,
        })
        .expect("struct TuplePack");
    assert_eq!(constants.get(&items[0]), Some(&"1"));
    assert_eq!(constants.get(&items[1]), Some(&"2"));
}

#[test]
fn named_struct_literal_evaluates_fields_in_source_order_before_layout() {
    let program = parse(include_str!(
        "../../test_sources/named_struct_literal_evaluates_fields_in_source_order_before_layout_1.ko"
    ))
    .expect("parse effectful named struct literal");
    let lowered = lower(&analyze(&program).expect("analyze named struct effects"))
        .expect("lower named struct effects");
    let main = lowered
        .functions
        .iter()
        .find(|function| function.name == "main")
        .expect("main function");
    let calls = main
        .blocks
        .iter()
        .flat_map(|block| block.instrs.iter())
        .filter_map(|instruction| match instruction {
            Instr::Call { callee, dest, .. } => Some((callee.as_str(), *dest)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        calls.iter().map(|(callee, _)| *callee).collect::<Vec<_>>(),
        ["second", "first"]
    );
    let packed = main
        .blocks
        .iter()
        .flat_map(|block| block.instrs.iter())
        .find_map(|instruction| match instruction {
            Instr::TuplePack { items, .. } if items.len() == 2 => Some(items),
            _ => None,
        })
        .expect("struct TuplePack");
    assert_eq!(packed, &[calls[1].1.unwrap(), calls[0].1.unwrap()]);
}

#[test]
fn lower_state_struct_assignment_encodes_and_writes_once() {
    let src =
        include_str!("../../test_sources/lower_state_struct_assignment_encodes_and_writes_once_1.ko");
    let prog = parse(src).unwrap();
    let typed = analyze(&prog).unwrap();
    let ir = lower(&typed).expect("lower");
    let main_fn = ir.functions.iter().find(|f| f.name == "main").unwrap();

    let mut root_paths = Vec::new();
    let mut saw_legacy_name_root = false;
    let mut state_set_paths = Vec::new();
    let mut tuple_gets = 0;
    let mut aggregate_encodes = 0;

    for bb in &main_fn.blocks {
        for instr in &bb.instrs {
            match instr {
                Instr::DataRef {
                    dest,
                    kind: DataRefKind::NoritoBytes,
                    value,
                    ..
                } => {
                    if let Some(encoded) = value
                        .strip_prefix("0x")
                        .and_then(|raw| hex::decode(raw).ok())
                        && let Ok(path) =
                            ivm_abi::codec::decode_canonical_norito::<StatePath>(&encoded)
                        && path.as_ref() == "ledger"
                    {
                        root_paths.push(*dest);
                    }
                }
                Instr::DataRef {
                    kind: DataRefKind::Name,
                    value,
                    ..
                } if value == "ledger" => saw_legacy_name_root = true,
                Instr::StateSet { path, .. } => state_set_paths.push(*path),
                Instr::TupleGet { .. } => tuple_gets += 1,
                Instr::StateValueEncode { .. } => aggregate_encodes += 1,
                _ => {}
            }
        }
    }

    assert_eq!(
        root_paths.len(),
        1,
        "durable ledger root must have one canonical NoritoBytes(StatePath) literal"
    );
    assert!(
        !saw_legacy_name_root,
        "durable ledger root must not use the retired Name transport"
    );
    assert_eq!(
        state_set_paths, root_paths,
        "the one durable write must consume the canonical ledger StatePath"
    );
    assert_eq!(
        state_set_paths.len(),
        1,
        "aggregate state must be written exactly once"
    );
    assert_eq!(aggregate_encodes, 1, "aggregate state must be encoded once");
    assert!(
        tuple_gets >= 2,
        "expected tuple extraction for the canonical aggregate record"
    );
}

#[test]
fn aggregate_state_map_entry_uses_one_read_and_one_write() {
    let src =
        include_str!("../../test_sources/aggregate_state_map_entry_uses_one_read_and_one_write_1.ko");
    let prog = parse(src).unwrap();
    let typed = analyze(&prog).unwrap();
    let ir = lower(&typed).expect("lower");
    let main_fn = ir.functions.iter().find(|f| f.name == "main").unwrap();

    let mut state_gets = 0;
    let mut state_sets = 0;
    let mut aggregate_encodes = 0;
    let mut aggregate_decodes = 0;
    let mut child_paths = Vec::new();

    for bb in &main_fn.blocks {
        for instr in &bb.instrs {
            match instr {
                Instr::DataRef {
                    kind: DataRefKind::Name,
                    value,
                    ..
                } if value.contains('#') || value.contains("ledgers_") => {
                    child_paths.push(value.clone());
                }
                Instr::StateGet { .. } => state_gets += 1,
                Instr::StateSet { .. } => state_sets += 1,
                Instr::StateValueEncode { .. } => aggregate_encodes += 1,
                Instr::DirectHelperSyscall { syscall, .. }
                    if *syscall == ivm_abi::syscalls::SYSCALL_STATE_VALUE_DECODE =>
                {
                    aggregate_decodes += 1;
                }
                _ => {}
            }
        }
    }

    assert_eq!(state_sets, 1, "StateMap aggregate must use one host write");
    assert_eq!(state_gets, 1, "StateMap aggregate must use one host read");
    assert_eq!(aggregate_encodes, 1);
    assert_eq!(aggregate_decodes, 1);
    assert!(
        child_paths.is_empty(),
        "unexpected child paths: {child_paths:?}"
    );
}

#[test]
fn aggregate_unwrap_or_lowers_one_eager_fallback_call() {
    let source =
        include_str!("../../test_sources/aggregate_unwrap_or_lowers_one_eager_fallback_call_1.ko");
    let program = parse(source).expect("parse mixed aggregate unwrap_or");
    let typed = analyze(&program).expect("analyze mixed aggregate unwrap_or");
    let lowered = lower(&typed).expect("lower mixed aggregate unwrap_or");
    let main = lowered
        .functions
        .iter()
        .find(|function| function.name == "main")
        .expect("main function");
    let fallback_calls = main
        .blocks
        .iter()
        .flat_map(|block| &block.instrs)
        .filter(|instruction| {
            matches!(
                instruction,
                Instr::CallMulti { callee, .. } if callee == "observed_fallback"
            )
        })
        .count();
    assert_eq!(
        fallback_calls, 1,
        "eager unwrap_or must evaluate an effectful fallback exactly once"
    );
}

#[test]
fn tuple_binding_projects_one_captured_call_result() {
    let source =
        include_str!("../../test_sources/tuple_binding_projects_one_captured_call_result_1.ko");
    let program = parse(source).expect("parse tuple call binding");
    let typed = analyze(&program).expect("analyze tuple call binding");
    let lowered = lower(&typed).expect("lower tuple call binding");
    let main = lowered
        .functions
        .iter()
        .find(|function| function.name == "main")
        .expect("main function");
    let calls = main
        .blocks
        .iter()
        .flat_map(|block| &block.instrs)
        .filter(|instruction| {
            matches!(
                instruction,
                Instr::CallMulti { callee, .. } if callee == "observed_pair"
            )
        })
        .count();
    assert_eq!(
        calls, 1,
        "tuple field bindings must project one captured call result"
    );
}

#[test]
fn tuple_destructuring_projects_one_captured_call_result() {
    let source =
        include_str!("../../test_sources/tuple_destructuring_projects_one_captured_call_result_1.ko");
    let program = parse(source).expect("parse tuple destructuring call");
    let typed = analyze(&program).expect("analyze tuple destructuring call");
    let lowered = lower(&typed).expect("lower tuple destructuring call");
    let main = lowered
        .functions
        .iter()
        .find(|function| function.name == "main")
        .expect("main function");
    let calls = main
        .blocks
        .iter()
        .flat_map(|block| &block.instrs)
        .filter(|instruction| {
            matches!(
                instruction,
                Instr::CallMulti { callee, .. } if callee == "observed_pair"
            )
        })
        .count();
    assert_eq!(
        calls, 1,
        "tuple destructuring must project one captured call result"
    );
}

#[test]
fn nested_struct_binding_projects_one_captured_call_result() {
    let source = include_str!(
        "../../test_sources/nested_struct_binding_projects_one_captured_call_result_1.ko"
    );
    let program = parse(source).expect("parse nested struct call binding");
    let typed = analyze(&program).expect("analyze nested struct call binding");
    let lowered = lower(&typed).expect("lower nested struct call binding");
    let main = lowered
        .functions
        .iter()
        .find(|function| function.name == "main")
        .expect("main function");
    let calls = main
        .blocks
        .iter()
        .flat_map(|block| &block.instrs)
        .filter(|instruction| {
            matches!(
                instruction,
                Instr::CallMulti { callee, .. } if callee == "observed_outer"
            )
        })
        .count();
    assert_eq!(
        calls, 1,
        "nested struct fields must project one captured call result"
    );
}

#[test]
fn scalar_state_read_after_write_reuses_the_live_value() {
    let src =
        include_str!("../../test_sources/scalar_state_read_after_write_reuses_the_live_value_1.ko");
    let prog = parse(src).expect("parse scalar state root");
    let typed = analyze(&prog).expect("analyze scalar state root");
    let ir = lower(&typed).expect("lower scalar state root");
    let main_fn = ir.functions.iter().find(|f| f.name == "main").unwrap();

    let encodes = main_fn
        .blocks
        .iter()
        .flat_map(|block| &block.instrs)
        .filter(|instr| matches!(instr, Instr::StateValueEncode { .. }))
        .count();
    let decodes = main_fn
        .blocks
        .iter()
        .flat_map(|block| &block.instrs)
        .filter(|instr| {
            matches!(
                instr,
                Instr::DirectHelperSyscall { syscall, .. }
                    if *syscall == ivm_abi::syscalls::SYSCALL_STATE_VALUE_DECODE
            )
        })
        .count();
    assert_eq!(encodes, 1, "scalar root must be encoded exactly once");
    assert_eq!(
        decodes, 0,
        "a scalar read immediately after its write must reuse the live value"
    );
}

#[test]
fn missing_aggregate_map_entry_branches_before_typed_decode() {
    let src = include_str!(
        "../../test_sources/missing_aggregate_map_entry_branches_before_typed_decode_1.ko"
    );
    let prog = parse(src).expect("parse aggregate map read");
    let typed = analyze(&prog).expect("analyze aggregate map read");
    let ir = lower(&typed).expect("lower aggregate map read");
    let main_fn = ir.functions.iter().find(|f| f.name == "main").unwrap();

    let decode_block = main_fn
        .blocks
        .iter()
        .find(|block| {
            block.instrs.iter().any(|instr| {
                matches!(
                    instr,
                    Instr::DirectHelperSyscall { syscall, .. }
                        if *syscall == ivm_abi::syscalls::SYSCALL_STATE_VALUE_DECODE
                )
            })
        })
        .expect("present branch must decode the typed record");
    let presence_branch = main_fn
        .blocks
        .iter()
        .find_map(|block| match &block.terminator {
            Terminator::Branch {
                then_bb, else_bb, ..
            } if *then_bb == decode_block.label => Some((*then_bb, *else_bb)),
            _ => None,
        })
        .expect("typed decode must be guarded by presence");
    assert_ne!(presence_branch.0, presence_branch.1);
    let absent = main_fn
        .blocks
        .iter()
        .find(|block| block.label == presence_branch.1)
        .expect("absent branch");
    assert!(
        absent.instrs.iter().all(|instr| !matches!(
            instr,
            Instr::DirectHelperSyscall { syscall, .. }
                if *syscall == ivm_abi::syscalls::SYSCALL_STATE_VALUE_DECODE
        )),
        "missing entries must never be passed to the typed decoder"
    );
}

#[test]
fn bytes_state_map_uses_the_schema_bound_record_codec() {
    let source =
        include_str!("../../test_sources/bytes_state_map_uses_the_schema_bound_record_codec_1.ko");
    let program = parse(source).expect("parse bytes state map");
    let typed = analyze(&program).expect("analyze bytes state map");
    let ir = lower(&typed).expect("lower bytes state map");
    let main = ir
        .functions
        .iter()
        .find(|function| function.name == "main")
        .expect("main function");

    let encodes = main
        .blocks
        .iter()
        .flat_map(|block| &block.instrs)
        .filter(|instruction| matches!(instruction, Instr::StateValueEncode { .. }))
        .count();
    let decodes = main
        .blocks
        .iter()
        .flat_map(|block| &block.instrs)
        .filter(|instruction| {
            matches!(
                instruction,
                Instr::DirectHelperSyscall { syscall, .. }
                    if *syscall == ivm_abi::syscalls::SYSCALL_STATE_VALUE_DECODE
            )
        })
        .count();
    assert_eq!(encodes, 1, "bytes map writes must use the typed codec");
    assert_eq!(decodes, 1, "bytes map reads must use the typed codec");
}

#[test]
fn checked_integer_constants_fold_without_wrapping() {
    const MAXIMUM: &str = "6703903964971298549787012499102923063739682910296196688861780721860882015036773488400937149083451713845015929093243025426876941405973284973216824503042047";
    let safe = parse(&format!(
        "fn main() -> int {{ return ({MAXIMUM} - 1) + 1; }}"
    ))
    .expect("parse safe constant expression");
    let safe = lower(&analyze(&safe).expect("analyze safe constant expression"))
        .expect("lower safe constant expression");
    assert!(safe.functions[0].blocks.iter().any(|block| {
        block.instrs.iter().any(|instr| {
            matches!(
                instr,
                Instr::DataRef {
                    kind: DataRefKind::Int,
                    value,
                    ..
                } if value == MAXIMUM
            )
        })
    }));

    let overflow = parse(&format!("fn main() -> int {{ return {MAXIMUM} + 1; }}"))
        .expect("parse overflowing constant expression");
    let error = analyze(&overflow).expect_err("constant overflow must not wrap");
    assert!(error.code == "E_INT_OVERFLOW", "unexpected error: {error}");
}

#[test]
fn exact_decimal_constants_fold_and_invalid_arithmetic_is_diagnosed() {
    let safe =
        parse("fn main() -> decimal { return 1.0 / 8.0; }").expect("parse exact decimal constant");
    let safe = lower(&analyze(&safe).expect("analyze exact decimal constant"))
        .expect("lower exact decimal constant");
    assert!(safe.functions[0].blocks.iter().any(|block| {
        block.instrs.iter().any(|instruction| {
            matches!(
                instruction,
                Instr::DataRef {
                    kind: DataRefKind::Decimal,
                    value,
                    ..
                } if value == "0.125"
            )
        })
    }));

    for (source, code) in [
        (
            "fn main() -> quantity { return 1 - 2; }",
            "E_QUANTITY_UNDERFLOW",
        ),
        (
            "fn main() -> decimal { return 1.0 / 3.0; }",
            "E_REPEATING_DECIMAL",
        ),
    ] {
        let program = parse(source).expect("parse invalid constant numeric arithmetic");
        let error = analyze(&program)
            .expect_err("invalid constant numeric arithmetic must fail semantic checking");
        assert_eq!(error.code, code);
    }
}

#[test]
fn rounded_numeric_division_is_constant_folded_or_one_numeric_round_instruction() {
    let dynamic = parse(
        "fn rounded(quantity value, decimal divisor, int scale) -> quantity { \
                return value.div_round( \
                    divisor: divisor, \
                    scale: scale, \
                    mode: Rounding::nearest_even, \
                ); \
            }",
    )
    .expect("parse dynamic rounded quantity division");
    let dynamic = lower(&analyze(&dynamic).expect("analyze rounded quantity division"))
        .expect("lower rounded quantity division");
    let calls = dynamic.functions[0]
        .blocks
        .iter()
        .flat_map(|block| &block.instrs)
        .filter(|instruction| {
            matches!(
                instruction,
                Instr::NumericRound {
                    op: NumericRoundOp::QuantityDiv,
                    ..
                }
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(calls.len(), 1);

    let folded = parse(
        "fn rounded() -> decimal { \
                return 1.0.div_round( \
                    divisor: 8.0, \
                    scale: 2, \
                    mode: Rounding::nearest_even, \
                ); \
            }",
    )
    .expect("parse constant rounded decimal division");
    let folded = lower(&analyze(&folded).expect("analyze constant rounded decimal division"))
        .expect("lower constant rounded decimal division");
    assert!(folded.functions[0].blocks.iter().any(|block| {
        block.instrs.iter().any(|instruction| {
            matches!(
                instruction,
                Instr::DataRef {
                    kind: DataRefKind::Decimal,
                    value,
                    ..
                } if value == "0.12"
            )
        })
    }));
    assert!(folded.functions[0].blocks.iter().all(|block| {
        block
            .instrs
            .iter()
            .all(|instruction| !matches!(instruction, Instr::NumericRound { .. }))
    }));
}

#[test]
fn wrapping_builtins_have_distinct_ir() {
    let program = parse(include_str!(
        "../../test_sources/wrapping_builtins_have_distinct_ir_1.ko"
    ))
    .expect("parse wrapping builtins");
    let program = lower(&analyze(&program).expect("analyze wrapping builtins"))
        .expect("lower wrapping builtins");
    let instructions = program.functions[0]
        .blocks
        .iter()
        .flat_map(|block| block.instrs.iter())
        .collect::<Vec<_>>();
    assert_eq!(
        instructions
            .iter()
            .filter(|instr| matches!(instr, Instr::WrappingBinary { .. }))
            .count(),
        3
    );
    assert_eq!(
        instructions
            .iter()
            .filter(|instr| matches!(instr, Instr::WrappingNeg { .. }))
            .count(),
        1
    );
}
