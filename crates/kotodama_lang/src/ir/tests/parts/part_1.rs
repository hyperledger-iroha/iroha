use super::*;
use crate::{parser::parse_test_fragment as parse, semantic::analyze};

#[test]
fn malformed_typed_member_access_fails_closed_during_lowering() {
    let mut context = LowerCtx::new(Type::Unit, 64, HashMap::new(), HashMap::new());
    let entry = context.new_label();
    context.start_block(entry);
    let malformed = TypedExpr {
        expr: semantic::ExprKind::Member {
            object: Box::new(TypedExpr {
                expr: semantic::ExprKind::Bool(true),
                ty: Type::Bool,
            }),
            field: "missing".to_owned(),
        },
        ty: Type::Int,
    };

    let _sentinel = lower_expr(&mut context, &malformed, &mut HashMap::new());

    assert_eq!(
        context.error.as_deref(),
        Some("typed member `missing` has no Kotodama V1 lowering for `bool`")
    );
}

#[test]
fn source_int_and_internal_scalar_have_an_explicit_ir_boundary() {
    let mut context = LowerCtx::new(Type::Unit, 64, HashMap::new(), HashMap::new());
    let entry = context.new_label();
    context.start_block(entry);
    let scalar = emit_i64_const(&mut context, 17);
    let source_int = emit_int_from_i64(&mut context, scalar);
    context.finish_current(Terminator::Return(Some(source_int)));

    assert!(matches!(
        context.blocks[0].instrs.as_slice(),
        [
            Instr::Const {
                dest: actual_scalar,
                value: 17,
            },
            Instr::IntFromI64 {
                dest: actual_source,
                value,
            },
        ] if *actual_scalar == scalar && *actual_source == source_int && *value == scalar
    ));

    let mut context = LowerCtx::new(Type::Unit, 64, HashMap::new(), HashMap::new());
    let entry = context.new_label();
    context.start_block(entry);
    let scalar = emit_i64_const(&mut context, -1);
    let source_int = emit_int_from_u64(&mut context, scalar);
    context.finish_current(Terminator::Return(Some(source_int)));
    assert!(matches!(
        context.blocks[0].instrs.last(),
        Some(Instr::IntFromU64 { dest, value })
            if *dest == source_int && *value == scalar
    ));
}

