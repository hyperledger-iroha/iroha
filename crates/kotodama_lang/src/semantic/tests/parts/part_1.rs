use super::*;
use crate::parser::parse_test_fragment as parse;

fn shared_struct_dag_source(levels: usize, repeated_reads: usize) -> String {
    let mut source = String::from("seiyaku SharedTypes {\n");
    for index in 0..levels {
        source.push_str(&format!(
            "struct S{index:03} {{ S{:03} left; S{:03} right; }}\n",
            index + 1,
            index + 1
        ));
    }
    source.push_str(&format!("struct S{levels:03} {{ int value; }}\n"));
    source.push_str("state StateMap<int, S000> records;\nfn repeated_reads() {\n");
    for index in 0..repeated_reads {
        source.push_str(&format!("let value{index} = records.get(0);\n"));
    }
    source.push_str("}\n}\n");
    source
}

#[test]
fn large_shared_struct_references_and_expression_checks_reuse_one_canonical_dag() {
    let source = shared_struct_dag_source(14, 128);
    let program = parse(&source).expect("parse repeated large-struct references");
    let context = SemanticContext::new();
    let typed = context
        .analyze(&program)
        .expect("canonical struct references must not multiply expanded work");

    let canonical = context.resolved_named_types.borrow();
    let Type::Struct {
        fields: canonical_fields,
        ..
    } = canonical.get("S000").expect("canonical root struct")
    else {
        panic!("S000 must resolve to a canonical product type");
    };
    let Type::StateMap(_, state_value) = &typed.states[0].ty else {
        panic!("fixture state must remain a StateMap");
    };
    let Type::Struct {
        fields: state_fields,
        ..
    } = state_value.as_ref()
    else {
        panic!("StateMap value must resolve to S000");
    };
    assert!(Arc::ptr_eq(canonical_fields, state_fields));

    let function = typed
        .items
        .iter()
        .find_map(|item| {
            let TypedItem::Function(function) = item;
            (function.name == "repeated_reads").then_some(function)
        })
        .expect("typed repeated-read function");
    let mut checked = 0_usize;
    for statement in &function.body.statements {
        let TypedStatement::Let { value, .. } = statement else {
            continue;
        };
        let Type::Option(value) = &value.ty else {
            continue;
        };
        let Type::Struct { fields, .. } = value.as_ref() else {
            continue;
        };
        assert!(Arc::ptr_eq(canonical_fields, fields));
        checked += 1;
    }
    assert_eq!(checked, 128);
}

#[test]
fn runtime_word_count_stops_at_the_fixed_register_window_for_shared_dags() {
    let source = shared_struct_dag_source(14, 0);
    let program = parse(&source).expect("parse shared word-count fixture");
    let context = SemanticContext::new();
    context
        .analyze(&program)
        .expect("shared word-count fixture must type-check");
    let canonical = context.resolved_named_types.borrow();
    let root = canonical.get("S000").expect("canonical shared root");

    assert_eq!(
        runtime_value_word_count_bounded(root, crate::regalloc::MAX_ARGUMENT_VALUES),
        Some(crate::regalloc::MAX_ARGUMENT_VALUES + 1),
        "word accounting must stop immediately after crossing the ABI window"
    );
}

#[test]
fn modest_shared_struct_references_preserve_ordinary_semantics() {
    let source = shared_struct_dag_source(8, 16);
    let program = parse(&source).expect("parse modest shared references");
    let typed = analyze(&program).expect("modest shared references must type-check");
    assert_eq!(typed.states.len(), 1);
    assert!(matches!(typed.states[0].ty, Type::StateMap(_, _)));
}

#[test]
fn compiler_owned_test_return_selector_is_reserved_for_functions() {
    assert!(is_reserved_source_declaration(
        crate::metadata::KOTO_TEST_RETURN_ENTRYPOINT,
        true
    ));
    assert!(!is_reserved_source_declaration(
        crate::metadata::KOTO_TEST_RETURN_ENTRYPOINT,
        false
    ));
}

#[test]
fn exact_amount_is_globally_retired_while_other_numeric_names_are_contextual() {
    const EXPECTED: &[&str] = &[
        "i8",
        "i16",
        "i32",
        "i64",
        "i128",
        "isize",
        "u8",
        "u16",
        "u32",
        "u64",
        "u128",
        "usize",
        "num",
        "Int",
        "Integer",
        "float",
        "f32",
        "f64",
        "Decimal",
        "Fixed",
        "FixedPoint",
        "Amount",
        "amount",
        "money",
        "Quantity",
        "number",
    ];
    assert_eq!(V1_RETIRED_NUMERIC_TYPE_NAMES, EXPECTED);
    assert_eq!(V1_FORBIDDEN_SOURCE_IDENTIFIERS, &["Amount"]);
    for name in EXPECTED {
        assert!(
            is_reserved_source_type_declaration(name),
            "retired numeric type `{name}` must remain reserved for declared types"
        );
        let globally_forbidden = *name == "Amount";
        assert_eq!(
            is_reserved_source_declaration(name, false),
            globally_forbidden,
            "unexpected value-namespace policy for retired numeric type `{name}`"
        );
        assert_eq!(
            is_reserved_source_declaration(name, true),
            globally_forbidden,
            "unexpected function-namespace policy for retired numeric type `{name}`"
        );
    }
}

#[test]
fn production_projection_accepts_registered_intrinsics_and_rejects_fabricated_calls() {
    let retained = HashSet::new();
    let removed = HashSet::new();
    let registered = [
        STATE_MAP_GET_INTRINSIC,
        LIST_LEN_INTRINSIC,
        LIST_GET_INTRINSIC,
        LIST_TRY_SET_INTRINSIC,
        LIST_TRY_PUSH_INTRINSIC,
        LIST_POP_INTRINSIC,
        LIST_CONTAINS_INTRINSIC,
        LIST_TAKE_INTRINSIC,
        LIST_ENUMERATE_INTRINSIC,
        DECIMAL_DIV_ROUND_INTRINSIC,
        QUANTITY_DIV_ROUND_INTRINSIC,
        QUANTITY_RATIO_ROUND_INTRINSIC,
        DECIMAL_TO_INT_TRUNC_INTRINSIC,
        DECIMAL_TO_INT_ROUND_INTRINSIC,
        "is_some",
        "is_none",
        "is_ok",
        "is_err",
        "unwrap_or",
        "unwrap_err_or",
    ];
    for name in registered {
        assert!(
            compiler_intrinsic_kind(name).is_some(),
            "missing compiler intrinsic registry entry for {name}"
        );
        assert!(
            is_reserved_source_declaration(name, true),
            "compiler intrinsic {name} must not be shadowable by a source function"
        );
        let expression = TypedExpr {
            expr: ExprKind::Call {
                name: name.to_owned(),
                args: Vec::new(),
            },
            ty: Type::Int,
        };
        validate_production_projection_expr(
            &expression,
            "retained_helper",
            &retained,
            &removed,
            false,
        )
        .unwrap_or_else(|error| panic!("registered intrinsic {name} was rejected: {error:?}"));
    }

    let fabricated = TypedExpr {
        expr: ExprKind::Call {
            name: "__fabricated_projection_escape".to_owned(),
            args: Vec::new(),
        },
        ty: Type::Int,
    };
    assert!(compiler_intrinsic_kind("__fabricated_projection_escape").is_none());
    assert!(!is_reserved_source_declaration(
        "__fabricated_projection_escape",
        true
    ));
    let error = validate_production_projection_expr(
        &fabricated,
        "retained_helper",
        &retained,
        &removed,
        false,
    )
    .expect_err("unregistered typed calls must fail closed");
    assert_eq!(error.code, "K2002");
    assert!(error.message.contains("__fabricated_projection_escape"));
}