#[test]
fn contextually_typed_integer_quantity_literal_lowers_as_quantity_data() {
    let program = parse("seiyaku QuantityLiteral { view fn amount() -> quantity { return 1; } }")
        .expect("parse quantity literal contract");
    let typed = analyze(&program).expect("analyze contextual quantity literal");
    let lowered = lower(&typed).expect("lower contextual quantity literal");
    let amount = lowered
        .functions
        .iter()
        .find(|function| function.name == "amount")
        .expect("lowered amount function");
    let data_refs = amount
        .blocks
        .iter()
        .flat_map(|block| &block.instrs)
        .filter_map(|instruction| match instruction {
            Instr::DataRef { kind, value, .. } => Some((*kind, value.as_str())),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert!(
        data_refs.contains(&(DataRefKind::Quantity, "1")),
        "contextual integer must use the canonical quantity pointer kind: {data_refs:?}"
    );
    assert!(!data_refs.contains(&(DataRefKind::Int, "1")));
}

#[test]
fn wide_numeric_state_keys_use_canonical_pointer_norito() {
    assert_eq!(key_codec_for_type(&Type::Bool), Some(KeyCodec::Int));
    for ty in [Type::Int, Type::Decimal, Type::Quantity] {
        assert_eq!(key_codec_for_type(&ty), Some(KeyCodec::Pointer));

        let mut context = LowerCtx::new(Type::Unit, 64, HashMap::new(), HashMap::new());
        let entry = context.new_label();
        context.start_block(entry);
        let blob = emit_i64_const(&mut context, 8);
        let decoded = decode_state_map_key(&mut context, blob, &ty)
            .expect("wide numeric state key must decode");
        context.finish_current(Terminator::Return(Some(decoded)));
        let expected_kind = pointer_kind_for_type(&ty).expect("numeric pointer kind");

        assert!(context.blocks[0].instrs.iter().any(|instruction| {
            matches!(
                instruction,
                Instr::PointerFromNorito {
                    dest,
                    blob: actual_blob,
                    kind,
                } if *dest == decoded && *actual_blob == blob && *kind == expected_kind
            )
        }));
        assert!(
            context.blocks[0]
                .instrs
                .iter()
                .all(|instruction| !matches!(instruction, Instr::DecodeInt { .. }))
        );
    }
}

#[test]
fn direct_syscall_lowering_is_exhaustively_registry_driven_and_fail_closed() {
    for (builtin, spec) in Builtin::registry() {
        let selected = std::panic::catch_unwind(|| direct_builtin_syscall(builtin));
        match spec.lowering {
            BuiltinLowering::DirectSyscall => {
                assert_eq!(
                    Some(selected.expect("direct builtin must select a syscall")),
                    spec.syscall
                );
            }
            BuiltinLowering::Instructions | BuiltinLowering::DerivedSyscalls => {
                assert!(
                    selected.is_err(),
                    "non-direct builtin {} selected an undeclared direct syscall",
                    spec.name
                );
            }
        }
    }
}

#[test]
fn lower_simple_function() {
    let src = "fn add(int a, int b) { let c = a + b; }";
    let prog = parse(src).unwrap();
    let typed = analyze(&prog).unwrap();
    let ir = lower(&typed).expect("lower");
    assert_eq!(ir.functions.len(), 1);
    let f = &ir.functions[0];
    assert_eq!(f.blocks.len(), 1); // only entry block
}

#[test]
fn named_calls_evaluate_in_source_order_and_permute_only_temp_references() {
    let src = include_str!(
        "../../test_sources/named_calls_evaluate_in_source_order_and_permute_only_temp_references_1.ko"
    );
    let typed = analyze(&parse(src).expect("parse named call")).expect("analyze named call");
    let ir = lower(&typed).expect("lower named call");
    let run = ir
        .functions
        .iter()
        .find(|function| function.name == "run")
        .expect("run function");

    let calls = run
        .blocks
        .iter()
        .flat_map(|block| block.instrs.iter())
        .filter_map(|instruction| match instruction {
            Instr::Call { callee, args, dest } => Some((callee.as_str(), args.as_slice(), *dest)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        calls
            .iter()
            .map(|(callee, _, _)| *callee)
            .collect::<Vec<_>>(),
        ["second", "first", "combine"]
    );
    let second = calls[0].2.expect("second returns a value");
    let first = calls[1].2.expect("first returns a value");
    assert_eq!(calls[2].1, [first, second]);
}

#[test]
fn named_list_intrinsic_evaluates_source_order_before_abi_slots() {
    let source = include_str!(
        "../../test_sources/named_list_intrinsic_evaluates_source_order_before_abi_slots_1.ko"
    );
    let lowered = lower(
        &analyze(&parse(source).expect("parse named List intrinsic"))
            .expect("analyze named List intrinsic"),
    )
    .expect("lower named List intrinsic");
    let mutate = lowered
        .functions
        .iter()
        .find(|function| function.name == "mutate")
        .expect("mutate function");
    let calls = mutate
        .blocks
        .iter()
        .flat_map(|block| block.instrs.iter())
        .filter_map(|instruction| match instruction {
            Instr::Call { callee, .. } => Some(callee.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(calls, ["replacement", "index"]);
}

#[test]
fn named_quantity_intrinsic_evaluates_dynamic_arguments_in_source_order() {
    let source = include_str!(
        "../../test_sources/named_quantity_intrinsic_evaluates_dynamic_arguments_in_source_order_1.ko"
    );
    let lowered = lower(
        &analyze(&parse(source).expect("parse named quantity intrinsic"))
            .expect("analyze named quantity intrinsic"),
    )
    .expect("lower named quantity intrinsic");
    let rounded = lowered
        .functions
        .iter()
        .find(|function| function.name == "rounded")
        .expect("rounded function");
    let calls = rounded
        .blocks
        .iter()
        .flat_map(|block| block.instrs.iter())
        .filter_map(|instruction| match instruction {
            Instr::Call { callee, .. } => Some(callee.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(calls, ["scale", "divisor"]);
}

#[test]
fn require_lowers_declared_error_code_into_abort_ir() {
    let src =
        include_str!("../../test_sources/require_lowers_declared_error_code_into_abort_ir_1.ko");
    let prog = parse(src).expect("parse error enum");
    let typed = analyze(&prog).expect("analyze stable require");
    let ir = lower(&typed).expect("lower stable require");
    let function = &ir.functions[0];
    let mut constants = HashMap::new();
    let mut abort_code = None;
    for block in &function.blocks {
        for instruction in &block.instrs {
            match instruction {
                Instr::Const { dest, value } => {
                    constants.insert(*dest, *value);
                }
                Instr::AbortIf { code, .. } => abort_code = Some(*code),
                _ => {}
            }
        }
    }
    let abort_code = abort_code.expect("require must lower to AbortIf");
    assert_eq!(constants.get(&abort_code), Some(&1001));
}

#[test]
fn test_mode_entrypoint_wrapper_checks_override_state_first() {
    let src = include_str!(
        "../../test_sources/test_mode_entrypoint_wrapper_checks_override_state_first_1.ko"
    );
    let prog = parse(src).expect("parse wrapper test");
    let typed = analyze(&prog).expect("analyze wrapper test");
    let ir = lower_with_cap_and_test_mode(&typed, 2, true).expect("lower wrapper test");
    let wrapper = ir
        .functions
        .iter()
        .find(|function| function.name == "run")
        .expect("wrapper function");

    let mut saw_override_key = false;
    let mut saw_state_get = false;
    let mut saw_get_trigger = false;
    for block in &wrapper.blocks {
        for instr in &block.instrs {
            match instr {
                Instr::DataRef {
                    kind: DataRefKind::NoritoBytes,
                    value,
                    ..
                } => {
                    if let Some(encoded) = value
                        .strip_prefix("0x")
                        .and_then(|raw| hex::decode(raw).ok())
                        && let Ok(decoded) =
                            ivm_abi::codec::decode_canonical_norito::<StatePath>(&encoded)
                    {
                        saw_override_key |= decoded.as_ref() == TEST_TRIGGER_EVENT_OVERRIDE_KEY;
                    }
                }
                Instr::StateGet { .. } => saw_state_get = true,
                Instr::GetTriggerEvent { .. } => saw_get_trigger = true,
                _ => {}
            }
        }
    }

    assert!(
        saw_override_key,
        "wrapper should materialize the override key"
    );
    assert!(saw_state_get, "wrapper should read the test override slot");
    assert!(
        saw_get_trigger,
        "wrapper should still fall back to host trigger input"
    );
}

#[test]
fn single_json_entrypoint_uses_the_same_one_shot_argument_record() {
    let src = include_str!(
        "../../test_sources/single_json_entrypoint_uses_the_same_one_shot_argument_record_1.ko"
    );
    let prog = parse(src).expect("parse single json entrypoint");
    let typed = analyze(&prog).expect("analyze single json entrypoint");
    let ir = lower_with_cap_and_test_mode(&typed, 2, false).expect("lower single json entrypoint");
    let wrapper = ir
        .functions
        .iter()
        .find(|function| function.name == "run")
        .expect("wrapper function");

    let mut saw_get_trigger = false;
    let mut record_decodes = 0;
    let mut json_field_getters = 0;
    for block in &wrapper.blocks {
        for instr in &block.instrs {
            match instr {
                Instr::GetTriggerEvent { .. } => saw_get_trigger = true,
                Instr::DirectHelperSyscall { syscall, .. }
                    if *syscall == ivm_abi::syscalls::SYSCALL_DECODE_ARGUMENT_RECORD =>
                {
                    record_decodes += 1;
                }
                Instr::JsonGetJson { .. } => json_field_getters += 1,
                _ => {}
            }
        }
    }

    assert!(saw_get_trigger, "wrapper should load the trigger payload");
    assert_eq!(record_decodes, 1, "Json must use the canonical record ABI");
    assert_eq!(
        json_field_getters, 0,
        "the wrapper must not decode the transport JSON per parameter"
    );
}

include!("../public_argument_record_abi.rs");

#[test]
fn nested_aggregate_returns_use_every_flattened_abi_word() {
    let src = include_str!(
        "../../test_sources/nested_aggregate_returns_use_every_flattened_abi_word_1.ko"
    );
    let program = parse(src).expect("parse nested aggregate return");
    let typed = analyze(&program).expect("analyze nested aggregate return");
    let ir = lower(&typed).expect("lower nested aggregate return");

    for name in ["make", "__entrypoint_impl__inspect"] {
        let function = ir
            .functions
            .iter()
            .find(|function| function.name == name)
            .unwrap_or_else(|| panic!("missing function `{name}`"));
        assert!(
            function
                .blocks
                .iter()
                .any(|block| matches!(&block.terminator, Terminator::Return(Some(_)))),
            "`{name}` must return one active-only sum handle"
        );
    }

    let wrapper = ir
        .functions
        .iter()
        .find(|function| function.name == "inspect")
        .expect("entrypoint wrapper");
    assert!(wrapper.blocks.iter().any(|block| {
        matches!(&block.terminator, Terminator::ReturnN(words) if words.len() == 1)
    }));

    let implementation = ir
        .functions
        .iter()
        .find(|function| function.name == "__entrypoint_impl__inspect")
        .expect("entrypoint implementation");
    assert!(implementation.blocks.iter().any(|block| {
        block.instrs.iter().any(|instruction| {
            matches!(
                instruction,
                Instr::CallMulti { callee, dests, .. }
                    if callee == "make" && dests.len() == 1
            )
        })
    }));
}

#[test]
fn inactive_sum_has_no_payload_construction_or_store() {
    let source =
        include_str!("../../test_sources/inactive_sum_has_no_payload_construction_or_store_1.ko");
    let program = parse(source).expect("parse active-only Option");
    let typed = analyze(&program).expect("analyze active-only Option");
    let ir = lower(&typed).expect("lower active-only Option");
    let implementation = ir
        .functions
        .iter()
        .find(|function| function.name == "inspect")
        .expect("view implementation");
    assert!(implementation.blocks.iter().all(|block| {
        block.instrs.iter().all(
            |instruction| !matches!(instruction, Instr::Call { callee, .. } if callee == "poison"),
        )
    }));
    let stores = implementation
        .blocks
        .iter()
        .flat_map(|block| &block.instrs)
        .filter_map(|instruction| match instruction {
            Instr::Store64Imm { imm, .. } => Some(*imm),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(stores, vec![0], "Option::none writes only its tag");
    assert!(
        implementation
            .blocks
            .iter()
            .any(|block| { matches!(&block.terminator, Terminator::Return(Some(_))) })
    );
}

#[test]
fn tail_expression_lowers_identically_to_explicit_return() {
    let tail = lower(
        &analyze(&parse("fn identity(int value) -> int { value }").expect("parse tail"))
            .expect("analyze tail"),
    )
    .expect("lower tail");
    let explicit = lower(
        &analyze(&parse("fn identity(int value) -> int { return value; }").expect("parse return"))
            .expect("analyze return"),
    )
    .expect("lower return");
    assert_eq!(
        tail.functions[0].blocks, explicit.functions[0].blocks,
        "tail-expression sugar must add no lowering IR"
    );
}

#[test]
fn exhaustive_match_reads_only_the_selected_sum_payload() {
    let source = include_str!(
        "../../test_sources/exhaustive_match_reads_only_the_selected_sum_payload_1.ko"
    );
    let lowered = lower(&analyze(&parse(source).expect("parse match")).expect("analyze match"))
        .expect("lower match");
    let instructions = lowered.functions[0]
        .blocks
        .iter()
        .flat_map(|block| &block.instrs)
        .collect::<Vec<_>>();
    assert_eq!(
        instructions
            .iter()
            .filter(|instruction| matches!(instruction, Instr::Load64Imm { imm: 0, .. }))
            .count(),
        1,
        "match reads the discriminant once"
    );
    assert_eq!(
        instructions
            .iter()
            .filter(|instruction| matches!(instruction, Instr::Load64Imm { imm: 8, .. }))
            .count(),
        1,
        "only the payload-bearing arm reads offset 8"
    );
}

#[test]
fn propagation_returns_original_error_handle_without_conversion() {
    let source = include_str!(
        "../../test_sources/propagation_returns_original_error_handle_without_conversion_1.ko"
    );
    let lowered =
        lower(&analyze(&parse(source).expect("parse propagation")).expect("analyze propagation"))
            .expect("lower propagation");
    let function = &lowered.functions[0];
    assert_eq!(
        function
            .blocks
            .iter()
            .filter(|block| matches!(block.terminator, Terminator::Return(Some(_))))
            .count(),
        2,
        "error and success paths return independently"
    );
    assert_eq!(
        function
            .blocks
            .iter()
            .flat_map(|block| &block.instrs)
            .filter(|instruction| matches!(instruction, Instr::Alloc { .. }))
            .count(),
        1,
        "the propagated error reuses its handle; only Result::ok allocates"
    );
}

#[test]
fn propagation_reallocates_failure_when_the_success_layout_changes() {
    fn memory_profile(function: &Function) -> (usize, usize, usize) {
        let instructions = function.blocks.iter().flat_map(|block| block.instrs.iter());
        instructions.fold((0, 0, 0), |mut counts, instruction| {
            match instruction {
                Instr::Alloc { .. } => counts.0 += 1,
                Instr::Load64Imm { .. } => counts.1 += 1,
                Instr::Store64Imm { .. } => counts.2 += 1,
                _ => {}
            }
            counts
        })
    }

    let propagated = include_str!(
        "../../test_sources/propagation_reallocates_failure_when_the_success_layout_changes_1.ko"
    );
    let explicit = include_str!(
        "../../test_sources/propagation_reallocates_failure_when_the_success_layout_changes_2.ko"
    );
    let propagated = lower(
        &analyze(&parse(propagated).expect("parse propagation")).expect("analyze propagation"),
    )
    .expect("lower propagation");
    let explicit = lower(
        &analyze(&parse(explicit).expect("parse explicit match")).expect("analyze explicit match"),
    )
    .expect("lower explicit match");

    assert_eq!(
        propagated.functions[0], explicit.functions[0],
        "postfix Result propagation and its canonical exhaustive match must share exact IR"
    );

    assert_eq!(
        memory_profile(&propagated.functions[0]),
        memory_profile(&explicit.functions[0]),
        "`?` must have the same allocation/load/store profile as the canonical explicit match"
    );
    assert_eq!(
        memory_profile(&propagated.functions[0]).0,
        2,
        "the widened error and success paths each allocate the destination layout once"
    );

    let option = include_str!(
        "../../test_sources/propagation_reallocates_failure_when_the_success_layout_changes_3.ko"
    );
    let explicit_option = include_str!(
        "../../test_sources/propagation_reallocates_failure_when_the_success_layout_changes_4.ko"
    );
    let option = lower(
        &analyze(&parse(option).expect("parse Option propagation"))
            .expect("analyze Option propagation"),
    )
    .expect("lower Option propagation");
    let explicit_option = lower(
        &analyze(&parse(explicit_option).expect("parse explicit Option match"))
            .expect("analyze explicit Option match"),
    )
    .expect("lower explicit Option match");
    assert_eq!(
        option.functions[0], explicit_option.functions[0],
        "postfix Option propagation and its canonical exhaustive match must share exact IR"
    );
    assert_eq!(
        memory_profile(&option.functions[0]).0,
        2,
        "a widened Option::none must reserve the destination layout"
    );
}

#[test]
fn typed_query_page_lowers_to_one_host_call_and_two_typed_handles() {
    let source = include_str!(
        "../../test_sources/typed_query_page_lowers_to_one_host_call_and_two_typed_handles_1.ko"
    );
    let lowered = lower(
        &analyze(&parse(source).expect("parse typed query page"))
            .expect("analyze typed query page"),
    )
    .expect("lower typed query page");
    let function = lowered
        .functions
        .iter()
        .find(|function| function.name == "page")
        .expect("page function");
    let pages = function
        .blocks
        .iter()
        .flat_map(|block| &block.instrs)
        .filter_map(|instruction| match instruction {
            Instr::CoreQueryPage {
                items_dest,
                next_offset_dest,
                entity,
                ..
            } => Some((*items_dest, *next_offset_dest, *entity)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(pages.len(), 1, "one source page performs one host query");
    assert_eq!(
        pages[0].2,
        ivm_abi::core_query::CoreQueryEntityTagV1::Account
    );
    assert!(function.blocks.iter().any(|block| {
        block.instrs.iter().any(|instruction| {
            matches!(
                instruction,
                Instr::TuplePack { items, .. }
                    if items.as_slice() == [pages[0].0, pages[0].1]
            )
        })
    }));
    assert!(
        function
            .blocks
            .iter()
            .any(|block| { matches!(block.terminator, Terminator::Return2(_, _)) })
    );

    let singular = lowered
        .functions
        .iter()
        .find(|function| function.name == "account")
        .expect("account function");
    assert_eq!(
        singular
            .blocks
            .iter()
            .flat_map(|block| &block.instrs)
            .filter(|instruction| {
                matches!(
                    instruction,
                    Instr::CoreQueryGet {
                        entity: ivm_abi::core_query::CoreQueryEntityTagV1::Account,
                        ..
                    }
                )
            })
            .count(),
        1,
        "one singular source query performs one typed host query"
    );
    assert!(
        singular
            .blocks
            .iter()
            .any(|block| { matches!(block.terminator, Terminator::Return(Some(_))) })
    );
}

#[test]
fn native_json_lowers_to_one_schema_bound_build_and_one_word_table() {
    let source = include_str!(
        "../../test_sources/native_json_lowers_to_one_schema_bound_build_and_one_word_table_1.ko"
    );
    let lowered =
        lower(&analyze(&parse(source).expect("parse native JSON")).expect("analyze native JSON"))
            .expect("lower native JSON");
    let function = lowered
        .functions
        .iter()
        .find(|function| function.name == "build")
        .expect("build function");
    let instructions = function
        .blocks
        .iter()
        .flat_map(|block| &block.instrs)
        .collect::<Vec<_>>();
    let builds = instructions
        .iter()
        .filter_map(|instruction| match instruction {
            Instr::DirectHelperSyscall {
                syscall,
                args,
                dest,
            } if *syscall == ivm_abi::syscalls::SYSCALL_JSON_BUILD => Some((*dest, args.clone())),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        builds.len(),
        1,
        "native JSON performs exactly one host build"
    );
    let [schema_ref, table, word_count] = builds[0].1.as_slice() else {
        panic!("JSON_BUILD must receive schema, word table, and word count");
    };
    let encoded_schema = instructions
        .iter()
        .find_map(|instruction| match instruction {
            Instr::DataRef {
                dest,
                kind: DataRefKind::NoritoBytes,
                value,
            } if dest == schema_ref => value.strip_prefix("0x"),
            _ => None,
        })
        .expect("static JSON construction schema");
    let schema_bytes = hex::decode(encoded_schema).expect("schema hex");
    let schema: ivm_abi::json::JsonConstructionSchemaV1 =
        norito::decode_from_bytes(&schema_bytes).expect("decode construction schema");
    assert!(schema.validate());
    assert_eq!(schema.word_count(), Some(6));
    assert!(matches!(
        &schema.nodes[0],
        ivm_abi::json::JsonConstructionNodeV1::Object { keys }
            if keys.iter().map(String::as_str).eq([
                "owner", "amount", "primary", "labels", "maybe"
            ])
    ));
    assert_eq!(
        instructions
            .iter()
            .filter(|instruction| {
                matches!(instruction, Instr::Store64Imm { base, .. } if base == table)
            })
            .count(),
        6,
        "every schema word is written once into one contiguous table"
    );
    assert!(instructions.iter().any(|instruction| {
        matches!(instruction, Instr::Const { dest, value: 6 } if dest == word_count)
    }));
    assert!(
        instructions
            .iter()
            .all(|instruction| !matches!(instruction, Instr::JsonObject { .. }))
    );
}

#[test]
fn list_layout_flattens_nested_sum_handles_to_one_word() {
    let nested = Type::List(
        Box::new(Type::Option(Box::new(Type::Result(
            Box::new(Type::Quantity),
            Box::new(Type::Bool),
        )))),
        64,
    );
    let (element, layout) = list_layout_for_type(&nested).expect("valid nested List layout");
    assert!(matches!(element, Type::Option(_)));
    assert_eq!(layout.capacity(), 64);
    assert_eq!(layout.element_words(), 1);
    assert_eq!(layout.allocation_bytes(), Ok((2 + 64) * 8));

    let enumerated = Type::List(Box::new(Type::Tuple(vec![Type::Int, Type::Quantity])), 4);
    let (_, layout) = list_layout_for_type(&enumerated).expect("pair List layout");
    assert_eq!(layout.element_words(), 2);
}

#[test]
fn list_len_and_enumerate_materialize_source_int_values() {
    let source = "fn indices() -> List<(int, int), 4> {\
                 let List<int, 4> values = [1, 2];\
                 let length = values.len();\
                 values.enumerate()\
             }";
    let lowered = lower(
        &analyze(&parse(source).expect("parse List scalar boundaries"))
            .expect("analyze List scalar boundaries"),
    )
    .expect("lower List scalar boundaries");
    let instructions = lowered.functions[0]
        .blocks
        .iter()
        .flat_map(|block| &block.instrs)
        .collect::<Vec<_>>();
    let materialized = instructions
        .iter()
        .filter_map(|instruction| match instruction {
            Instr::IntFromU64 { dest, value } => Some((*dest, *value)),
            _ => None,
        })
        .collect::<Vec<_>>();

    assert!(
        materialized.len() >= 2,
        "List.len and List.enumerate indices must each cross the scalar/int boundary"
    );
    assert!(instructions.iter().any(|instruction| {
        matches!(
            instruction,
            Instr::TuplePack { items, .. }
                if materialized.iter().any(|(source_int, _)| items.first() == Some(source_int))
        )
    }));
}

#[test]
fn list_get_converts_an_arbitrary_width_index_only_after_bounds_proof() {
    let source = "fn probe(List<int, 4> values, int index) -> Option<int> { values.get(index) }";
    let lowered = lower(
        &analyze(&parse(source).expect("parse List.get bounds proof"))
            .expect("analyze List.get bounds proof"),
    )
    .expect("lower List.get bounds proof");
    let function = &lowered.functions[0];
    let conversion_block = function
        .blocks
        .iter()
        .find(|block| {
            block
                .instrs
                .iter()
                .any(|instruction| matches!(instruction, Instr::IntTryToU64 { .. }))
        })
        .expect("successful List.get arm converts its proven index");
    let predecessor = function
        .blocks
        .iter()
        .find(|block| {
            matches!(
                block.terminator,
                Terminator::Branch { then_bb, .. } if then_bb == conversion_block.label
            )
        })
        .expect("bounds-check branch dominates scalar conversion");

    assert!(predecessor.instrs.iter().any(|instruction| {
        matches!(
            instruction,
            Instr::NumericCompare {
                op: BinaryOp::Ge,
                kind: WideNumericKind::Int,
                ..
            }
        )
    }));
    assert!(predecessor.instrs.iter().any(|instruction| {
        matches!(
            instruction,
            Instr::NumericCompare {
                op: BinaryOp::Lt,
                kind: WideNumericKind::Int,
                ..
            }
        )
    }));
    assert!(
        predecessor
            .instrs
            .iter()
            .all(|instruction| !matches!(instruction, Instr::IntTryToU64 { .. })),
        "out-of-range indices must reach Option::none without a narrowing fault"
    );
}

#[test]
fn scalar_protocol_arguments_use_checked_adaptive_int_conversion() {
    let source = include_str!(
        "../../test_sources/scalar_protocol_arguments_use_checked_adaptive_int_conversion_1.ko"
    );
    let lowered = lower(
        &analyze(&parse(source).expect("parse checked scalar boundaries"))
            .expect("analyze checked scalar boundaries"),
    )
    .expect("lower checked scalar boundaries");
    let instructions = lowered.functions[0]
        .blocks
        .iter()
        .flat_map(|block| &block.instrs)
        .collect::<Vec<_>>();
    let converted = instructions
        .iter()
        .filter_map(|instruction| match instruction {
            Instr::IntTryToU64 { dest, .. } => Some(*dest),
            _ => None,
        })
        .collect::<Vec<_>>();

    assert_eq!(converted.len(), 3);
    for scalar in instructions
        .iter()
        .filter_map(|instruction| match instruction {
            Instr::VerifySignature { scheme, .. } => Some(*scheme),
            Instr::Sm4CcmSeal {
                tag_len: Some(tag_len),
                ..
            } => Some(*tag_len),
            Instr::SetTriggerEnabled { enabled, .. } => Some(*enabled),
            _ => None,
        })
    {
        assert!(
            converted.contains(&scalar),
            "scalar protocol register must receive a checked u64 conversion"
        );
    }
}

#[test]
fn scalar_protocol_literals_outside_u64_fail_lowering() {
    for value in ["-1", "18446744073709551616"] {
        let source = format!(
            "fn verify(bytes payload) {{ let _ok = crypto::verify_signature(\
                    message: payload, signature: payload, public_key: payload, scheme: {value}); }}"
        );
        let typed = analyze(&parse(&source).expect("parse scalar boundary overflow"))
            .expect("analyze scalar boundary overflow");
        let error = lower(&typed).expect_err("out-of-range scalar argument must fail closed");
        assert!(
            error.contains("outside the unsigned 64-bit range required by this host boundary"),
            "unexpected error for {value}: {error}"
        );
    }
}

#[test]
fn state_map_int_keys_are_encoded_from_the_canonical_int_pointer() {
    let source =
        "state StateMap<int, int> balances; fn set(int key, int value) { balances[key] = value; }";
    let lowered = lower(
        &analyze(&parse(source).expect("parse numeric StateMap key"))
            .expect("analyze numeric StateMap key"),
    )
    .expect("lower numeric StateMap key");
    let instructions = lowered.functions[0]
        .blocks
        .iter()
        .flat_map(|block| &block.instrs)
        .collect::<Vec<_>>();
    let encoded_keys = instructions
        .iter()
        .filter_map(|instruction| match instruction {
            Instr::PointerToNorito { dest, value } => Some((*dest, *value)),
            _ => None,
        })
        .collect::<Vec<_>>();

    assert_eq!(
        encoded_keys.len(),
        1,
        "one canonical key encoding per access"
    );
    assert!(instructions.iter().any(|instruction| {
        matches!(
            instruction,
            Instr::PathMapKeyNorito { key_blob, .. }
                if *key_blob == encoded_keys[0].0
        )
    }));
    assert!(
        instructions
            .iter()
            .all(|instruction| !matches!(instruction, Instr::EncodeInt { .. })),
        "source int keys must not use the retired scalar/ASCII key codec"
    );
}

#[test]
fn scalar_state_paths_lower_to_framed_state_path_bytes() {
    let source =
        include_str!("../../test_sources/scalar_state_paths_lower_to_framed_state_path_bytes_1.ko");
    let lowered = lower(
        &analyze(&parse(source).expect("parse scalar durable state"))
            .expect("analyze scalar durable state"),
    )
    .expect("lower scalar durable state");
    let instructions = lowered
        .functions
        .iter()
        .find(|function| function.name == "read")
        .expect("read function")
        .blocks
        .iter()
        .flat_map(|block| &block.instrs)
        .collect::<Vec<_>>();
    let path = instructions
        .iter()
        .find_map(|instruction| match instruction {
            Instr::StateGet { path, .. } => Some(*path),
            _ => None,
        })
        .expect("scalar read must emit STATE_GET");
    let raw = instructions
        .iter()
        .find_map(|instruction| match instruction {
            Instr::DataRef {
                dest,
                kind: DataRefKind::NoritoBytes,
                value,
            } if *dest == path => Some(value),
            _ => None,
        })
        .expect("STATE_GET path must originate from NoritoBytes");
    let encoded = hex::decode(raw.strip_prefix("0x").expect("hex StatePath literal"))
        .expect("decode StatePath literal");
    let decoded: StatePath =
        ivm_abi::codec::decode_canonical_norito(&encoded).expect("decode StatePath");
    assert_eq!(decoded.as_ref(), "counter");
    assert!(instructions.iter().all(|instruction| {
        !matches!(
            instruction,
            Instr::DataRef {
                dest,
                kind: DataRefKind::Name,
                ..
            } if *dest == path
        )
    }));
}

#[test]
fn list_literal_and_comprehension_use_only_contiguous_ir_operations() {
    let source = include_str!(
        "../../test_sources/list_literal_and_comprehension_use_only_contiguous_ir_operations_1.ko"
    );
    let lowered = lower(
        &analyze(&parse(source).expect("parse List comprehension"))
            .expect("analyze List comprehension"),
    )
    .expect("lower List comprehension");
    let instructions = lowered.functions[0]
        .blocks
        .iter()
        .flat_map(|block| &block.instrs)
        .collect::<Vec<_>>();
    assert_eq!(
        instructions
            .iter()
            .filter(|instruction| matches!(instruction, Instr::Alloc { .. }))
            .count(),
        2,
        "literal and result each use one contiguous allocation"
    );
    assert!(
        instructions
            .iter()
            .any(|instruction| matches!(instruction, Instr::Load64 { .. }))
    );
    assert!(
        instructions
            .iter()
            .any(|instruction| matches!(instruction, Instr::Store64 { .. }))
    );
    assert!(instructions.iter().all(|instruction| {
        !matches!(instruction, Instr::Call { callee, .. } if callee.contains("list"))
    }));
}

#[test]
fn identity_comprehension_does_not_exceed_bounded_copy_baseline() {
    fn instruction_count(source: &str) -> usize {
        lower(&analyze(&parse(source).expect("parse bounded copy")).expect("analyze bounded copy"))
            .expect("lower bounded copy")
            .functions[0]
            .blocks
            .iter()
            .map(|block| block.instrs.len() + 1)
            .sum()
    }

    let comprehension = instruction_count(
        "fn copy() -> List<int, 4> { let List<int, 4> source = [1, 2]; [value for value in source] }",
    );
    let bounded_baseline = instruction_count(
        "fn copy() -> List<int, 4> { let List<int, 4> source = [1, 2]; source.take(4) }",
    );
    assert!(
        comprehension <= bounded_baseline,
        "identity List sugar emitted {comprehension} operations versus {bounded_baseline} for the bounded copy baseline"
    );
}

#[test]
fn every_list_method_lowers_without_runtime_helper_calls() {
    let source = include_str!(
        "../../test_sources/every_list_method_lowers_without_runtime_helper_calls_1.ko"
    );
    let lowered =
        lower(&analyze(&parse(source).expect("parse List methods")).expect("analyze List methods"))
            .expect("lower List methods");
    let instructions = lowered.functions[0]
        .blocks
        .iter()
        .flat_map(|block| &block.instrs)
        .collect::<Vec<_>>();
    assert!(instructions.iter().all(|instruction| {
        !matches!(instruction, Instr::Call { callee, .. } if callee.starts_with("__kotodama_list_"))
    }));
    assert!(
        instructions
            .iter()
            .any(|instruction| matches!(instruction, Instr::Alloc { .. }))
    );
    assert!(
        instructions
            .iter()
            .any(|instruction| matches!(instruction, Instr::Load64Imm { imm: 0, .. }))
    );
    assert!(
        instructions
            .iter()
            .any(|instruction| matches!(instruction, Instr::Store64Imm { imm: 0, .. }))
    );
}

#[test]
fn list_take_zero_lowers_to_a_bounded_empty_copy() {
    let source = "fn empty() -> List<int, 1> { let List<int, 4> values = [1, 2]; values.take(0) }";
    let lowered =
        lower(&analyze(&parse(source).expect("parse List.take(0)")).expect("analyze List.take(0)"))
            .expect("lower List.take(0)");
    let function = &lowered.functions[0];
    assert!(
        function
            .blocks
            .iter()
            .flat_map(|block| &block.instrs)
            .any(|instruction| matches!(instruction, Instr::Const { value: 0, .. })),
        "the zero limit must remain an explicit deterministic bound"
    );
    assert!(function.blocks.iter().all(|block| {
            block.instrs.iter().all(|instruction| {
                !matches!(instruction, Instr::Call { callee, .. } if callee.starts_with("__kotodama_list_"))
            })
        }));
}

#[test]
fn recursive_list_contains_dereferences_aggregate_handles() {
    let source = include_str!(
        "../../test_sources/recursive_list_contains_dereferences_aggregate_handles_1.ko"
    );
    let lowered = lower(
        &analyze(&parse(source).expect("parse recursive List.contains"))
            .expect("analyze recursive List.contains"),
    )
    .expect("lower recursive List.contains");
    let function = &lowered.functions[0];
    let instructions = function
        .blocks
        .iter()
        .flat_map(|block| &block.instrs)
        .collect::<Vec<_>>();

    assert!(
        instructions
            .iter()
            .all(|instruction| !matches!(instruction, Instr::PointerEq { .. })),
        "compiler-owned aggregate handles must never be compared by pointer identity"
    );
    assert!(
        instructions
            .iter()
            .filter(|instruction| matches!(instruction, Instr::Load64Imm { imm: 0, .. }))
            .count()
            >= 5,
        "nested List lengths and active sum tags must be loaded structurally"
    );
    assert!(
        instructions
            .iter()
            .any(|instruction| matches!(instruction, Instr::TupleGet { .. })),
        "struct and tuple fields must be compared structurally"
    );
    assert!(
        function
            .blocks
            .iter()
            .filter(|block| matches!(block.terminator, Terminator::Branch { .. }))
            .count()
            >= 6,
        "sum tags and nested List bounds must guard active payload reads"
    );
}

#[test]
fn failed_list_mutation_branches_have_no_stores() {
    let source =
        include_str!("../../test_sources/failed_list_mutation_branches_have_no_stores_1.ko");
    let lowered = lower(
        &analyze(&parse(source).expect("parse failed mutation paths"))
            .expect("analyze failed mutation paths"),
    )
    .expect("lower failed mutation paths");
    for function in &lowered.functions {
        let branch = function
            .blocks
            .iter()
            .find_map(|block| match block.terminator {
                Terminator::Branch { else_bb, .. } => Some(else_bb),
                _ => None,
            })
            .expect("mutation has a bounds branch");
        let failure = function
            .blocks
            .iter()
            .find(|block| block.label == branch)
            .expect("failure block exists");
        assert!(failure.instrs.iter().all(|instruction| !matches!(
            instruction,
            Instr::Store64 { .. } | Instr::Store64Imm { .. }
        )));
    }
}

#[test]
fn entrypoint_list_schema_is_recursive_and_capacity_bound() {
    use ivm_abi::entrypoint::EntrypointValueTypeNodeV1 as Node;

    let ty = Type::List(Box::new(Type::Option(Box::new(Type::Quantity))), 64);
    let schema = entrypoint_return_schema("items", Some(&ty))
        .expect("build List return schema")
        .expect("non-unit return schema");
    let [Node::List(list), Node::Option, Node::Leaf(_)] = schema.nodes.as_slice() else {
        panic!("expected one flat List<Option<quantity>> preorder tape");
    };
    assert_eq!(list.capacity, 64);
    assert_eq!(schema.word_count(), Some(1));
}

#[test]
fn query_page_entrypoint_schemas_are_structural_and_roundtrip_for_all_views() {
    use ivm_abi::entrypoint::EntrypointValueTypeNodeV1 as Node;

    let source = include_str!(
        "../../test_sources/query_page_entrypoint_schemas_are_structural_and_roundtrip_for_all_views_1.ko"
    );
    let typed = analyze(&parse(source).expect("parse all typed query pages"))
        .expect("analyze all typed query pages");
    let mut encoded_schemas = BTreeSet::new();

    for (entrypoint_name, view_name) in [
        ("accounts", "AccountView"),
        ("assets", "AssetView"),
        ("asset_definitions", "AssetDefinitionView"),
        ("domains", "DomainView"),
        ("nfts", "NftView"),
    ] {
        let function = typed
            .items
            .iter()
            .map(|item| match item {
                TypedItem::Function(function) => function,
            })
            .find(|function| function.name == entrypoint_name)
            .unwrap_or_else(|| panic!("missing {entrypoint_name} entrypoint"));
        let schema = entrypoint_return_schema(entrypoint_name, function.ret_ty.as_ref())
            .expect("build structural query-page schema")
            .expect("query page has a public return schema");
        let [
            Node::Struct(page),
            Node::List(items),
            Node::Struct(view),
            ..,
        ] = schema.nodes.as_slice()
        else {
            panic!("unexpected {entrypoint_name} schema: {schema:?}");
        };
        assert_eq!(page.name, "QueryPage");
        assert_eq!(page.fields, ["items", "next_offset"]);
        assert_eq!(items.capacity, 64);
        assert_eq!(view.name, view_name);
        assert!(matches!(
            schema
                .nodes
                .as_slice()
                .get(schema.nodes.len().saturating_sub(2)..),
            Some([
                Node::Option,
                Node::Leaf(ivm_abi::entrypoint::EntrypointValueKindV1::Int)
            ])
        ));
        assert!(schema.validate());
        assert_eq!(schema.word_count(), Some(2));

        let encoded = norito::to_bytes(&schema).expect("encode query-page schema");
        let decoded: ivm_abi::entrypoint::EntrypointValueTypeV1 =
            norito::decode_from_bytes(&encoded).expect("decode query-page schema");
        assert_eq!(decoded, schema);
        assert!(
            encoded_schemas.insert(encoded),
            "{view_name} specialization must have a distinct structural schema"
        );
    }
    assert_eq!(encoded_schemas.len(), 5);
}

#[test]
fn aggregate_argument_words_over_register_window_fail_during_lowering() {
    let src = include_str!(
        "../../test_sources/aggregate_argument_words_over_register_window_fail_during_lowering_1.ko"
    );
    let prog = parse(src).expect("parse oversized aggregate call");
    let typed = analyze(&prog).expect("analyze oversized aggregate call");
    let failure = lower(&typed).expect_err("lowering must reject an oversized call ABI");
    assert!(
        failure.contains(
            "requires 14 flattened argument words, exceeding the Kotodama V1 limit of 13"
        ),
        "unexpected lowering failure: {failure}"
    );
}

#[test]
fn invoke_entrypoint_lowers_to_wrapper_call_with_override_restore() {
    let src = include_str!(
        "../../test_sources/invoke_entrypoint_lowers_to_wrapper_call_with_override_restore_1.ko"
    );
    let prog = parse(src).expect("parse invoke_entrypoint");
    let typed = semantic::SemanticContext::with_capabilities(false, true)
        .analyze(&prog)
        .expect("analyze invoke_entrypoint");
    let ir = lower_with_cap_and_test_mode(&typed, 2, true).expect("lower invoke_entrypoint");
    let test_fn = ir
        .functions
        .iter()
        .find(|function| function.name == "drive_run")
        .expect("test function");

    let mut saw_wrapper_call = false;
    let mut saw_impl_call = false;
    let mut saw_override_get = false;
    let mut saw_override_set = false;
    let mut saw_override_clear = false;
    let mut saw_numeric_assertion = false;
    for block in &test_fn.blocks {
        for instr in &block.instrs {
            match instr {
                Instr::Call { callee, .. } if callee == "run" => saw_wrapper_call = true,
                Instr::Call { callee, .. } if callee == "__entrypoint_impl__run" => {
                    saw_impl_call = true
                }
                Instr::StateGet { .. } => saw_override_get = true,
                Instr::StateSet { .. } => saw_override_set = true,
                Instr::StateDel { .. } => saw_override_clear = true,
                Instr::NumericCompare {
                    op: BinaryOp::Eq,
                    kind: WideNumericKind::Int,
                    ..
                } => saw_numeric_assertion = true,
                Instr::AssertEq { .. } => {
                    panic!("adaptive int assertions must not compare pointer addresses")
                }
                _ => {}
            }
        }
    }

    assert!(
        saw_wrapper_call,
        "invoke_entrypoint should call the public wrapper"
    );
    assert!(
        !saw_impl_call,
        "invoke_entrypoint must not bypass the entrypoint wrapper"
    );
    assert!(
        saw_override_get,
        "invoke_entrypoint should snapshot any previous override"
    );
    assert!(
        saw_override_set,
        "invoke_entrypoint should install a trigger override"
    );
    assert!(
        saw_override_clear,
        "invoke_entrypoint should clear the override when none existed"
    );
    assert!(
        saw_numeric_assertion,
        "test::assert_eq must use canonical numeric equality"
    );
}

#[test]
fn invoke_entrypoint_tuple_return_uses_wrapper_callmulti() {
    let src = include_str!(
        "../../test_sources/invoke_entrypoint_tuple_return_uses_wrapper_callmulti_1.ko"
    );
    let prog = parse(src).expect("parse tuple invoke_entrypoint");
    let typed = semantic::SemanticContext::with_capabilities(false, true)
        .analyze(&prog)
        .expect("analyze tuple invoke_entrypoint");
    let ir = lower_with_cap_and_test_mode(&typed, 2, true).expect("lower tuple invoke_entrypoint");
    let test_fn = ir
        .functions
        .iter()
        .find(|function| function.name == "drive_run")
        .expect("test function");

    let mut saw_wrapper_callmulti = false;
    let mut saw_tuple_pack = false;
    for block in &test_fn.blocks {
        for instr in &block.instrs {
            match instr {
                Instr::CallMulti { callee, .. } if callee == "run" => saw_wrapper_callmulti = true,
                Instr::TuplePack { .. } => saw_tuple_pack = true,
                _ => {}
            }
        }
    }

    assert!(
        saw_wrapper_callmulti,
        "tuple invoke_entrypoint should call the public wrapper via CallMulti"
    );
    assert!(
        saw_tuple_pack,
        "tuple invoke_entrypoint should pack multi-return values"
    );
}

#[test]
fn invoke_entrypoint_as_lowers_to_test_host_intrinsics() {
    let src =
        include_str!("../../test_sources/invoke_entrypoint_as_lowers_to_test_host_intrinsics_1.ko");
    let prog = parse(src).expect("parse invoke_entrypoint_as");
    let typed = semantic::SemanticContext::with_capabilities(false, true)
        .analyze(&prog)
        .expect("analyze invoke_entrypoint_as");
    let ir = lower_with_cap_and_test_mode(&typed, 2, true).expect("lower invoke_entrypoint_as");
    let test_fn = ir
        .functions
        .iter()
        .find(|function| function.name == "drive_run")
        .expect("test function");

    let mut saw_invoke = false;
    let mut saw_expect_reject = false;
    for block in &test_fn.blocks {
        for instr in &block.instrs {
            match instr {
                Instr::InvokeEntrypointAs {
                    dest: Some(_),
                    returns_pointer,
                    ..
                } => {
                    saw_invoke = true;
                    assert!(
                        *returns_pointer,
                        "adaptive int returns through its canonical pointer ABI"
                    );
                }
                Instr::ExpectRejectAs { .. } => saw_expect_reject = true,
                _ => {}
            }
        }
    }

    assert!(saw_invoke, "expected InvokeEntrypointAs in lowered test");
    assert!(saw_expect_reject, "expected ExpectRejectAs in lowered test");
}

#[test]
fn invoke_entrypoint_as_tuple_return_lowers_to_multi_intrinsic() {
    let src = include_str!(
        "../../test_sources/invoke_entrypoint_as_tuple_return_lowers_to_multi_intrinsic_1.ko"
    );
    let prog = parse(src).expect("parse tuple invoke_entrypoint_as");
    let typed = semantic::SemanticContext::with_capabilities(false, true)
        .analyze(&prog)
        .expect("analyze tuple invoke_entrypoint_as");
    let ir =
        lower_with_cap_and_test_mode(&typed, 2, true).expect("lower tuple invoke_entrypoint_as");
    let test_fn = ir
        .functions
        .iter()
        .find(|function| function.name == "drive_run")
        .expect("test function");

    let mut saw_multi = false;
    let mut saw_tuple_pack = false;
    for block in &test_fn.blocks {
        for instr in &block.instrs {
            match instr {
                Instr::InvokeEntrypointAsMulti { dests, .. } => {
                    saw_multi = true;
                    assert_eq!(dests.len(), 2);
                }
                Instr::TuplePack { items, .. } if items.len() == 2 => saw_tuple_pack = true,
                _ => {}
            }
        }
    }

    assert!(
        saw_multi,
        "tuple invoke_entrypoint_as should use multi-return test intrinsic"
    );
    assert!(
        saw_tuple_pack,
        "tuple invoke_entrypoint_as should pack returned values"
    );
}

#[test]
fn actor_helpers_lower_to_test_host_intrinsics() {
    let src = include_str!("../../test_sources/actor_helpers_lower_to_test_host_intrinsics_1.ko");
    let prog = parse(src).expect("parse actor helpers");
    let typed = semantic::SemanticContext::with_capabilities(false, true)
        .analyze(&prog)
        .expect("analyze actor helpers");
    let ir = lower_with_cap_and_test_mode(&typed, 2, true).expect("lower actor helpers");
    let test_fn = ir
        .functions
        .iter()
        .find(|function| function.name == "drive_helpers")
        .expect("test function");

    let mut saw_actor_account = false;
    let mut saw_actor_public_key = false;
    let mut saw_actor_sign = false;
    for block in &test_fn.blocks {
        for instr in &block.instrs {
            match instr {
                Instr::ActorAccount { .. } => saw_actor_account = true,
                Instr::ActorPublicKey { .. } => saw_actor_public_key = true,
                Instr::ActorSign { .. } => saw_actor_sign = true,
                _ => {}
            }
        }
    }

    assert!(saw_actor_account, "expected ActorAccount in lowered test");
    assert!(
        saw_actor_public_key,
        "expected ActorPublicKey in lowered test"
    );
    assert!(saw_actor_sign, "expected ActorSign in lowered test");
}

#[test]
fn lower_if() {
    let src = "fn f(int a, int b) { if a == b { let c = a; } else { let c = b; } }";
    let ir = lower(&analyze(&parse(src).unwrap()).unwrap()).expect("lower");
    assert_eq!(ir.functions[0].blocks.len(), 4); // entry, then, else, end
}

#[test]
fn logical_operators_lower_to_short_circuit_cfg() {
    let src = include_str!("../../test_sources/logical_operators_lower_to_short_circuit_cfg_1.ko");
    let ir = lower(&analyze(&parse(src).unwrap()).unwrap()).expect("lower logical operators");

    for (name, short_value, rhs_on_then) in [("both", 0, true), ("either", 1, false)] {
        let function = ir
            .functions
            .iter()
            .find(|function| function.name == name)
            .expect("logical function");
        assert!(
            function
                .blocks
                .iter()
                .all(|block| block.instrs.iter().all(|instr| !matches!(
                    instr,
                    Instr::Binary {
                        op: BinaryOp::And | BinaryOp::Or,
                        ..
                    }
                ))),
            "{name} must not eagerly evaluate logical operands"
        );

        let rhs_block = function
            .blocks
            .iter()
            .find(|block| {
                block
                    .instrs
                    .iter()
                    .any(|instr| matches!(instr, Instr::Call { callee, .. } if callee == "rhs"))
            })
            .expect("right-hand-side call block");
        let short_block = function
            .blocks
            .iter()
            .find(|block| {
                block.instrs.iter().any(
                    |instr| matches!(instr, Instr::Const { value, .. } if *value == short_value),
                ) && block
                    .instrs
                    .iter()
                    .any(|instr| matches!(instr, Instr::Copy { .. }))
            })
            .expect("short-circuit result block");
        let entry = function
            .blocks
            .iter()
            .find(|block| block.label == function.entry)
            .expect("entry block");
        let Terminator::Branch {
            then_bb, else_bb, ..
        } = &entry.terminator
        else {
            panic!("{name} entry must branch before evaluating rhs");
        };
        if rhs_on_then {
            assert_eq!(*then_bb, rhs_block.label);
            assert_eq!(*else_bb, short_block.label);
        } else {
            assert_eq!(*then_bb, short_block.label);
            assert_eq!(*else_bb, rhs_block.label);
        }

        let result = function
            .blocks
            .iter()
            .find_map(|block| match &block.terminator {
                Terminator::Return(Some(result)) => Some(*result),
                _ => None,
            })
            .expect("logical result return");
        for predecessor in [rhs_block, short_block] {
            assert!(
                predecessor
                    .instrs
                    .iter()
                    .any(|instr| matches!(instr, Instr::Copy { dest, .. } if *dest == result),),
                "{name} predecessor must merge into the returned result"
            );
        }
    }
}

#[test]
fn lower_bounded_range_loop() {
    let src = "fn f() { for index in range(2) { let value = index; } }";
    let ir = lower(&analyze(&parse(src).unwrap()).unwrap()).expect("lower");
    assert!(ir.functions[0].blocks.len() >= 4);
}

#[test]
fn bounded_loop_only_materializes_live_mutated_phi_slots() {
    let src = include_str!(
        "../../test_sources/bounded_loop_only_materializes_live_mutated_phi_slots_1.ko"
    );
    let ir = lower(&analyze(&parse(src).unwrap()).unwrap()).expect("lower");
    let function = &ir.functions[0];
    let entry = function
        .blocks
        .iter()
        .find(|block| block.label == function.entry)
        .expect("entry block");
    let invariant = entry
        .instrs
        .iter()
        .find_map(|instruction| match instruction {
            Instr::DataRef {
                dest,
                kind: DataRefKind::Int,
                value,
            } if value == "7" => Some(*dest),
            _ => None,
        })
        .expect("invariant constant");
    let entry_copies = entry
        .instrs
        .iter()
        .filter_map(|instruction| match instruction {
            Instr::Copy { dest, src } => Some((*dest, *src)),
            _ => None,
        })
        .collect::<Vec<_>>();

    assert_eq!(
        entry_copies.len(),
        2,
        "only the range index and carried accumulator need loop phi slots"
    );
    assert!(
        entry_copies.iter().all(|(_, src)| *src != invariant),
        "an immutable local must not be copied into loop-carried state"
    );
}

#[test]
fn break_and_continue_update_only_selected_loop_phi_slots() {
    let src = include_str!(
        "../../test_sources/break_and_continue_update_only_selected_loop_phi_slots_1.ko"
    );
    let ir = lower(&analyze(&parse(src).unwrap()).unwrap()).expect("lower");
    let function = &ir.functions[0];
    let entry = function
        .blocks
        .iter()
        .find(|block| block.label == function.entry)
        .expect("entry block");
    let phi_destinations = entry
        .instrs
        .iter()
        .filter_map(|instruction| match instruction {
            Instr::Copy { dest, .. } => Some(*dest),
            _ => None,
        })
        .collect::<Vec<_>>();

    assert_eq!(phi_destinations.len(), 2);
    assert!(phi_destinations.iter().all(|destination| {
        function
                .blocks
                .iter()
                .flat_map(|block| block.instrs.iter())
                .filter(|instruction| {
                    matches!(instruction, Instr::Copy { dest, .. } if dest == destination)
                })
                .count()
                >= 2
    }));
}

#[test]
fn state_map_foreach_carries_mutated_locals_through_break_and_continue() {
    let src = include_str!(
        "../../test_sources/state_map_foreach_carries_mutated_locals_through_break_and_continue_1.ko"
    );
    let ir = lower(&analyze(&parse(src).unwrap()).unwrap()).expect("lower");
    let function = ir
        .functions
        .iter()
        .find(|function| function.name == "f")
        .expect("foreach function");
    let returned = function
        .blocks
        .iter()
        .find_map(|block| match &block.terminator {
            Terminator::Return(Some(result)) => Some(*result),
            _ => None,
        })
        .expect("returned accumulator");
    let entry = function
        .blocks
        .iter()
        .find(|block| block.label == function.entry)
        .expect("entry block");

    assert!(
        entry.instrs.iter().any(
            |instruction| matches!(instruction, Instr::Copy { dest, .. } if *dest == returned)
        ),
        "the returned accumulator must be initialized as a loop phi"
    );
    assert!(
        function
            .blocks
            .iter()
            .flat_map(|block| block.instrs.iter())
            .filter(|instruction| {
                matches!(instruction, Instr::Copy { dest, .. } if *dest == returned)
            })
            .count()
            >= 3,
        "normal, break, and continue paths must update the loop accumulator"
    );
}

#[test]
fn state_map_range_offsets_preserve_all_u64_bits() {
    for (start, end) in [(1_u64 << 63, (1_u64 << 63) + 1), (u64::MAX - 1, u64::MAX)] {
        let source = format!(
            r#"
seiyaku RangeOffsetBits {{
  state StateMap<int, int> Values;

  view fn scan() -> int {{
    var int total = 0;
    for (key, value) in Values.range({start}, {end}) {{
      total = total + key + value;
    }}
    return total;
  }}
}}
"#
        );
        let typed = analyze(&parse(&source).expect("parse u64 range offset"))
            .expect("analyze u64 range offset");
        let ir = lower(&typed).expect("lower u64 range offset");
        let function = ir
            .functions
            .iter()
            .find(|function| function.name == "scan")
            .expect("scan function");
        let (offset, hint) = function
            .blocks
            .iter()
            .flat_map(|block| block.instrs.iter())
            .find_map(|instruction| match instruction {
                Instr::StateKeys {
                    offset,
                    dynamic_access_hint: Some(hint),
                    ..
                } => Some((*offset, hint)),
                _ => None,
            })
            .expect("bounded StateMap scan");
        let encoded_offset = function
            .blocks
            .iter()
            .flat_map(|block| block.instrs.iter())
            .find_map(|instruction| match instruction {
                Instr::Const { dest, value } if *dest == offset => Some(*value),
                _ => None,
            })
            .expect("range offset constant");

        assert_eq!(
            encoded_offset,
            i64::from_le_bytes(start.to_le_bytes()),
            "STATE_KEYS must receive the exact u64 bit pattern"
        );
        assert_eq!(hint.bound_kind, "range");
        assert_eq!(hint.max_keys, 1);
    }
}

#[test]
fn nested_loops_do_not_carry_outer_invariants() {
    let src = include_str!("../../test_sources/nested_loops_do_not_carry_outer_invariants_1.ko");
    let ir = lower(&analyze(&parse(src).unwrap()).unwrap()).expect("lower");
    let function = &ir.functions[0];
    let invariant = function
        .blocks
        .iter()
        .flat_map(|block| block.instrs.iter())
        .find_map(|instruction| match instruction {
            Instr::DataRef {
                dest,
                kind: DataRefKind::Int,
                value,
            } if value == "9" => Some(*dest),
            _ => None,
        })
        .expect("invariant constant");

    assert!(function.blocks.iter().all(|block| {
        block
            .instrs
            .iter()
            .all(|instruction| !matches!(instruction, Instr::Copy { src, .. } if *src == invariant))
    }));
}

#[test]
fn leaf_identity_ir_has_no_copy_or_stack_pseudo_traffic() {
    let src = "fn identity(int value) -> int { return value; }";
    let ir = lower(&analyze(&parse(src).unwrap()).unwrap()).expect("lower");
    let function = &ir.functions[0];

    assert_eq!(
        function.blocks.len(),
        2,
        "return creates one sealed dead continuation"
    );
    assert!(function.blocks.iter().any(|block| {
        matches!(block.terminator, Terminator::Jump(target) if target == block.label)
    }));
    assert!(function.blocks.iter().all(|block| {
        block
            .instrs
            .iter()
            .all(|instruction| !matches!(instruction, Instr::Copy { .. }))
    }));
    assert!(function.blocks.iter().any(|block| {
        matches!(block.terminator, Terminator::Return(Some(_)))
            && block
                .instrs
                .iter()
                .all(|instruction| matches!(instruction, Instr::LoadVar { .. }))
    }));
}

#[test]
fn lower_return() {
    let src = "fn f() -> int { return 1; let x = 2; }";
    let ir = lower(&analyze(&parse(src).unwrap()).unwrap()).expect("lower");
    // Unreachable source stays in raw lowering IR for budget enforcement,
    // but is sealed so SSA can validate and prune it deterministically.
    let f = &ir.functions[0];
    assert_eq!(f.blocks.len(), 2);
    assert!(
        f.blocks
            .iter()
            .any(|b| matches!(b.terminator, Terminator::Return(_)))
    );
}

#[test]
fn mixed_value_and_divergent_function_tails_have_no_reachable_unit_return() {
    let source = include_str!(
        "../../test_sources/mixed_value_and_divergent_function_tails_have_no_reachable_unit_return_1.ko"
    );
    let lowered = lower(
        &analyze(&parse(source).expect("parse mixed flow tails"))
            .expect("analyze mixed flow tails"),
    )
    .expect("lower mixed flow tails");

    for name in ["via_if", "via_if_let", "via_match", "wholly_divergent"] {
        let function = lowered
            .functions
            .iter()
            .find(|function| function.name == name)
            .expect("lowered mixed-flow function");
        assert!(
            function
                .blocks
                .iter()
                .all(|block| !matches!(block.terminator, Terminator::Return(None))),
            "{name} must not retain even an unreachable synthetic unit return"
        );
        let mut pending = vec![function.entry];
        let mut visited = std::collections::HashSet::new();
        let mut reachable_returns = 0_usize;
        while let Some(label) = pending.pop() {
            if !visited.insert(label) {
                continue;
            }
            let block = function
                .blocks
                .iter()
                .find(|block| block.label == label)
                .expect("CFG edge references a known block");
            match &block.terminator {
                Terminator::Return(None) => {
                    panic!("{name} has a reachable unit return at {label:?}")
                }
                Terminator::Return(Some(_))
                | Terminator::Return2(_, _)
                | Terminator::ReturnN(_) => reachable_returns += 1,
                Terminator::Jump(next) => {
                    assert_ne!(
                        block.label, *next,
                        "{name} exposes a compiler-only dead continuation"
                    );
                    pending.push(*next);
                }
                Terminator::Branch {
                    then_bb, else_bb, ..
                } => {
                    pending.push(*then_bb);
                    pending.push(*else_bb);
                }
            }
        }
        assert!(
            reachable_returns >= 2,
            "{name} must preserve both the yielding and explicit-return paths"
        );
    }
}

#[test]
fn lower_pointer_constructors_to_datarefs() {
    let src = include_str!("../../test_sources/lower_pointer_constructors_to_datarefs_1.ko");
    let prog = parse(src).unwrap();
    let typed = analyze(&prog).unwrap();
    let ir = lower(&typed).expect("lower");
    let f = &ir.functions[0];
    // Expect DataRef instructions for each constructor
    let mut saw_name = false;
    let mut saw_json = false;
    let mut saw_domain = false;
    for bb in &f.blocks {
        for instr in &bb.instrs {
            if let Instr::DataRef { kind, value, .. } = instr {
                if *kind == DataRefKind::Name && value == "cursor" {
                    saw_name = true;
                }
                if *kind == DataRefKind::Json && value == "{}\n" {
                    saw_json = true;
                }
                if *kind == DataRefKind::Domain && value == "wonderland.universal" {
                    saw_domain = true;
                }
            }
        }
    }
    assert!(saw_name && saw_json && saw_domain);
}

#[test]
fn lower_bytes_literal_to_dataref() {
    let src = r#"fn main() { let bytes _b = b"ab"; }"#;
    let prog = parse(src).unwrap();
    let typed = analyze(&prog).unwrap();
    let ir = lower(&typed).expect("lower");
    let f = &ir.functions[0];
    let mut saw_blob = false;
    for bb in &f.blocks {
        for instr in &bb.instrs {
            if let Instr::DataRef { kind, value, .. } = instr
                && *kind == DataRefKind::Blob
                && value == "0x6162"
            {
                saw_blob = true;
            }
        }
    }
    assert!(saw_blob, "expected blob dataref for bytes literal");
}

#[test]
fn source_cannot_lower_setvl_builtin() {
    let src = "fn main() { runtime::set_vector_length(8); }";
    let prog = parse(src).unwrap();
    let error = analyze(&prog).expect_err("vector length is compiler-owned");
    assert!(error.message.contains("unknown function or builtin"));
}

#[test]
fn lower_trigger_event_builtin() {
    let src = "fn main() { let ev = context::trigger_event(); let _kind = ev.get_name(Name::parse(\"kind\")); }";
    let prog = parse(src).unwrap();
    let typed = analyze(&prog).unwrap();
    let ir = lower(&typed).expect("lower");
    let f = &ir.functions[0];
    let mut saw_trigger_event = false;
    for bb in &f.blocks {
        for instr in &bb.instrs {
            if let Instr::GetTriggerEvent { .. } = instr {
                saw_trigger_event = true;
            }
        }
    }
    assert!(
        saw_trigger_event,
        "expected GetTriggerEvent instruction in lowered IR"
    );
}

#[test]
fn lower_resolve_account_alias_builtin() {
    let src = "fn main() { let _acct = ledger::account::resolve_alias(\"banking@centralbank\"); }";
    let prog = parse(src).unwrap();
    let typed = analyze(&prog).unwrap();
    let ir = lower(&typed).expect("lower");
    let f = &ir.functions[0];
    let mut saw_resolve_account_alias = false;
    for bb in &f.blocks {
        for instr in &bb.instrs {
            if let Instr::ResolveAccountAlias { .. } = instr {
                saw_resolve_account_alias = true;
            }
        }
    }
    assert!(
        saw_resolve_account_alias,
        "expected ResolveAccountAlias instruction in lowered IR"
    );
}

#[test]
fn lower_resolve_account_alias_builtin_uses_string_literal() {
    let src = r#"fn main() { let _acct = ledger::account::resolve_alias("merchant@paynet"); }"#;
    let prog = parse(src).unwrap();
    let typed = analyze(&prog).unwrap();
    let ir = lower(&typed).expect("lower");
    let f = &ir.functions[0];
    let mut saw_alias_string = false;
    let mut saw_resolve_account_alias = false;
    let mut saw_static_account_ref = false;
    for bb in &f.blocks {
        for instr in &bb.instrs {
            match instr {
                Instr::StringConst { value, .. } if value == "merchant@paynet" => {
                    saw_alias_string = true;
                }
                Instr::ResolveAccountAlias { .. } => saw_resolve_account_alias = true,
                Instr::DataRef { kind, .. } if *kind == DataRefKind::Account => {
                    saw_static_account_ref = true;
                }
                _ => {}
            }
        }
    }
    assert!(
        saw_alias_string,
        "expected builtin alias literal string constant"
    );
    assert!(
        saw_resolve_account_alias,
        "expected ResolveAccountAlias for builtin alias resolution"
    );
    assert!(
        !saw_static_account_ref,
        "resolve_account_alias builtin must not lower to a static AccountId dataref"
    );
}

#[test]
fn lower_resolve_account_alias_invalid_literal_uses_string_literal() {
    let src = r#"fn main() { let _acct = ledger::account::resolve_alias("merchant@"); }"#;
    let prog = parse(src).unwrap();
    let typed = analyze(&prog).unwrap();
    let ir = lower(&typed).expect("lower");
    let f = &ir.functions[0];
    let mut saw_alias_string = false;
    let mut saw_resolve_account_alias = false;
    let mut saw_static_account_ref = false;
    for bb in &f.blocks {
        for instr in &bb.instrs {
            match instr {
                Instr::StringConst { value, .. } if value == "merchant@" => {
                    saw_alias_string = true;
                }
                Instr::ResolveAccountAlias { .. } => saw_resolve_account_alias = true,
                Instr::DataRef { kind, .. } if *kind == DataRefKind::Account => {
                    saw_static_account_ref = true;
                }
                _ => {}
            }
        }
    }
    assert!(
        saw_alias_string,
        "expected malformed builtin alias literal string constant"
    );
    assert!(
        saw_resolve_account_alias,
        "malformed builtin aliases should still lower to ResolveAccountAlias"
    );
    assert!(
        !saw_static_account_ref,
        "malformed builtin aliases must not lower to a static AccountId dataref"
    );
}

#[test]
fn lower_resolve_account_alias_domain_qualified_builtin_uses_string_literal() {
    let src =
        r#"fn main() { let _acct = ledger::account::resolve_alias("merchant@bank.paynet"); }"#;
    let prog = parse(src).unwrap();
    let typed = analyze(&prog).unwrap();
    let ir = lower(&typed).expect("lower");
    let f = &ir.functions[0];
    let mut saw_alias_string = false;
    let mut saw_resolve_account_alias = false;
    let mut saw_static_account_ref = false;
    for bb in &f.blocks {
        for instr in &bb.instrs {
            match instr {
                Instr::StringConst { value, .. } if value == "merchant@bank.paynet" => {
                    saw_alias_string = true;
                }
                Instr::ResolveAccountAlias { .. } => saw_resolve_account_alias = true,
                Instr::DataRef { kind, .. } if *kind == DataRefKind::Account => {
                    saw_static_account_ref = true;
                }
                _ => {}
            }
        }
    }
    assert!(
        saw_alias_string,
        "expected domain-qualified builtin alias literal string constant"
    );
    assert!(
        saw_resolve_account_alias,
        "expected ResolveAccountAlias for domain-qualified builtin"
    );
    assert!(
        !saw_static_account_ref,
        "resolve_account_alias builtin must not lower to a static AccountId dataref"
    );
}

#[test]
fn lower_resolve_account_alias_invalid_domain_qualified_literal_uses_string_literal() {
    let src = r#"fn main() { let _acct = ledger::account::resolve_alias("merchant@bank."); }"#;
    let prog = parse(src).unwrap();
    let typed = analyze(&prog).unwrap();
    let ir = lower(&typed).expect("lower");
    let f = &ir.functions[0];
    let mut saw_alias_string = false;
    let mut saw_resolve_account_alias = false;
    let mut saw_static_account_ref = false;
    for bb in &f.blocks {
        for instr in &bb.instrs {
            match instr {
                Instr::StringConst { value, .. } if value == "merchant@bank." => {
                    saw_alias_string = true;
                }
                Instr::ResolveAccountAlias { .. } => saw_resolve_account_alias = true,
                Instr::DataRef { kind, .. } if *kind == DataRefKind::Account => {
                    saw_static_account_ref = true;
                }
                _ => {}
            }
        }
    }
    assert!(
        saw_alias_string,
        "expected malformed domain-qualified builtin alias literal string constant"
    );
    assert!(
        saw_resolve_account_alias,
        "malformed domain-qualified builtin aliases should still lower to ResolveAccountAlias"
    );
    assert!(
        !saw_static_account_ref,
        "malformed domain-qualified builtin aliases must not lower to a static AccountId dataref"
    );
}

#[test]
fn lower_account_id_alias_literal_to_resolve_account_alias() {
    let src = r#"fn main() { let _acct = AccountId::parse("merchant@paynet"); }"#;
    let prog = parse(src).unwrap();
    let typed = analyze(&prog).unwrap();
    let ir = lower(&typed).expect("lower");
    let f = &ir.functions[0];
    let mut saw_alias_blob = false;
    let mut saw_resolve_account_alias = false;
    let mut saw_static_account_ref = false;
    for bb in &f.blocks {
        for instr in &bb.instrs {
            match instr {
                Instr::DataRef { kind, value, .. }
                    if *kind == DataRefKind::Blob && value == "merchant@paynet" =>
                {
                    saw_alias_blob = true;
                }
                Instr::ResolveAccountAlias { .. } => saw_resolve_account_alias = true,
                Instr::DataRef { kind, .. } if *kind == DataRefKind::Account => {
                    saw_static_account_ref = true;
                }
                _ => {}
            }
        }
    }
    assert!(saw_alias_blob, "expected alias literal blob dataref");
    assert!(
        saw_resolve_account_alias,
        "expected ResolveAccountAlias for alias shorthand"
    );
    assert!(
        !saw_static_account_ref,
        "alias shorthand must not lower to a static AccountId dataref"
    );
}

#[test]
fn lower_account_id_domain_qualified_alias_literal_to_resolve_account_alias() {
    let src = r#"fn main() { let _acct = AccountId::parse("merchant@bank.paynet"); }"#;
    let prog = parse(src).unwrap();
    let typed = analyze(&prog).unwrap();
    let ir = lower(&typed).expect("lower");
    let f = &ir.functions[0];
    let mut saw_alias_blob = false;
    let mut saw_resolve_account_alias = false;
    let mut saw_static_account_ref = false;
    for bb in &f.blocks {
        for instr in &bb.instrs {
            match instr {
                Instr::DataRef { kind, value, .. }
                    if *kind == DataRefKind::Blob && value == "merchant@bank.paynet" =>
                {
                    saw_alias_blob = true;
                }
                Instr::ResolveAccountAlias { .. } => saw_resolve_account_alias = true,
                Instr::DataRef { kind, .. } if *kind == DataRefKind::Account => {
                    saw_static_account_ref = true;
                }
                _ => {}
            }
        }
    }
    assert!(
        saw_alias_blob,
        "expected domain-qualified alias literal blob dataref"
    );
    assert!(
        saw_resolve_account_alias,
        "expected ResolveAccountAlias for domain-qualified alias shorthand"
    );
    assert!(
        !saw_static_account_ref,
        "domain-qualified alias shorthand must not lower to a static AccountId dataref"
    );
}

#[test]
fn lower_account_id_invalid_non_alias_literal_keeps_static_account_dataref() {
    let src = r#"fn main() { let _acct = AccountId::parse("merchant"); }"#;
    let prog = parse(src).unwrap();
    let typed = analyze(&prog).unwrap();
    let ir = lower(&typed).expect("lower");
    let f = &ir.functions[0];
    let mut saw_static_account_ref = false;
    let mut saw_resolve_account_alias = false;
    for bb in &f.blocks {
        for instr in &bb.instrs {
            match instr {
                Instr::DataRef { kind, value, .. }
                    if *kind == DataRefKind::Account && value == "merchant" =>
                {
                    saw_static_account_ref = true;
                }
                Instr::ResolveAccountAlias { .. } => saw_resolve_account_alias = true,
                _ => {}
            }
        }
    }
    assert!(
        saw_static_account_ref,
        "non-alias account_id literals should stay on the static AccountId path"
    );
    assert!(
        !saw_resolve_account_alias,
        "non-alias account_id literals must not lower to runtime alias resolution"
    );
}

#[test]
fn lower_account_id_canonical_literal_to_static_account_dataref() {
    let canonical = iroha_data_model::account::AccountId::new(
        "ed0120A98BAFB0663CE08D75EBD506FEC38A84E576A7C9B0897693ED4B04FD9EF2D18D"
            .parse()
            .expect("public key"),
    )
    .to_string();
    let src = format!(r#"fn main() {{ let _acct = AccountId::parse("{canonical}"); }}"#);
    let prog = parse(&src).unwrap();
    let typed = analyze(&prog).unwrap();
    let ir = lower(&typed).expect("lower");
    let f = &ir.functions[0];
    let mut saw_static_account_ref = false;
    let mut saw_resolve_account_alias = false;
    for bb in &f.blocks {
        for instr in &bb.instrs {
            match instr {
                Instr::DataRef { kind, value, .. }
                    if *kind == DataRefKind::Account && value == &canonical =>
                {
                    saw_static_account_ref = true;
                }
                Instr::ResolveAccountAlias { .. } => saw_resolve_account_alias = true,
                _ => {}
            }
        }
    }
    assert!(
        saw_static_account_ref,
        "canonical account literals should stay as static AccountId datarefs"
    );
    assert!(
        !saw_resolve_account_alias,
        "canonical account literals must not call alias resolution"
    );
}

#[test]
fn lower_account_id_invalid_alias_shaped_literal_to_resolve_account_alias() {
    let src = r#"fn main() { let _acct = AccountId::parse("merchant@"); }"#;
    let prog = parse(src).unwrap();
    let typed = analyze(&prog).unwrap();
    let ir = lower(&typed).expect("lower");
    let f = &ir.functions[0];
    let mut saw_resolve_account_alias = false;
    let mut saw_static_account_ref = false;
    for bb in &f.blocks {
        for instr in &bb.instrs {
            match instr {
                Instr::ResolveAccountAlias { .. } => saw_resolve_account_alias = true,
                Instr::DataRef { kind, .. } if *kind == DataRefKind::Account => {
                    saw_static_account_ref = true;
                }
                _ => {}
            }
        }
    }
    assert!(
        saw_resolve_account_alias,
        "alias-shaped account_id literals should defer validation to the host"
    );
    assert!(
        !saw_static_account_ref,
        "invalid alias-shaped literals must not be encoded as static AccountIds"
    );
}

#[test]
fn lower_account_id_invalid_domain_qualified_alias_literal_to_resolve_account_alias() {
    let src = r#"fn main() { let _acct = AccountId::parse("merchant@bank."); }"#;
    let prog = parse(src).unwrap();
    let typed = analyze(&prog).unwrap();
    let ir = lower(&typed).expect("lower");
    let f = &ir.functions[0];
    let mut saw_resolve_account_alias = false;
    let mut saw_static_account_ref = false;
    for bb in &f.blocks {
        for instr in &bb.instrs {
            match instr {
                Instr::ResolveAccountAlias { .. } => saw_resolve_account_alias = true,
                Instr::DataRef { kind, .. } if *kind == DataRefKind::Account => {
                    saw_static_account_ref = true;
                }
                _ => {}
            }
        }
    }
    assert!(
        saw_resolve_account_alias,
        "invalid domain-qualified alias-shaped literals should defer validation to the host"
    );
    assert!(
        !saw_static_account_ref,
        "invalid domain-qualified alias-shaped literals must not be encoded as static AccountIds"
    );
}

#[test]
fn lower_get_quantity_builtin() {
    let src = "fn main() { let ev = context::trigger_event(); let Option<quantity> value = ev.get_quantity(Name::parse(\"value\")); }";
    let prog = parse(src).unwrap();
    let typed = analyze(&prog).unwrap();
    let ir = lower(&typed).expect("lower");
    let f = &ir.functions[0];
    let mut saw_get_numeric = false;
    for bb in &f.blocks {
        for instr in &bb.instrs {
            if let Instr::JsonGetNumeric {
                kind: WideNumericKind::Quantity,
                ..
            } = instr
            {
                saw_get_numeric = true;
            }
        }
    }
    assert!(
        saw_get_numeric,
        "expected quantity JsonGetNumeric instruction in lowered IR"
    );
}

#[test]
fn lower_quantity_typed_integer_literal_to_quantity_dataref() {
    let src = include_str!(
        "../../test_sources/lower_quantity_typed_integer_literal_to_quantity_dataref_1.ko"
    );
    let program = lower(&analyze(&parse(src).unwrap()).unwrap()).expect("lower");
    let amount = program
        .functions
        .iter()
        .flat_map(|function| &function.blocks)
        .flat_map(|block| &block.instrs)
        .find_map(|instruction| match instruction {
            Instr::MintAsset { amount, .. } => Some(*amount),
            _ => None,
        })
        .expect("mint amount temp");
    assert!(
        program
            .functions
            .iter()
            .flat_map(|function| &function.blocks)
            .flat_map(|block| &block.instrs)
            .any(|instruction| matches!(
                instruction,
                Instr::DataRef {
                    dest,
                    kind: DataRefKind::Quantity,
                    value,
                } if *dest == amount && value == "1"
            ))
    );
}

#[test]
fn lower_get_asset_definition_id_builtin() {
    let src = "fn main() { let ev = context::trigger_event(); let _asset = ev.get_asset_definition_id(Name::parse(\"asset_definition_id\")); }";
    let prog = parse(src).unwrap();
    let typed = analyze(&prog).unwrap();
    let ir = lower(&typed).expect("lower");
    let f = &ir.functions[0];
    let mut saw_get_asset_definition_id = false;
    for bb in &f.blocks {
        for instr in &bb.instrs {
            if let Instr::JsonGetAssetDefinitionId { .. } = instr {
                saw_get_asset_definition_id = true;
            }
        }
    }
    assert!(
        saw_get_asset_definition_id,
        "expected JsonGetAssetDefinitionId instruction in lowered IR"
    );
}

#[test]
fn lower_state_map_sets_keep_declared_base_names() {
    let src = include_str!("../../test_sources/lower_state_map_sets_keep_declared_base_names_1.ko");
    let prog = parse(src).unwrap();
    let typed = analyze(&prog).unwrap();
    let ir = lower(&typed).expect("lower");
    let update_record = ir
        .functions
        .iter()
        .find(|func| func.name == "update_record")
        .expect("update_record function");

    let mut name_literals = HashMap::new();
    let mut bases = Vec::new();
    for block in &update_record.blocks {
        for instr in &block.instrs {
            if let Instr::DataRef {
                dest,
                kind: DataRefKind::Name,
                value,
            } = instr
            {
                name_literals.insert(*dest, value.clone());
            }
            if let Instr::PathMapKeyNorito { base, .. } = instr {
                let base_name = name_literals
                    .get(base)
                    .cloned()
                    .expect("PathMapKey base should originate from a Name DataRef");
                bases.push(base_name);
            }
        }
    }

    assert_eq!(
        bases,
        vec![
            "MintRequestSequences",
            "MintRequestRequestIds",
            "MintRequestFiIds",
            "MintRequestFiAuthorities",
            "MintRequestToAccounts",
            "MintRequestAmounts",
            "MintRequestRequestedBy",
            "MintRequestStates",
            "MintRequestCreatedAt",
            "MintRequestExpiresAt",
            "MintRequestFinalizedAt",
            "MintRequestCanceledAt",
        ]
    );
}

#[test]
fn lower_bytes_literal_to_blob_dataref() {
    let src = r#"fn main() { let _b = b"ab"; }"#;
    let prog = parse(src).unwrap();
    let typed = analyze(&prog).unwrap();
    let ir = lower(&typed).expect("lower");
    let f = &ir.functions[0];
    let mut saw_blob = false;
    for bb in &f.blocks {
        for instr in &bb.instrs {
            if let Instr::DataRef { kind, value, .. } = instr
                && *kind == DataRefKind::Blob
                && value == "0x6162"
            {
                saw_blob = true;
            }
        }
    }
    assert!(saw_blob, "expected Blob dataref for bytes literal");
}

#[test]
fn lower_trigger_aliases() {
    let src = include_str!("../../test_sources/lower_trigger_aliases_1.ko");
    let ir = lower(&analyze(&parse(src).unwrap()).unwrap()).expect("lower");
    let f = &ir.functions[0];
    let mut saw_create = false;
    let mut saw_remove = false;
    for bb in &f.blocks {
        for instr in &bb.instrs {
            match instr {
                Instr::CreateTrigger { .. } => saw_create = true,
                Instr::RemoveTrigger { .. } => saw_remove = true,
                _ => {}
            }
        }
    }
    assert!(saw_create && saw_remove);
}

#[test]
fn lower_struct_fields_for_transfer_domain() {
    let src = include_str!("../../test_sources/lower_struct_fields_for_transfer_domain_1.ko");
    let prog = parse(src).unwrap();
    let typed = analyze(&prog).unwrap();
    let ir = lower(&typed).expect("lower");
    let f = ir.functions.iter().find(|f| f.name == "main").unwrap();
    let mut saw_transfer = false;
    for bb in &f.blocks {
        for ins in &bb.instrs {
            if let Instr::TransferDomain { .. } = ins {
                saw_transfer = true;
            }
        }
    }
    assert!(saw_transfer, "expected TransferDomain in lowered IR");
}

#[test]
fn lower_info_int_encodes_to_norito() {
    let src = "fn f() { debug::info(7); }";
    let prog = parse(src).unwrap();
    let typed = analyze(&prog).unwrap();
    let ir = lower(&typed).expect("lower");
    let f = &ir.functions[0];
    let mut saw_encode = false;
    let mut saw_info = false;
    for bb in &f.blocks {
        for instr in &bb.instrs {
            match instr {
                Instr::EncodeInt { .. } => saw_encode = true,
                Instr::Info { .. } => saw_info = true,
                _ => {}
            }
        }
    }
    assert!(saw_encode, "expected EncodeInt before Info");
    assert!(saw_info, "expected Info instruction");
}

#[test]
fn source_cannot_lower_internal_encode_i64_builtin() {
    let src = "fn f() { let _b = codec::encode_i64(7); }";
    let prog = parse(src).unwrap();
    let error = analyze(&prog).expect_err("codec builtin is compiler-owned");
    assert!(
        error.message.contains("compiler-internal")
            || error.message.contains("unknown function or builtin"),
        "unexpected error: {}",
        error.message
    );
}

#[test]
fn lower_bytes_equality_uses_pointer_eq() {
    let src = r#"fn f() { let a = b"hi"; let b = b"hi"; let _x = a == b; }"#;
    let prog = parse(src).unwrap();
    let typed = analyze(&prog).unwrap();
    let ir = lower(&typed).expect("lower");
    let f = &ir.functions[0];
    let mut saw_pointer_eq = false;
    let mut saw_binary_eq = false;
    for bb in &f.blocks {
        for instr in &bb.instrs {
            match instr {
                Instr::PointerEq { .. } => saw_pointer_eq = true,
                Instr::Binary {
                    op: BinaryOp::Eq, ..
                } => saw_binary_eq = true,
                _ => {}
            }
        }
    }
    assert!(saw_pointer_eq, "expected PointerEq for blob comparison");
    assert!(
        !saw_binary_eq,
        "blob equality should not lower to integer compare"
    );
}