#[test]
fn removed_test_function_cannot_hide_behind_an_intrinsic_name() {
    let retained = HashSet::new();
    let removed = HashSet::from(["is_some".to_owned()]);
    let expression = TypedExpr {
        expr: ExprKind::Call {
            name: "is_some".to_owned(),
            args: Vec::new(),
        },
        ty: Type::Bool,
    };
    let error = validate_production_projection_expr(
        &expression,
        "retained_helper",
        &retained,
        &removed,
        false,
    )
    .expect_err("removed test calls must take precedence over intrinsic classification");
    assert_eq!(error.code, "E_TEST_ONLY_PRODUCTION");
}

#[test]
fn pending_diagnostic_fills_first_spanless_failure_without_masking_structured_failure() {
    let source = crate::source::SourceId(9);
    let structured = crate::semantic_diagnostics::SemanticDiagnostic {
        primary: crate::source::SourceRange::new(source, crate::source::TextRange::new(1, 2)),
        labels: Vec::new(),
        fix: None,
    };
    let pending = crate::semantic_diagnostics::SemanticDiagnostic {
        primary: crate::source::SourceRange::new(source, crate::source::TextRange::new(3, 4)),
        labels: Vec::new(),
        fix: None,
    };
    let failure = |code, diagnostic| SemanticFailure {
        error: SemanticError {
            code,
            message: "localized text".to_owned(),
        },
        location: None,
        diagnostic,
    };
    let mut failures = SemanticFailures {
        failures: vec![
            failure("E_FIRST", Some(structured.clone())),
            failure("E_SECOND", None),
            failure("E_THIRD", None),
        ],
    };

    attach_pending_diagnostic(&mut failures, Some(pending.clone()));

    assert_eq!(failures.failures[0].diagnostic, Some(structured));
    assert_eq!(failures.failures[1].diagnostic, Some(pending));
    assert!(failures.failures[2].diagnostic.is_none());
}

fn sample_account_literal() -> String {
    iroha_data_model::account::AccountId::new(
        "ed0120A98BAFB0663CE08D75EBD506FEC38A84E576A7C9B0897693ED4B04FD9EF2D18D"
            .parse()
            .expect("public key"),
    )
    .to_string()
}

fn analyze_test(program: &Program) -> Result<TypedProgram, SemanticError> {
    SemanticContext::with_capabilities(false, true).analyze(program)
}

fn analyze_error(source: &str) -> SemanticError {
    let program = parse(source).expect("source should parse");
    analyze(&program).expect_err("semantic analysis should reject source")
}

fn returned_expr(source: &str) -> TypedExpr {
    let program = parse(source).expect("source should parse");
    let typed = analyze(&program).expect("source should analyze");
    typed
        .items
        .into_iter()
        .find_map(|item| {
            let TypedItem::Function(function) = item;
            function.body.statements.into_iter().find_map(|statement| {
                if let TypedStatement::Return(Some(expr)) = statement {
                    Some(expr)
                } else {
                    None
                }
            })
        })
        .expect("function return expression")
}

fn function_tail(source: &str) -> TypedExpr {
    let program = parse(source).expect("source should parse");
    let typed = analyze(&program).expect("source should analyze");
    let TypedItem::Function(function) = typed.items.into_iter().next().expect("function item");
    *function.body.tail.expect("function tail expression")
}

#[test]
fn list_literals_infer_exact_or_contextual_capacity() {
    let exact = function_tail("fn exact() -> List<int, 2> { [1, 2] }");
    assert_eq!(exact.ty, Type::List(Box::new(Type::Int), 2));
    assert!(matches!(exact.expr, ExprKind::List(ref items) if items.len() == 2));

    let contextual = function_tail("fn wider() -> List<int, 8> { [1, 2] }");
    assert_eq!(contextual.ty, Type::List(Box::new(Type::Int), 8));

    let inferred_program =
        parse("fn inferred() { let values = [1, 2, 3]; }").expect("parse inferred List");
    let inferred = analyze(&inferred_program).expect("analyze inferred List");
    let TypedItem::Function(function) = &inferred.items[0];
    let TypedStatement::Let { value, .. } = &function.body.statements[0] else {
        panic!("expected List binding");
    };
    assert_eq!(value.ty, Type::List(Box::new(Type::Int), 3));
}

#[test]
fn empty_and_oversized_list_literals_fail_closed() {
    let empty = function_tail("fn empty() -> List<int, 4> { [] }");
    assert_eq!(empty.ty, Type::List(Box::new(Type::Int), 4));

    let error = analyze_error("fn missing_context() { let values = []; }");
    assert_eq!(error.code, "E_LIST_EMPTY_CONTEXT");

    let values = std::iter::repeat_n("1", 65).collect::<Vec<_>>().join(", ");
    let error = analyze_error(&format!("fn oversized() {{ let values = [{values}]; }}"));
    assert_eq!(error.code, "E_LIST_CAPACITY");
}

#[test]
fn contextual_empty_lists_and_one_word_sum_handles_remain_valid() {
    let ordinary = function_tail("fn empty() -> List<int, 4> { [] }");
    assert_eq!(ordinary.ty, Type::List(Box::new(Type::Int), 4));

    let sum_handle =
        function_tail("struct Empty {} fn values() -> List<Option<Empty>, 1> { [Option::none] }");
    assert_eq!(
        sum_handle.ty,
        Type::List(
            Box::new(Type::Option(Box::new(Type::Struct {
                name: "Empty".into(),
                fields: Arc::from(Vec::new()),
            }))),
            1,
        )
    );

    let forward = function_tail(
        "struct Holder { List<Value, 1> values } struct Value { int item } fn values() -> List<Value, 1> { [Value { item: 1 }] }",
    );
    assert!(matches!(forward.ty, Type::List(_, 1)));
}

#[test]
fn native_json_rejects_decoded_duplicate_keys_and_oversized_nodes() {
    let error = analyze_error(include_str!(
        "../../test_sources/native_json_rejects_decoded_duplicate_keys_and_oversized_nodes_1.ko"
    ));
    assert_eq!(error.code, "E_JSON_DUPLICATE_KEY");

    let object_entries = (0..65)
        .map(|index| format!("key{index}: {index}"))
        .collect::<Vec<_>>()
        .join(", ");
    let error = analyze_error(&format!(
        "fn oversized_object() -> Json {{ json {{ {object_entries} }} }}"
    ));
    assert_eq!(error.code, "E_JSON_CAPACITY");

    let array_elements = (0..65)
        .map(|index| index.to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let error = analyze_error(&format!(
        "fn oversized_array() -> Json {{ json [{array_elements}] }}"
    ));
    assert_eq!(error.code, "E_JSON_CAPACITY");
}

#[test]
fn json_parse_requires_a_direct_literal_but_native_json_remains_typed() {
    for source in [
        include_str!(
            "../../test_sources/json_parse_requires_a_direct_literal_but_native_json_remains_typed_1.ko"
        ),
        include_str!(
            "../../test_sources/json_parse_requires_a_direct_literal_but_native_json_remains_typed_2.ko"
        ),
        include_str!(
            "../../test_sources/json_parse_requires_a_direct_literal_but_native_json_remains_typed_3.ko"
        ),
    ] {
        let dynamic = analyze_error(source);
        assert_eq!(dynamic.code, "E_JSON_LITERAL_REQUIRED", "{source}");
        assert_eq!(dynamic.message, JSON_LITERAL_REQUIRED_MESSAGE, "{source}");
    }

    let native = parse(include_str!(
        "../../test_sources/json_parse_requires_a_direct_literal_but_native_json_remains_typed_4.ko"
    ))
    .expect("lowercase typed native JSON source should parse");
    analyze(&native).expect("lowercase typed native JSON must remain available");
}

#[test]
fn native_json_rejects_recursive_schema_limits_during_semantic_checking() {
    let children = std::iter::repeat_n("json [1, 2, 3, 4]", 64)
        .collect::<Vec<_>>()
        .join(", ");
    let expression = format!("json [{children}]");
    let error = analyze_error(&format!(
        "fn recursively_oversized() -> Json {{ {expression} }}"
    ));
    assert_eq!(error.code, "E_JSON_SCHEMA_LIMIT", "{}", error.message);
    assert!(error.message.contains("V1"));

    let long_keys = (0..64)
        .map(|index| format!("\"key{index}{}\": {index}", "x".repeat(1_100)))
        .collect::<Vec<_>>()
        .join(", ");
    let error = analyze_error(&format!(
        "fn byte_oversized() -> Json {{ json {{ {long_keys} }} }}"
    ));
    assert_eq!(error.code, "E_JSON_SCHEMA_LIMIT", "{}", error.message);
    assert!(error.message.contains("byte limit"), "{}", error.message);
}

#[test]
fn list_comprehensions_preserve_the_proven_source_maximum() {
    let expression = function_tail(
        "fn doubled() -> List<int, 8> { let List<int, 8> source = [1, 2]; [value * 2 for value in source if value > 0] }",
    );
    assert_eq!(expression.ty, Type::List(Box::new(Type::Int), 8));
    assert!(matches!(
        expression.expr,
        ExprKind::ListComprehension { .. }
    ));

    let error = analyze_error(
        "fn too_small() -> List<int, 4> { let List<int, 8> source = [1, 2]; [value for value in source if false] }",
    );
    assert_eq!(error.code, "E_LIST_COMPREHENSION_CAPACITY");
    assert!(error.message.contains("filters do not reduce"));
}

#[test]
fn lists_allow_nested_structures_but_reject_resource_handles() {
    let nested = function_tail(
        "struct Pair { int left, bool right } fn nested() -> List<List<Pair, 2>, 2> { [[Pair { left: 1, right: true }]] }",
    );
    assert!(matches!(nested.ty, Type::List(_, 2)));

    let error =
        analyze_error("fn resources(List<Option<StateMap<int, int>>, 2> value) { return; }");
    assert_eq!(error.code, "E_LIST_RESOURCE_ELEMENT");

    let secret_source = "fn resources(List<Option<Secret<int>>, 2> value) { let ignored = value; }";
    let secret_program = parse(secret_source).expect("secret List source should parse");
    let error = SemanticContext::with_zk_enabled(true)
        .analyze(&secret_program)
        .expect_err("nested Secret handles must not become List elements");
    assert_eq!(error.code, "E_LIST_RESOURCE_ELEMENT");
}

#[test]
fn every_list_method_has_a_typed_safe_surface() {
    let program = parse(
        "fn methods() -> List<(int, int), 4> {\
                 var List<int, 4> values = [1, 2];\
                 let length = values.len();\
                 let Option<int> first = values.get(0);\
                 let changed = values.try_set(index: 0, value: 3);\
                 let pushed = values.try_push(4);\
                 let has_three = values.contains(3);\
                 let Option<int> removed = values.pop();\
                 let List<int, 2> head = values.take(2);\
                 values.enumerate()\
             }",
    )
    .expect("parse List methods");
    let typed = analyze(&program).expect("analyze List methods");
    let TypedItem::Function(function) = &typed.items[0];
    assert_eq!(
        function.body.tail.as_ref().expect("enumerate tail").ty,
        Type::List(Box::new(Type::Tuple(vec![Type::Int, Type::Int])), 4)
    );

    let error =
        analyze_error("fn immutable() { let List<int, 2> values = [1]; values.try_push(2); }");
    assert_eq!(error.code, "E_LIST_MUTABLE_RECEIVER");

    let error = analyze_error("fn temporary() { let pushed = [1].try_push(2); }");
    assert_eq!(error.code, "E_LIST_MUTABLE_RECEIVER");

    let error =
        analyze_error("fn ambiguous() { var List<int, 2> values = [1]; values.try_set(0, 1); }");
    assert_eq!(error.code, "E_NAMED_ARGUMENTS_REQUIRED");

    analyze(
        &parse("fn distinct() { var List<string, 2> values = [\"a\"]; values.try_set(0, \"b\"); }")
            .expect("parse distinct List.try_set types"),
    )
    .expect("distinct index/value types may remain positional");
}

#[test]
fn sourced_mutable_list_receiver_retains_its_binding_identity() {
    let source = crate::source::SourceFile::new(
        crate::source::SourceId(41),
        "mutable-list.ko",
        "seiyaku Lists { view fn main() { var List<int, 2> values = [1]; values.try_push(2); } }",
    );
    let (spanned, _) =
        crate::parser::parse_source_spanned(&source, crate::source::FrontendBudget::v1())
            .expect("parse sourced mutable List receiver");
    analyze(&spanned.program).expect("source provenance must not hide the mutable binding");
}

#[test]
fn list_mutability_does_not_leak_between_sibling_lexical_bindings() {
    for (index, body) in [
            "if flag { var List<int, 2> values = [1]; } else { let List<int, 2> values = [1]; values.try_push(2); }",
            "if flag { let List<int, 2> values = [1]; values.try_push(2); } else { var List<int, 2> values = [1]; }",
        ]
        .into_iter()
        .enumerate()
        {
            let text = format!("seiyaku Lists {{ view fn main(bool flag) {{ {body} }} }}");

            let raw = parse(&text).expect("parse raw sibling List bindings");
            let raw_error =
                analyze(&raw).expect_err("raw-AST fallback must preserve lexical mutability");
            assert_eq!(raw_error.code, "E_LIST_MUTABLE_RECEIVER", "{body}");

            let source = crate::source::SourceFile::new(
                crate::source::SourceId(42 + index as u32),
                format!("list-sibling-{index}.ko"),
                text,
            );
            let (spanned, _) =
                crate::parser::parse_source_spanned(&source, crate::source::FrontendBudget::v1())
                    .expect("parse sourced sibling List bindings");
            let resolved =
                crate::resolved::resolve(spanned, &source).expect("resolve sibling bindings");
            let resolved_error = SemanticContext::new()
                .analyze_resolved(&resolved)
                .expect_err("BindingId mutability must reject the immutable sibling");
            assert!(
                resolved_error
                    .failures
                    .iter()
                    .any(|failure| failure.error.code == "E_LIST_MUTABLE_RECEIVER"),
                "{body}: {resolved_error:?}"
            );
        }
}

#[test]
fn list_take_accepts_zero_and_rejects_limits_above_source_capacity() {
    let zero = function_tail(
        "fn zero() -> List<int, 1> { let List<int, 4> values = [1, 2]; values.take(0) }",
    );
    assert_eq!(zero.ty, Type::List(Box::new(Type::Int), 1));

    for (source, code) in [
        (
            "fn above_source() { let List<int, 1> values = [1]; let head = values.take(2); }",
            "E_LIST_TAKE_LIMIT",
        ),
        (
            "fn large() { let values = [1]; let head = values.take(65); }",
            "E_LIST_TAKE_LIMIT",
        ),
        (
            "fn dynamic() { let values = [1]; let limit = 1; let head = values.take(limit); }",
            "E_LIST_TAKE_CONST",
        ),
    ] {
        let error = analyze_error(source);
        assert_eq!(error.code, code, "{}", error.message);
    }
}

#[test]
fn list_contains_accepts_recursive_durable_aggregates() {
    let expression = function_tail(include_str!(
        "../../test_sources/list_contains_accepts_recursive_durable_aggregates_1.ko"
    ));
    assert_eq!(expression.ty, Type::Bool);
    assert!(
        matches!(expression.expr, ExprKind::Call { ref name, .. } if name == LIST_CONTAINS_INTRINSIC)
    );
}

#[test]
fn decimal_literals_are_exact_canonical_and_preserve_source_spelling() {
    for (spelling, canonical) in [
        ("0.0", "0"),
        ("1.250_0", "1.25"),
        ("1e3", "1000"),
        ("1.5e-3", "0.0015"),
        ("12.00e+2", "1200"),
    ] {
        let expression = returned_expr(&format!("fn value() -> decimal {{ return {spelling}; }}"));
        let ExprKind::DecimalLiteral {
            value,
            spelling: retained,
        } = expression.expr
        else {
            panic!("expected exact decimal literal for {spelling}");
        };
        assert_eq!(retained, spelling);
        assert_eq!(value.to_string(), canonical);
    }
}

#[test]
fn decimal_literal_normalizes_before_enforcing_scale_twenty_eight() {
    let removable = format!("0.{}10", "0".repeat(27));
    let expression = returned_expr(&format!("fn value() -> decimal {{ return {removable}; }}"));
    let ExprKind::DecimalLiteral { value, .. } = expression.expr else {
        panic!("expected normalized decimal literal");
    };
    assert_eq!(value.mantissa().to_string(), "1");
    assert_eq!(value.scale(), 28);

    let zero = format!("0.{}", "0".repeat(80));
    let expression = returned_expr(&format!("fn value() -> decimal {{ return {zero}; }}"));
    let ExprKind::DecimalLiteral { value, .. } = expression.expr else {
        panic!("expected canonical zero");
    };
    assert!(value.is_zero());
    assert_eq!(value.scale(), 0);

    let nonremovable = format!("0.{}1", "0".repeat(28));
    let error = analyze_error(&format!(
        "fn value() -> decimal {{ return {nonremovable}; }}"
    ));
    assert_eq!(error.code, "E_DECIMAL_SCALE_OVERFLOW");
}

#[test]
fn int_literal_accepts_both_signed_512_bit_endpoints_and_rejects_neighbors() {
    fn decimal_plus_one(value: &str) -> String {
        let mut digits = value.as_bytes().to_vec();
        let mut carry = true;
        for digit in digits.iter_mut().rev() {
            if !carry {
                break;
            }
            if *digit == b'9' {
                *digit = b'0';
            } else {
                *digit += 1;
                carry = false;
            }
        }
        if carry {
            digits.insert(0, b'1');
        }
        String::from_utf8(digits).expect("decimal digits")
    }

    let mut maximum_bytes = vec![0xff; 64];
    maximum_bytes[63] = 0x7f;
    let maximum = BigInt::from_twos_bytes(&maximum_bytes).expect("signed 512-bit maximum");
    let mut minimum_bytes = vec![0; 64];
    minimum_bytes[63] = 0x80;
    let minimum = BigInt::from_twos_bytes(&minimum_bytes).expect("signed 512-bit minimum");

    let maximum_expression = returned_expr(&format!("fn value() -> int {{ return {maximum}; }}"));
    assert!(matches!(maximum_expression.expr, ExprKind::IntLiteral(value) if value == maximum));
    let minimum_expression = returned_expr(&format!("fn value() -> int {{ return {minimum}; }}"));
    assert!(matches!(minimum_expression.expr, ExprKind::IntLiteral(value) if value == minimum));

    let above = decimal_plus_one(&maximum.to_string());
    let below_magnitude = decimal_plus_one(minimum.to_string().trim_start_matches('-'));
    for source in [
        format!("fn value() -> int {{ return {above}; }}"),
        format!("fn value() -> int {{ return -{below_magnitude}; }}"),
    ] {
        let error = parse(&source).expect_err("neighbor outside signed 512-bit range");
        assert!(error.contains("E_INT_LITERAL_OVERFLOW"), "{error}");
    }
}

#[test]
fn decimal_literal_accepts_signed_minimum_after_combining_unary_minus() {
    let mut minimum_bytes = vec![0; MAX_MANTISSA_BYTES];
    minimum_bytes[MAX_MANTISSA_BYTES - 1] = 0x80;
    let minimum = BigInt::from_twos_bytes(&minimum_bytes).expect("signed 512-bit minimum");
    let magnitude = minimum.to_string().trim_start_matches('-').to_owned();

    let expression = returned_expr(&format!(
        "fn value() -> decimal {{ return -{magnitude}.0; }}"
    ));
    assert!(matches!(
        expression.expr,
        ExprKind::DecimalLiteral { ref value, .. }
            if value.mantissa() == &minimum && value.scale() == 0
    ));

    let error = analyze_error(&format!(
        "fn value() -> decimal {{ return {magnitude}.0; }}"
    ));
    assert_eq!(error.code, "E_DECIMAL_MANTISSA_OVERFLOW");
}

#[test]
fn decimal_literal_ignores_leading_zeroes_before_width_checks() {
    let expression = returned_expr(&format!(
        "fn value() -> decimal {{ return {}1e1; }}",
        "0".repeat(1_000)
    ));
    assert!(matches!(
        expression.expr,
        ExprKind::DecimalLiteral { ref value, .. } if value.to_string() == "10"
    ));
}

#[test]
fn exact_constant_numeric_arithmetic_uses_runtime_primitives() {
    for (source, expected) in [
        ("1.20 + 2.3", "3.5"),
        ("5.0 - 1.25", "3.75"),
        ("1.5 * 2.0", "3"),
        ("1.0 / 8.0", "0.125"),
    ] {
        let expression = returned_expr(&format!("fn value() -> decimal {{ return {source}; }}"));
        let ExprKind::DecimalLiteral { value, .. } = expression.expr else {
            panic!("constant decimal expression {source} must fold");
        };
        assert_eq!(value.to_string(), expected);
    }

    for (source, expected_code) in [
        (
            "fn value() -> quantity { return 1 - 2; }",
            "E_QUANTITY_UNDERFLOW",
        ),
        (
            "fn value() -> decimal { return 1.0 / 0.0; }",
            "E_DIVISION_BY_ZERO",
        ),
        (
            "fn value() -> decimal { return 1.0 / 3.0; }",
            "E_REPEATING_DECIMAL",
        ),
        (
            "fn value() -> decimal { return 0.000000000000001 * 0.000000000000001; }",
            "E_DECIMAL_SCALE_OVERFLOW",
        ),
    ] {
        let error = analyze_error(source);
        assert_eq!(error.code, expected_code, "{}", error.message);
    }
}

#[test]
fn exact_literals_inherit_decimal_and_quantity_expression_context() {
    let program = parse(
        "const decimal EIGHTH = 1 / 8; \
             fn value(quantity balance) -> (bool, quantity, quantity) { \
                 return (balance == 0, balance + 1, balance * 2); \
             } \
             fn tuple_literals() -> (decimal, quantity) { \
                 return (1 / 8, 2); \
             }",
    )
    .expect("parse contextual numeric literals");
    analyze(&program).expect("exact literals must inherit their numeric expression context");

    let repeating = analyze_error("const decimal THIRD = 1 / 3;");
    assert_eq!(repeating.code, "E_REPEATING_DECIMAL");

    let underflow = analyze_error("const quantity INVALID = 1 - 2;");
    assert_eq!(underflow.code, "E_QUANTITY_UNDERFLOW");

    let negative = analyze_error("const quantity INVALID = -1;");
    assert_eq!(negative.code, "E_NEGATIVE_QUANTITY");

    let scaled = returned_expr("fn scaled(quantity balance) -> quantity { return balance / 2; }");
    assert_eq!(scaled.ty, Type::Quantity);
    let ratio = returned_expr("fn ratio(quantity balance) -> decimal { return balance / 2; }");
    assert_eq!(ratio.ty, Type::Decimal);
}

include!("../numeric_rounding_modes.rs");

#[test]
fn unknown_rounding_spellings_are_rejected() {
    for mode in ["nearest", "bankers", "nearest_toward"] {
        let error = analyze_error(&format!(
            "fn value() -> decimal {{ 1.0.div_round(\
                    divisor: 8.0, scale: 2, mode: Rounding::{mode}) }}"
        ));
        assert_eq!(error.code, "E_NUMERIC_ROUNDING_MODE", "mode={mode}");
        assert_eq!(
            error.message,
            format!(
                "decimal.div_round mode must be one of {}",
                V1_ROUNDING_PATHS.join(", ")
            ),
            "mode={mode}",
        );
    }
}

#[test]
fn rounded_numeric_methods_reject_noncanonical_signatures() {
    let positional = analyze_error(
        "fn value(decimal input) -> decimal { \
                input.div_round(2.0, 2, Rounding::nearest_even) }",
    );
    assert_eq!(positional.code, "E_NAMED_ARGUMENTS_REQUIRED");

    let int_receiver = analyze_error(
        "fn value(int input) -> decimal { \
                input.div_round( \
                    divisor: 2.0, scale: 2, mode: Rounding::nearest_even) }",
    );
    assert_eq!(int_receiver.code, "E_NUMERIC_ROUND_RECEIVER");

    let decimal_ratio = analyze_error(
        "fn value(decimal input, quantity divisor) -> decimal { \
                input.ratio_round( \
                    divisor: divisor, scale: 2, mode: Rounding::nearest_even) }",
    );
    assert_eq!(decimal_ratio.code, "E_NUMERIC_ROUND_RECEIVER");

    for scale in ["-1", "29"] {
        let error = analyze_error(&format!(
            "fn value(decimal input) -> decimal {{ \
                    input.div_round( \
                        divisor: 2.0, scale: {scale}, mode: Rounding::nearest_even) }}"
        ));
        assert_eq!(error.code, "E_INVALID_SCALE", "scale={scale}");
    }
}

#[test]
fn named_numeric_conversions_preserve_failure_and_rounding_policy() {
    let recoverable = returned_expr(
        "fn convert(decimal value) -> Result<quantity, int> { \
                return quantity::try_from_decimal(value: value); }",
    );
    assert_eq!(
        recoverable.ty,
        Type::Result(Box::new(Type::Quantity), Box::new(Type::Int))
    );
    assert!(matches!(recoverable.expr, ExprKind::NumericTryCast { .. }));

    let truncated =
        returned_expr("fn value() -> int { return decimal::to_int_trunc(value: -1.9); }");
    assert!(
        matches!(truncated.expr, ExprKind::IntLiteral(ref value) if value.try_to_i64() == Some(-1))
    );
    let rounded = returned_expr(
        "fn value() -> int { return decimal::to_int_round(\
                value: 2.5, mode: Rounding::nearest_even); }",
    );
    assert!(
        matches!(rounded.expr, ExprKind::IntLiteral(ref value) if value.try_to_i64() == Some(2))
    );
}

#[test]
fn named_struct_fields_retain_source_evaluation_order() {
    let expr = returned_expr(
        "struct Transfer { int source, string destination, quantity amount } fn build() -> Transfer { return Transfer { amount: 10, destination: \"sink\", source: 7 }; }",
    );
    assert!(matches!(expr.ty, Type::Struct { ref name, .. } if name == "Transfer"));
    let ExprKind::StructLiteral { name, fields } = expr.expr else {
        panic!("expected typed struct literal");
    };
    assert_eq!(name, "Transfer");
    assert_eq!(
        fields
            .iter()
            .map(|(field, _)| field.as_str())
            .collect::<Vec<_>>(),
        ["amount", "destination", "source"]
    );
    assert!(matches!(fields[0].1.expr, ExprKind::DecimalLiteral { .. }));
    assert!(matches!(fields[1].1.expr, ExprKind::String(ref value) if value == "sink"));
    assert!(
        matches!(fields[2].1.expr, ExprKind::IntLiteral(ref value) if value == &BigInt::from(7_i64))
    );
}

#[test]
fn named_user_call_arguments_are_reordered_to_parameter_order() {
    let program = parse(
            "fn target(int first, string second) -> int { return first; } fn main() -> int { return target(second: \"two\", first: 1); }",
        )
        .expect("parse named user call");
    let typed = analyze(&program).expect("analyze named user call");
    let main = typed
        .items
        .into_iter()
        .find_map(|item| {
            let TypedItem::Function(function) = item;
            (function.name == "main").then_some(function)
        })
        .expect("main function");
    let TypedStatement::Return(Some(call)) = &main.body.statements[0] else {
        panic!("expected returned call");
    };
    let ExprKind::NamedCall {
        args,
        evaluation_order,
        ..
    } = &call.expr
    else {
        panic!("expected typed call");
    };
    assert!(matches!(args[0].expr, ExprKind::IntLiteral(ref value) if value == &BigInt::one()));
    assert!(matches!(args[1].expr, ExprKind::String(ref value) if value == "two"));
    assert_eq!(evaluation_order, &[1, 0]);
}

#[test]
fn named_argument_plans_reject_optional_holes_without_compacting_abi_slots() {
    let parameters = vec![
        "required".to_owned(),
        "first_optional".to_owned(),
        "second_optional".to_owned(),
    ];
    let required = [true, false, false];
    let args = vec![
        Expr::IntLiteral(BigInt::one()),
        Expr::IntLiteral(BigInt::from(3_u32)),
    ];
    let names = vec!["required".to_owned(), "second_optional".to_owned()];
    let error = reorder_call_arguments(
        "internal_optional_fixture",
        &args,
        Some(&names),
        false,
        &parameters,
        &required,
        None,
    )
    .expect_err("a later optional argument cannot occupy an earlier omitted ABI slot");
    assert_eq!(error.code, "E_NAMED_ARGUMENT_HOLE");
    assert!(error.message.contains("first_optional"));
    assert!(error.message.contains("second_optional"));

    let trailing_names = vec!["required".to_owned()];
    let trailing = reorder_call_arguments(
        "internal_optional_fixture",
        &args[..1],
        Some(&trailing_names),
        false,
        &parameters,
        &required,
        None,
    )
    .expect("omitting only a trailing optional suffix remains canonical");
    assert_eq!(trailing.ordered.len(), 1);
    assert_eq!(trailing.evaluation_order, [0]);

    let interior_optional_parameters = vec![
        "required".to_owned(),
        "optional_payload".to_owned(),
        "required_trailer".to_owned(),
    ];
    let interior_required = [true, false, true];
    let interior_args = vec![
        Expr::IntLiteral(BigInt::one()),
        Expr::IntLiteral(BigInt::from(2_u32)),
    ];
    let interior_names = vec!["required".to_owned(), "required_trailer".to_owned()];
    let interior = reorder_call_arguments(
        "compacted_optional_fixture",
        &interior_args,
        Some(&interior_names),
        false,
        &interior_optional_parameters,
        &interior_required,
        None,
    )
    .expect("a required trailer unambiguously follows an omitted optional payload");
    assert_eq!(interior.ordered.len(), 2);
    assert_eq!(interior.evaluation_order, [0, 1]);
}

#[test]
fn error_codes_are_contract_global_and_require_is_typed() {
    let duplicate = analyze_error(
        "error enum Payment { Unauthorized = 1001 } \
             error enum Settlement { Expired = 1001 }",
    );
    assert_eq!(
        duplicate.message,
        "error code 1001 is assigned to both `Payment::Unauthorized` and `Settlement::Expired`"
    );

    let accepted = parse(
        "error enum Payment { Unauthorized = 1001 } \
             fn pay(bool allowed) { require(allowed, Payment::Unauthorized); }",
    )
    .expect("parse typed require");
    let typed = analyze(&accepted).expect("declared error variant is accepted");
    assert_eq!(typed.error_codes.len(), 1);
    assert_eq!(typed.error_codes[0].namespace, "Payment");
    assert_eq!(typed.error_codes[0].name, "Unauthorized");
    assert_eq!(typed.error_codes[0].code, 1001);

    for invalid in [
        "require(true);",
        "require(true, 1001);",
        "require(true, \"unauthorized\");",
        "require(true, Payment::Missing);",
    ] {
        let program = parse(&format!(
            "error enum Payment {{ Unauthorized = 1001 }} fn pay() {{ {invalid} }}"
        ))
        .expect("invalid require shape still parses");
        let error = analyze(&program).expect_err("untyped require must fail");
        assert!(
            error.message.contains("require") || error.message.contains("error variant"),
            "unexpected error for `{invalid}`: {error:?}"
        );
    }
}

#[test]
fn semantic_analysis_rejects_ast_parameters_without_types() {
    let mut program = parse("fn f(int value) {}").expect("parse typed parameter");
    let Item::Function(function) = &mut program.items[0] else {
        panic!("expected function")
    };
    function.params[0].ty = None;
    let err = analyze(&program).expect_err("typeless parameter AST must be rejected");
    assert_eq!(err.message, "parameter `value` requires an explicit type");
}

#[test]
fn semantic_analysis_rejects_ast_consts_without_types() {
    let mut program = parse("const int VALUE = 1;").expect("parse typed const");
    let Item::Const(declaration) = &mut program.items[0] else {
        panic!("expected const")
    };
    declaration.ty = None;
    let err = analyze(&program).expect_err("typeless const AST must be rejected");
    assert_eq!(err.message, "const `VALUE` requires an explicit type");
}

#[test]
fn opaque_host_capability_types_are_not_source_types() {
    for name in [
        "AxtDescriptor",
        "AssetHandle",
        "ProofBlob",
        "SoracloudRequest",
        "SoracloudResponse",
    ] {
        let error = analyze_error(&format!("fn f({name} value) {{}}"));
        assert_eq!(error.message, format!("unknown type `{name}`"));
    }
}

#[test]
fn option_and_result_type_expressions_are_recognized() {
    let context = SemanticContext::new();
    let option = TypeExpr::Generic {
        base: "Option".into(),
        args: vec![TypeExpr::Path("int".into())],
    };
    assert_eq!(
        convert_type_expr(&context, &option).expect("Option type"),
        Type::Option(Box::new(Type::Int))
    );

    let result = TypeExpr::Generic {
        base: "Result".into(),
        args: vec![TypeExpr::Path("int".into()), TypeExpr::Path("bool".into())],
    };
    assert_eq!(
        convert_type_expr(&context, &result).expect("Result type"),
        Type::Result(Box::new(Type::Int), Box::new(Type::Bool))
    );

    let helpers = parse(
        "fn option_helper(Option<int> value) {} \
             fn result_helper(Result<int, bool> value) {}",
    )
    .expect("private helper types parse");
    analyze(&helpers).expect("private helpers accept Option/Result parameters");

    let public = parse(
            "seiyaku Demo { kotoage fn call(Option<int> value, Result<int, bool> outcome) authorize(\"Call\") {} }",
        )
        .expect("public sum parameters parse");
    analyze(&public).expect("one-shot V1 argument records support Option and Result");

    let unsupported = analyze_error(
        "seiyaku Demo { kotoage fn call(StateMap<int, int> value) authorize(\"Call\") {} }",
    );
    assert!(
        unsupported
            .message
            .contains("unsupported V1 boundary type `StateMap<int, int>`"),
        "unexpected error: {}",
        unsupported.message
    );
}

#[test]
fn reusable_context_clears_all_declaration_registries() {
    let context = SemanticContext::new();
    let declared = parse(
        "struct SessionOnly { int value; } \
             fn read(SessionOnly value) -> int { return value.value; }",
    )
    .expect("declared source");
    context.analyze(&declared).expect("first analysis");

    let undeclared = parse("fn read(SessionOnly value) -> int { return value.value; }")
        .expect("undeclared source parses");
    let error = context
        .analyze(&undeclared)
        .expect_err("the previous source's type must not leak");
    assert_eq!(error.message, "unknown type `SessionOnly`");

    context
        .analyze(&declared)
        .expect("context remains reusable after a failed analysis");
}

#[test]
fn internal_named_struct_references_are_nominal() {
    let alpha = Type::NamedStruct("Alpha".to_string());
    let another_alpha = Type::NamedStruct("Alpha".to_string());
    let beta = Type::NamedStruct("Beta".to_string());

    ensure_assignable(&alpha, &another_alpha)
        .expect("same named struct reference should be assignable");
    let err = ensure_assignable(&alpha, &beta)
        .expect_err("unrelated named struct references must not be assignable");
    assert!(err.message.contains("expected Alpha, got Beta"));
}

#[test]
fn tuple_bindings_flatten_members() {
    let program = parse("fn f() { let pair = (1, 2); } ").unwrap();
    let typed = analyze(&program).expect("analysis ok");
    let TypedItem::Function(func) = &typed.items[0];
    let names: Vec<String> = func
        .body
        .statements
        .iter()
        .filter_map(|stmt| match stmt {
            TypedStatement::Let { name, .. } => Some(name.clone()),
            _ => None,
        })
        .collect();
    let suffixes: Vec<String> = names
        .into_iter()
        .map(|name| name.rsplit("::").next().unwrap().to_string())
        .collect();
    assert_eq!(suffixes, vec!["pair", "pair#0", "pair#1"]);
}

#[test]
fn struct_destructuring_uses_declaration_order_for_out_of_order_literals() {
    let program = parse(
        "struct Pair { int first, string second } \
             fn f() { \
                 let pair = Pair { second: \"two\", first: 1 }; \
                 let (left, right) = Pair { second: \"four\", first: 3 }; \
             }",
    )
    .expect("parse named struct literals");
    let typed = analyze(&program).expect("analyze named struct literals");
    let TypedItem::Function(function) = &typed.items[0];

    let binding = |suffix: &str| {
        function
            .body
            .statements
            .iter()
            .find_map(|statement| match statement {
                TypedStatement::Let { name, value } if name.rsplit("::").next() == Some(suffix) => {
                    Some(value)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing binding `{suffix}`"))
    };

    let is_projection = |value: &TypedExpr, base: Option<&str>, index: &str| {
        matches!(
            &value.expr,
            ExprKind::Member { object, field }
                if field == index
                    && matches!(
                        object.kind(),
                        ExprKind::Ident(name)
                            if base.is_none_or(|base| {
                                name.rsplit("::").next() == Some(base)
                            })
                    )
        )
    };
    assert!(is_projection(binding("pair#0"), Some("pair"), "0"));
    assert!(is_projection(binding("pair#1"), Some("pair"), "1"));
    assert!(is_projection(binding("left"), None, "0"));
    assert!(is_projection(binding("right"), None, "1"));
}

#[test]
fn static_state_map_iteration_limit_is_inclusive_and_fail_closed() {
    for iteration in ["M.take(64)", "M.range(10, 74)"] {
        let program = parse(&format!(
            "state StateMap<int, int> M; \
                 fn main() {{ for (key, value) in {iteration} {{ let _value = value; }} }}"
        ))
        .expect("boundary iteration source parses");
        analyze(&program).unwrap_or_else(|error| {
            panic!("boundary iteration `{iteration}` must be accepted: {error:?}")
        });
    }

    for (iteration, expected_form) in [
        ("M.take(65)", "StateMap.take(N)"),
        ("M.range(10, 75)", "StateMap.range(start, end)"),
    ] {
        let program = parse(&format!(
            "state StateMap<int, int> M; \
                 fn main() {{ for (key, value) in {iteration} {{ let _value = value; }} }}"
        ))
        .expect("over-limit iteration source parses");
        let error = analyze(&program).expect_err("bound above 64 must fail semantically");
        assert_eq!(error.code, "E_ITERATION_LIMIT");
        assert_eq!(
            error.message,
            format!("`{expected_form}` span 65 exceeds the Kotodama V1 limit 64")
        );
    }
}

#[test]
fn manually_constructed_while_ast_cannot_bypass_v1_frontend_rules() {
    let mut program = parse("fn f() {}").expect("parse base program");
    let Item::Function(function) = &mut program.items[0] else {
        panic!("expected function item");
    };
    function.body.statements.push(Statement::While {
        cond: Expr::Bool(true),
        body: Block {
            statements: Vec::new(),
            tail: None,
        },
    });
    let error = analyze(&program).expect_err("while AST must fail closed");
    assert_eq!(error.code, "E_UNBOUNDED_LOOP");
}

#[test]
fn manually_constructed_dynamic_for_ast_cannot_bypass_v1_frontend_rules() {
    let mut program = parse("fn f() {}").expect("parse base program");
    let Item::Function(function) = &mut program.items[0] else {
        panic!("expected function item");
    };
    function.body.statements.push(Statement::For {
        line: 1,
        init: Some(Box::new(Statement::Let {
            mutable: true,
            pat: Pattern::Name("i".to_owned()),
            ty: None,
            value: Expr::IntLiteral(BigInt::zero()),
        })),
        cond: Some(Expr::Binary {
            op: BinaryOp::Lt,
            left: Box::new(Expr::Ident("i".to_owned())),
            right: Box::new(Expr::Ident("dynamic_bound".to_owned())),
        }),
        step: Some(Box::new(Statement::Assign {
            name: "i".to_owned(),
            value: Expr::Binary {
                op: BinaryOp::Add,
                left: Box::new(Expr::Ident("i".to_owned())),
                right: Box::new(Expr::IntLiteral(BigInt::one())),
            },
        })),
        body: Block {
            statements: Vec::new(),
            tail: None,
        },
    });
    let error = analyze(&program).expect_err("dynamic for AST must fail closed");
    assert_eq!(error.code, "E_UNBOUNDED_LOOP");
}

#[test]
fn flat_pointer_constructor_spellings_are_rejected() {
    for (flat, canonical) in [
        ("account_id", "AccountId::parse"),
        ("asset_definition", "AssetDefinitionId::parse"),
        ("asset_id", "AssetId::parse"),
        ("nft_id", "NftId::parse"),
        ("name", "Name::parse"),
        ("json", "Json::parse"),
        ("domain_id", "DomainId::parse"),
        ("dataspace_id", "DataSpaceId::parse"),
    ] {
        let source = format!("fn f() {{ let _value = {flat}(\"x\"); }}");
        let program = parse(&source).expect("flat builtin call parses before resolution");
        let error = analyze(&program).expect_err("flat builtin spelling must fail closed");
        assert!(
            error
                .message
                .contains("legacy or non-canonical builtin spelling"),
            "{error:?}"
        );
        assert!(error.message.contains(canonical), "{error:?}");
    }
}

#[test]
fn flat_builtin_spellings_are_rejected_in_favour_of_namespaces() {
    for (flat_call, canonical) in [
        ("wrapping_add(left: 1, right: 2)", "math::wrapping_add"),
        ("info(1)", "debug::info"),
        ("assert(true)", "test::assert"),
        ("assert_eq(actual: 1, expected: 1)", "test::assert_eq"),
        ("actor_account(\"issuer\")", "test::actor_account"),
        (
            "invoke_entrypoint(\"run\", Json::parse(\"{}\"))",
            "test::invoke_kotoage",
        ),
        ("trigger_event()", "context::trigger_event"),
    ] {
        let source = format!("fn f() {{ let _value = {flat_call}; }}");
        let program = parse(&source).expect("flat builtin call parses before resolution");
        let error = SemanticContext::with_capabilities(false, true)
            .analyze(&program)
            .expect_err("flat builtin spelling must fail closed");
        assert!(
            error
                .message
                .contains("legacy or non-canonical builtin spelling"),
            "{error:?}"
        );
        assert!(error.message.contains(canonical), "{error:?}");
    }
}

#[test]
fn canonical_builtin_diagnostics_replace_only_identifier_tokens() {
    assert_eq!(
        replace_identifier_token(
            "info expects a value; compiler configuration is unchanged",
            "info",
            "debug::info",
        ),
        "debug::info expects a value; compiler configuration is unchanged"
    );
    assert_eq!(
        replace_identifier_token(
            "__invoke_entrypoint__run targets invoke_entrypoint",
            "invoke_entrypoint",
            "test::invoke_kotoage",
        ),
        "__invoke_entrypoint__run targets test::invoke_kotoage"
    );
}

#[test]
fn in_memory_map_constructor_is_rejected() {
    let program = parse("fn f() { let StateMap<Name, int> m = StateMap::new(); let _x = m; }")
        .expect("parse StateMap::new");
    let err = analyze(&program).expect_err("V1 StateMap values must be durable state");
    assert!(
        err.message
            .contains("StateMap values may only refer directly to top-level durable state")
            || err.code == "E_STATE_MAP_ALIAS"
            || err
                .message
                .contains("unknown function or builtin `StateMap::new`"),
        "unexpected error: {}",
        err.message
    );
}

#[test]
fn bytes_literal_types_as_bytes() {
    let program = parse(r#"fn f() { let bytes b = b"ab"; }"#).expect("parse bytes literal");
    let typed = analyze(&program).expect("analyze bytes literal");
    let TypedItem::Function(f) = &typed.items[0];
    let stmt = f.body.statements.first().expect("statement present");
    match stmt {
        TypedStatement::Let { value, .. } => {
            assert!(matches!(value.expr, ExprKind::Bytes(_)));
            assert_eq!(value.ty, Type::Bytes);
        }
        other => panic!("expected let statement, got {other:?}"),
    }
}

#[test]
fn durable_state_map_key_domain_matches_generated_policy() {
    let supported = [
        Type::Int,
        Type::Decimal,
        Type::Quantity,
        Type::Bool,
        Type::String,
        Type::Bytes,
        Type::DataSpaceId,
        Type::AccountId,
        Type::AssetDefinitionId,
        Type::AssetId,
        Type::NftId,
        Type::DomainId,
        Type::Name,
    ];
    let expected_names = V1_STATE_MAP_KEY_TYPE_NAMES
        .iter()
        .map(|name| (*name).to_owned())
        .collect::<Vec<_>>();
    assert_eq!(
        supported.iter().map(type_name).collect::<Vec<_>>(),
        expected_names
    );
    assert!(supported.iter().all(is_supported_durable_key_type));

    for unsupported in [
        Type::Json,
        Type::AxtDescriptor,
        Type::AssetHandle,
        Type::ProofBlob,
        Type::SoracloudRequest,
        Type::SoracloudResponse,
    ] {
        assert!(
            !is_supported_durable_key_type(&unsupported),
            "{} must not enter the durable key ABI",
            type_name(&unsupported)
        );
    }
}

#[test]
fn standalone_test_helpers_preserve_external_entrypoint_kind() {
    let target = parse(include_str!(
        "../../test_sources/standalone_test_helpers_preserve_external_entrypoint_kind_1.ko"
    ))
    .expect("parse target contract");
    let signatures = SemanticContext::with_capabilities(false, true)
        .resolve_function_signatures(&target)
        .expect("resolve target signatures");

    let accepted = parse(include_str!(
        "../../test_sources/standalone_test_helpers_preserve_external_entrypoint_kind_2.ko"
    ))
    .expect("parse standalone test module");
    SemanticContext::with_capabilities(false, true)
        .analyze_with_external_functions(&accepted, &signatures)
        .expect("external lifecycle entrypoint should retain its kind");

    let rejected = parse(include_str!("../../test_sources/invokes_lifecycle_1.ko"))
        .expect("parse private-helper test module");
    let error = SemanticContext::with_capabilities(false, true)
        .analyze_with_external_functions(&rejected, &signatures)
        .expect_err("private target helper must not become an entrypoint");
    assert_eq!(error.code(), "E_TEST_ENTRYPOINT_KIND");

    let direct_call = parse(include_str!(
        "../../test_sources/invokes_private_helper_1.ko"
    ))
    .expect("parse direct external-entrypoint call");
    let error = SemanticContext::with_capabilities(false, true)
        .analyze_with_external_functions(&direct_call, &signatures)
        .expect_err("external entrypoints must retain the contract-call boundary");
    assert_eq!(error.code(), "K2004");
}

#[test]
fn state_map_get_returns_option_without_intercepting_user_get_function() {
    let program = parse(
        "seiyaku Demo { \
                state StateMap<int, int> balances; \
                fn get(int value) -> int { return value; } \
                view fn lookup(int key) -> Option<int> { return balances.get(key); } \
                view fn echo(int value) -> int { return get(value); } \
            }",
    )
    .expect("parse canonical and user-defined get calls");
    let typed = analyze(&program).expect("both get call forms should resolve unambiguously");
    let returns = typed
        .items
        .iter()
        .map(|item| match item {
            TypedItem::Function(function) => (function.name.as_str(), function.ret_ty.clone()),
        })
        .collect::<HashMap<_, _>>();
    assert_eq!(
        returns.get("lookup"),
        Some(&Some(Type::Option(Box::new(Type::Int))))
    );
    assert_eq!(returns.get("echo"), Some(&Some(Type::Int)));
}

#[test]
fn state_map_remove_returns_option_for_scalar_values() {
    let program = parse(
            "seiyaku Demo { state StateMap<Name, int> balances; kotoage fn f(Name key) -> Option<int> authorize(\"WriteState\") { return balances.remove(key); } }",
        )
        .expect("parse StateMap.remove");
    let typed = analyze(&program).expect("scalar StateMap.remove should type-check");
    let function = typed
        .items
        .iter()
        .map(|item| match item {
            TypedItem::Function(function) => function,
        })
        .find(|function| function.name == "f")
        .expect("kotoage function");
    let (reads, writes) = function_state_accesses(function, &typed.states);
    assert!(reads.contains("state:balances"));
    assert!(writes.contains("state:balances"));
}
