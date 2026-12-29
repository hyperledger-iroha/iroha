#[test]
fn compiler_internal_builtins_are_rejected_from_source() {
    for name in [
        "alloc",
        "domain",
        "blob",
        "norito_bytes",
        "soracloud_request",
        "soracloud_response",
        "grow_heap",
        "debug_print",
        "debug_log",
        "setvl",
        "keys_take2",
        "values_take2",
        "keys_values_take2",
        "get_merkle_path",
        "get_merkle_compact",
        "get_register_merkle_compact",
        "pointer_to_norito",
        "json_set_int_direct",
        "json_set_account_id_direct",
        "json_get_int_direct",
        "json_get_numeric_direct",
        "json_get_json_direct",
        "json_get_name_direct",
        "json_get_account_id_direct",
        "json_get_asset_definition_id_direct",
        "json_get_nft_id_direct",
        "json_get_blob_hex_direct",
        "build_path_key_norito_direct",
        "schema_encode_direct",
        "schema_decode_direct",
        "schema_info_direct",
        "numeric_to_int_direct",
        "numeric_add_direct",
        "numeric_sub_direct",
        "numeric_mul_direct",
        "numeric_div_direct",
        "numeric_rem_direct",
        "numeric_neg_direct",
        "numeric_eq_direct",
        "numeric_ne_direct",
        "numeric_lt_direct",
        "numeric_le_direct",
        "numeric_gt_direct",
        "numeric_ge_direct",
    ] {
        let program = parse(&format!("fn f() {{ {name}(); }}"))
            .expect("compiler-internal builtin name should parse as a call");
        let err = analyze(&program).expect_err("internal builtin must be source-inaccessible");
        assert!(
            err.message.contains("compiler-internal")
                || err.message.contains("unknown function or builtin"),
            "unexpected error for {name}: {}",
            err.message
        );
    }
}

#[test]
fn generic_execute_instruction_is_not_a_builtin() {
    let program = parse("fn f(bytes payload) { execute_instruction(payload); }")
        .expect("unknown call should parse before semantic resolution");
    let err = analyze(&program).expect_err("generic instruction execution must be unknown");
    assert_eq!(
        err.message,
        "unknown function or builtin `execute_instruction`"
    );
}

#[test]
fn raw_namespaced_host_bridges_are_not_builtins() {
    for source_name in [
        "contract::call",
        "seiyaku::call",
        "runtime::set_vector_length",
        "debug::print_i64",
        "debug::log",
        "axt::begin",
        "axt::touch",
        "soracloud::read_committed_state",
        "soracloud::read_secret",
    ] {
        let Ok(program) = parse(&format!("fn f() {{ {source_name}(); }}")) else {
            assert!(matches!(source_name, "contract::call" | "seiyaku::call"));
            continue;
        };
        let error = analyze(&program).expect_err("raw host bridge must fail closed");
        assert!(
            error.message.contains("unknown function or builtin"),
            "unexpected error for {source_name}: {error:?}"
        );
    }
}

#[test]
fn noncanonical_crypto_aliases_are_rejected() {
    for alias in ["sm::hash", "sm::verify", "sm::seal_gcm", "sm::open_ccm"] {
        let args = match alias {
            "sm::hash" => "b\"x\"",
            "sm::verify" => "b\"m\", b\"s\", b\"k\"",
            _ => "b\"k\", b\"n\", b\"a\", b\"m\"",
        };
        let program = parse(&format!("fn f() {{ let _x = {alias}({args}); }}"))
            .expect("noncanonical alias parses before semantic resolution");
        let error = analyze(&program).expect_err("alias must not bypass canonical resolution");
        assert_eq!(
            error.message,
            format!("unknown function or builtin `{alias}`")
        );
    }
}

#[test]
fn truncated_scalar_crypto_and_ephemeral_nullifier_calls_are_rejected_from_source() {
    for (name, args) in [
        ("crypto::poseidon2", "left: 1, right: 2"),
        ("crypto::poseidon6", "a: 1, b: 2, c: 3, d: 4, e: 5, f: 6"),
        ("crypto::pubkgen", "1"),
        ("crypto::use_nullifier", "1"),
    ] {
        let program = parse(&format!("fn f() {{ let _value = {name}({args}); }}"))
            .expect("retired scalar crypto spelling parses before resolution");
        let error = analyze(&program).expect_err("retired source capability must fail closed");
        assert_eq!(error.code, "K2002", "{name}: {error:?}");
        assert_eq!(
            error.message,
            format!("unknown function or builtin `{name}`")
        );
    }
}

#[test]
fn branded_feature_diagnostics_never_leak_compiler_internal_english_names() {
    for (source, branded, internal) in [
        (
            "fn f() { ledger::query::seiyaku_manifest(true); }",
            "ledger::query::seiyaku_manifest",
            "query_get_contract_manifest",
        ),
        (
            "fn f() { ledger::query::seiyaku_instance(true); }",
            "ledger::query::seiyaku_instance",
            "query_get_contract_instance",
        ),
        (
            "fn f() { ledger::seiyaku::grant_kotoage(1); }",
            "ledger::seiyaku::grant_kotoage",
            "grant_contract_entrypoint",
        ),
        (
            "fn f() { ledger::seiyaku::revoke_kotoage(1); }",
            "ledger::seiyaku::revoke_kotoage",
            "revoke_contract_entrypoint",
        ),
        (
            "fn f() { context::seiyaku_subject(1); }",
            "context::seiyaku_subject",
            "contract_subject",
        ),
        (
            "fn f() { context::seiyaku_address(1); }",
            "context::seiyaku_address",
            "contract_address",
        ),
        (
            "fn f() { context::kotoage(1); }",
            "context::kotoage",
            "entrypoint",
        ),
    ] {
        let program = parse(source).expect("parse branded diagnostic fixture");
        let error = analyze(&program).expect_err("wrong branded call must fail");
        assert!(
            error.message.contains(branded),
            "missing branded spelling `{branded}`: {error:?}"
        );
        assert!(
            !error.message.contains(internal),
            "diagnostic leaked internal spelling `{internal}`: {error:?}"
        );
    }

    for (source, branded, internal) in [
        (
            "seiyaku T { #[test] fn f() { test::invoke_kotoage(1); } }",
            "test::invoke_kotoage",
            "invoke_entrypoint",
        ),
        (
            "seiyaku T { #[test] fn f() { test::invoke_kotoage_as(1); } }",
            "test::invoke_kotoage_as",
            "invoke_entrypoint_as",
        ),
    ] {
        let program = parse(source).expect("parse branded test-helper fixture");
        let error = analyze_test(&program).expect_err("wrong branded test call must fail");
        assert!(error.message.contains(branded), "{error:?}");
        assert!(!error.message.contains(internal), "{error:?}");
    }
}

#[test]
fn language_feature_diagnostics_use_only_branded_terms() {
    fn assert_branded(message: &str) {
        let forbidden = ["contract", "entrypoint", "initialization", "upgrade"];
        for word in message
            .split(|character: char| !character.is_alphanumeric() && character != '_')
            .filter(|word| !word.is_empty())
        {
            assert!(
                !forbidden.contains(&word.to_ascii_lowercase().as_str()),
                "diagnostic leaked English language-feature alias `{word}`: {message}"
            );
        }
    }

    for source in [
        "module M { kotoage fn run() authorize(\"Run\") {} }",
        "module M { view fn read() {} }",
        "seiyaku S { fn helper() authorize(\"Run\") {} }",
    ] {
        let message = crate::parser::parse(source)
            .expect_err("invalid declaration must produce a parser diagnostic");
        assert_branded(&message);
    }

    for source in [
        "seiyaku S { trigger wake -> missing { on time pre_commit; } }",
        "seiyaku S { view fn read() {} trigger wake -> read { on time pre_commit; } }",
        "seiyaku S { fn helper() {} trigger wake -> helper { on time pre_commit; } }",
        "seiyaku S { state StateMap<int, int> values; view fn read() -> int { return values.ensure(1, 2); } }",
        "seiyaku S { kotoage fn admin() authorize(\"Admin\") {} kotoage fn run() authorize(\"Run\") { admin(); } }",
        "seiyaku S { state int first; state int second; hajimari() { first = 0; } }",
    ] {
        let program = parse(source).expect("semantic diagnostic fixture must parse");
        let error =
            analyze(&program).expect_err("invalid program must produce a semantic diagnostic");
        assert_branded(&error.message);
    }
}

#[test]
fn public_valcom_operands_are_rejected_in_favour_of_typed_secrets() {
    let program = parse("fn f() -> int { return crypto::valcom(left: 7, right: 11); }")
        .expect("parse public valcom call");
    let error = SemanticContext::with_zk_enabled(true)
        .analyze(&program)
        .expect_err("public scalar commitment must fail closed");
    assert_eq!(error.code, "K2003");
    assert_eq!(
        error.message,
        "crypto::valcom expects two typed Secret<int|decimal|quantity> arguments"
    );
}

#[test]
fn unshield_public_amount_is_a_quantity_with_a_narrow_v1_literal_domain() {
    let source = |declaration: &str, amount: &str| {
        format!(
            r#"
seiyaku UnshieldAmount {{
  {declaration}
  fn build() {{
    let _bytes = crypto::zk::build_unshield(
      asset_definition: AssetDefinitionId::parse("62Fk4FPcMuLvW5QjDGNF2a4jAmjM"),
      destination: AccountId::parse("sorauﾛ1PﾉｳﾇmEｴWｵebHﾑ6ﾔﾙｲヰiwuCWErJ7uｽoPGｱﾔnjﾑKﾋTCW2PV"),
      amount: {amount},
      inputs: b"0123456789abcdef0123456789abcdef",
      backend: "halo2/ipa",
      proof: b"proof",
      verification_key: b"vk",
    );
  }}
}}
"#
        )
    };
    let analyze_zk = |source: &str| {
        let program = parse(source).expect("parse unshield quantity fixture");
        SemanticContext::with_zk_enabled(true).analyze(&program)
    };

    analyze_zk(&source("", "9223372036854775808"))
        .expect("a contextual whole quantity inside u128 must type check");
    analyze_zk(&source("const quantity AMOUNT = 7;", "AMOUNT"))
        .expect("an explicit quantity constant must type check");

    for (amount, code, message) in [
        (
            "1.5",
            "E_UNSHIELD_AMOUNT_RANGE",
            "requires a whole quantity with scale 0",
        ),
        (
            "340282366920938463463374607431768211456",
            "E_UNSHIELD_AMOUNT_RANGE",
            "quantity exceeds the u128 V1 proof-scalar range",
        ),
        (
            "-1",
            "E_NEGATIVE_QUANTITY",
            "contextual quantity literal cannot be negative",
        ),
    ] {
        let error = analyze_zk(&source("", amount))
            .expect_err("invalid unshield quantity must fail semantic validation");
        assert_eq!(error.code(), code, "amount={amount}: {}", error.message);
        assert!(
            error.message.contains(message),
            "amount={amount}: expected `{message}` in `{}`",
            error.message
        );
    }
}

#[test]
fn valcom_registry_rejects_non_zk_analysis_with_the_source_name() {
    let result = analyze_surface_builtin_call(
        &SemanticContext::new(),
        Builtin::Valcom,
        Vec::new(),
        Some(&Type::Int),
    );
    let error = canonicalize_builtin_result(Builtin::Valcom, result)
        .expect_err("the Secret-only commitment requires ZK mode");
    assert_eq!(error.code, "E_ZK_MODE_REQUIRED");
    assert_eq!(
        error.message,
        "builtin `crypto::valcom` requires ZK mode in compiler build configuration"
    );
}

#[test]
fn public_entrypoints_reject_zk_verify_without_permission() {
    let mut program = parse(
            "seiyaku Demo { kotoage fn verify(bytes payload) authorize(\"Verify\") { crypto::zk::verify_unshield(payload); } }",
        )
        .expect("parse public zk verify");
    let function = program
        .items
        .iter_mut()
        .find_map(|item| match item {
            Item::Function(function) if function.name == "verify" => Some(function),
            _ => None,
        })
        .expect("verify function");
    function.modifiers.permission = None;
    let err = SemanticContext::with_zk_enabled(true)
        .analyze(&program)
        .expect_err("a fabricated public zk verifier AST should require permission");
    assert!(
        err.message
            .contains("kotoage function `verify` requires `authorize(\"Permission\")`"),
        "unexpected error message: {}",
        err.message
    );
}

#[test]
fn runtime_entrypoints_cannot_be_direct_call_targets() {
    for (target_declaration, target_name) in [
        ("kotoage fn admin() authorize(\"Admin\") {}", "admin"),
        ("view fn inspect() {}", "inspect"),
    ] {
        let source = format!(
            "seiyaku Demo {{ {target_declaration} kotoage fn run() authorize(\"Run\") {{ {target_name}(); }} }}"
        );
        let error = analyze_error(&source);
        assert!(
            error.message.contains(&format!(
                "seiyaku runtime function `{target_name}` cannot be called directly"
            )),
            "unexpected direct-entrypoint diagnostic: {error:?}"
        );
    }
}

#[test]
fn privileged_effect_table_covers_release_mutators() {
    for name in [
        "transfer_asset",
        "create_new_asset",
        "create_nfts_for_all_users",
        "transfer_batch",
        "axt_begin",
        "axt_touch",
        "use_asset_handle",
        "axt_commit",
    ] {
        let builtin = Builtin::from_name(name).expect("registered builtin");
        assert!(
            builtin.spec().effects.host_side_effects,
            "privileged builtin `{name}` must be classified as effectful"
        );
    }
}

#[test]
fn canonical_context_and_ledger_namespaces_type_check() {
    let program = parse(include_str!(
        "../../test_sources/canonical_context_and_ledger_namespaces_type_check_1.ko"
    ))
    .expect("parse canonical namespaced calls");
    analyze(&program).expect("canonical context and ledger namespaces should type-check");
}

#[test]
fn escrow_open_offer_signature_matches_the_host_abi() {
    let program = parse(include_str!(
        "../../test_sources/escrow_open_offer_signature_matches_the_host_abi_1.ko"
    ))
    .expect("parse canonical escrow calls");
    analyze(&program).expect("three required arguments plus optional evidence must type-check");

    let invalid = parse(include_str!(
        "../../test_sources/escrow_open_offer_signature_matches_the_host_abi_2.ko"
    ))
    .expect("parse invalid escrow call");
    let error = analyze(&invalid).expect_err("the retired five-argument shape must fail");
    assert_eq!(error.code, "E_UNKNOWN_NAMED_ARGUMENT");
    assert!(
        error.message.contains("unexpected"),
        "unexpected diagnostic: {}",
        error.message
    );
}

#[test]
fn public_entrypoints_reject_state_mutation_without_permission() {
    let mut program = parse(
            "seiyaku Demo { state int counter; hajimari() { counter = 0; } kotoage fn set() authorize(\"Set\") { counter = 1; } }",
        )
        .expect("parse public state mutation");
    let function = program
        .items
        .iter_mut()
        .find_map(|item| match item {
            Item::Function(function) if function.name == "set" => Some(function),
            _ => None,
        })
        .expect("set function");
    function.modifiers.permission = None;
    let err = analyze(&program)
        .expect_err("a fabricated public state-mutation AST should require permission");
    assert!(
        err.message
            .contains("kotoage function `set` requires `authorize(\"Permission\")`"),
        "unexpected error message: {}",
        err.message
    );
}

#[test]
fn recursive_functions_are_rejected() {
    for source in [
        "fn recurse() { recurse(); }",
        "fn first() { second(); } fn second() { first(); }",
    ] {
        let program = parse(source).expect("parse recursive functions");
        let err = analyze(&program).expect_err("function recursion must be rejected");
        assert!(
            err.message
                .contains("recursive function calls are not supported in Kotodama V1"),
            "unexpected error: {}",
            err.message
        );
    }
}

#[test]
fn view_entrypoints_reject_transitive_zk_verify() {
    let program = parse(
            "seiyaku Demo { fn helper(bytes payload) { crypto::zk::verify_transfer(payload); } view fn f(bytes payload) -> int { helper(payload); return 1; } }",
        )
        .expect("parse transitive zk verify");
    let err = SemanticContext::with_zk_enabled(true)
        .analyze(&program)
        .expect_err("view zk verify should fail");
    assert!(
        err.message.contains(
            "view function `f` cannot call `helper` because `helper` performs host side effects"
        ),
        "unexpected error message: {}",
        err.message
    );
}

#[test]
fn resolve_account_alias_accepts_canonical_string() {
    let program =
        parse("fn f() { let _acct = ledger::account::resolve_alias(\"banking@centralbank\"); }")
            .expect("parse resolve_account_alias");
    analyze(&program).expect("resolve_account_alias should type-check");
}

#[test]
fn resolve_account_alias_accepts_alias_bytes() {
    let program = parse(
            r#"fn f() { let alias = b"banking@centralbank"; let _acct = ledger::account::resolve_alias(alias); }"#,
        )
        .expect("parse resolve_account_alias blob");
    analyze(&program).expect("resolve_account_alias blob should type-check");
}

#[test]
fn durable_state_maps_accept_forward_declared_struct_values() {
    let program = parse(include_str!(
        "../../test_sources/durable_state_maps_accept_forward_declared_struct_values_1.ko"
    ))
    .expect("parse durable struct map");
    analyze(&program).expect("durable struct-valued state map should type-check");
}

#[test]
fn equality_between_event_account_and_resolved_alias_type_checks() {
    let program = parse(
        "fn f() { \
                let ev = context::trigger_event(); \
                if let Option::some(dst) = ev.get_account_id(Name::parse(\"account_id\")) { \
                    let sink = ledger::account::resolve_alias(\"banking@centralbank\"); \
                    let _same = dst == sink; \
                } \
            }",
    )
    .expect("parse account equality");
    analyze(&program).expect("account-id equality should type-check");
}

#[test]
fn get_asset_definition_id_accepts_trigger_payloads() {
    let program = parse(
            "fn f() { let ev = context::trigger_event(); let _asset = ev.get_asset_definition_id(Name::parse(\"asset_definition_id\")); }",
        )
        .expect("parse get_asset_definition_id");
    analyze(&program).expect("get_asset_definition_id should type-check");
}

#[test]
fn get_quantity_returns_an_optional_trigger_quantity() {
    let program = parse(
            "fn f() { let ev = context::trigger_event(); let Option<quantity> value = ev.get_quantity(Name::parse(\"amount\")); }",
        )
        .expect("parse get_quantity");
    analyze(&program).expect("get_quantity should type-check as Option<quantity>");
}

#[test]
fn durable_string_state_is_supported() {
    let program = parse(include_str!(
        "../../test_sources/durable_string_state_is_supported_1.ko"
    ))
    .expect("parse string state");
    analyze(&program).expect("string state should be supported");
}

#[test]
fn durable_struct_string_field_is_supported() {
    let program = parse(include_str!(
        "../../test_sources/durable_struct_string_field_is_supported_1.ko"
    ))
    .expect("parse state struct");
    analyze(&program).expect("string state field should be supported");
}

#[test]
fn nested_state_map_is_rejected() {
    let ty = Type::Struct {
        name: "S".into(),
        fields: Arc::from(vec![(
            "children".into(),
            Type::StateMap(Box::new(Type::Int), Box::new(Type::Int)),
        )]),
    };
    let err = validate_state_type(&ty).expect_err("nested StateMap must be rejected");
    assert!(
        err.message.contains("nested StateMap is not supported"),
        "unexpected error: {}",
        err.message
    );
}

#[test]
fn durable_option_and_result_accept_aggregate_payloads() {
    let program = parse(include_str!(
        "../../test_sources/durable_option_and_result_accept_aggregate_payloads_1.ko"
    ))
    .expect("parse aggregate sum state");
    analyze(&program).expect("aggregate Option/Result state should type-check");
}

#[test]
fn local_sum_annotations_resolve_aggregate_payloads_contextually() {
    let program = parse(include_str!(
        "../../test_sources/local_sum_annotations_resolve_aggregate_payloads_contextually_1.ko"
    ))
    .expect("parse aggregate local sums");
    analyze(&program).expect("aggregate local sum annotations should resolve nominal payloads");
}

#[test]
fn explicit_numeric_conversions_preserve_nominal_types() {
    let program = parse(
        "seiyaku C { fn f(int value) -> decimal { \
                return decimal::from_int(value); \
            } }",
    )
    .expect("parse explicit conversions");
    let typed = analyze(&program).expect("analyze explicit conversions");
    let TypedItem::Function(f) = &typed.items[0];
    assert_eq!(f.ret_ty, Some(Type::Decimal));
}

#[test]
fn quantity_remains_nominal_in_mixed_numeric_operations() {
    let program = parse(
        "seiyaku C { fn f(quantity a, int b) { \
                let _x = a + b; \
            } }",
    )
    .expect("parse nominal numeric types");
    let err = analyze(&program).expect_err("mixed numeric types should error");
    assert!(err.message.contains("not defined for quantity and int"));
}

#[test]
fn exact_literals_infer_decimal_without_runtime_conversion() {
    let constant = returned_expr("fn value() -> decimal { return 2 + 0.5; }");
    assert_eq!(constant.ty, Type::Decimal);
    assert!(matches!(
        constant.kind(),
        ExprKind::DecimalLiteral { value, .. } if value.to_string() == "2.5"
    ));

    let arithmetic =
        returned_expr("fn value(decimal fraction) -> decimal { return 2 + fraction; }");
    assert!(matches!(
        arithmetic.kind(),
        ExprKind::Binary { left, right, .. }
            if matches!(left.kind(), ExprKind::DecimalLiteral { .. })
                && matches!(right.kind(), ExprKind::Ident(_))
    ));
    analyze(
        &parse("fn value(decimal fraction) { let inferred = 2 + fraction; }")
            .expect("parse sibling-inferred decimal literal"),
    )
    .expect("a decimal sibling must infer an exact literal without a return context");

    let comparison = returned_expr("fn less(decimal fraction) -> bool { return 2 < fraction; }");
    assert!(matches!(
        comparison.kind(),
        ExprKind::Binary { left, right, .. }
            if matches!(left.kind(), ExprKind::DecimalLiteral { .. })
                && matches!(right.kind(), ExprKind::Ident(_))
    ));
}

#[test]
fn mixed_runtime_int_decimal_operations_require_explicit_conversion() {
    for source in [
        "fn value(int whole, decimal fraction) -> decimal { return whole + fraction; }",
        "fn less(int whole, decimal fraction) -> bool { return whole < fraction; }",
        "fn equal(int whole, decimal fraction) -> bool { return whole == fraction; }",
        "fn literal(int whole) -> decimal { return whole + 0.5; }",
    ] {
        let error = analyze_error(source);
        assert_eq!(error.code, "E_IMPLICIT_NUMERIC_CONVERSION");
        assert_eq!(
            error.message,
            "`int` and `decimal` operands cannot be mixed implicitly; convert the `int` with `decimal::from_int(value)` before arithmetic or comparison"
        );
    }

    analyze(
        &parse(
            "fn value(int whole, decimal fraction) -> decimal { \
                    return decimal::from_int(whole) + fraction; \
                }",
        )
        .expect("parse explicit conversion"),
    )
    .expect("an explicit int-to-decimal conversion must remain valid");
}

#[test]
fn decimal_compound_assignment_requires_explicit_runtime_conversion() {
    let implicit = analyze_error(
        "fn accumulate(int delta) -> decimal { \
                var decimal value = 1.5; \
                value += delta; \
                return value; \
            }",
    );
    assert_eq!(implicit.code, "E_IMPLICIT_NUMERIC_CONVERSION");
    assert!(implicit.message.contains("decimal::from_int(value)"));

    let source = parse(
        "fn accumulate(int delta) -> decimal { \
                var decimal value = 1.5; \
                value += decimal::from_int(delta); \
                value += 2; \
                return value; \
            }",
    )
    .expect("parse explicit compound assignment conversion");
    let typed = analyze(&source).expect("explicit and contextual literal conversion must pass");
    let TypedItem::Function(function) = &typed.items[0];
    let assignments = function
        .body
        .statements
        .iter()
        .filter_map(|statement| match statement {
            TypedStatement::Let { name, value } if name == "value" => {
                matches!(value.kind(), ExprKind::Binary { .. }).then_some(value)
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(assignments.len(), 2);
    assert!(matches!(
        assignments[0].kind(),
        ExprKind::Binary { right, .. }
            if matches!(right.kind(), ExprKind::NumericCast { .. })
    ));
    assert!(matches!(
        assignments[1].kind(),
        ExprKind::Binary { right, .. }
            if matches!(right.kind(), ExprKind::DecimalLiteral { .. })
    ));
}

#[test]
fn quantity_rejects_remainder_and_negation_surfaces() {
    let remainder = parse("seiyaku C { fn f(quantity a, quantity b) { let _x = a % b; } }")
        .expect("parse quantity remainder");
    let error = analyze(&remainder).expect_err("quantity remainder must fail");
    assert_eq!(error.code, "E_QUANTITY_REMAINDER");

    let negation =
        parse("seiyaku C { fn f(quantity a) { let _x = -a; } }").expect("parse numeric negation");
    let error = analyze(&negation).expect_err("quantity negation must fail");
    assert_eq!(error.code, "E_QUANTITY_NEGATION");
}

#[test]
fn unsuffixed_whole_literal_is_contextual_in_a_quantity_position() {
    let program =
        parse("seiyaku C { fn f() -> quantity { return 1; } }").expect("parse unsuffixed literal");
    analyze(&program).expect("whole literal must coerce exactly in a quantity context");
}

#[test]
fn values_wider_than_u128_are_accepted_as_int() {
    let program = parse(
        "seiyaku C { fn wide_value() -> int { \
                return 340282366920938463463374607431768211456; \
            } }",
    )
    .expect("parse adaptive-width int");
    let typed = analyze(&program).expect("analyze adaptive-width int");
    let TypedItem::Function(function) = &typed.items[0];
    assert_eq!(function.ret_ty, Some(Type::Int));
}

#[test]
fn adaptive_int_values_use_width_independent_operators() {
    let program =
        parse("seiyaku C { fn f(int value) -> int { return value < 0 ? -value : value; } }")
            .expect("parse width-independent int expression");
    analyze(&program).expect("ordinary int operators must accept the complete V1 domain");
}

#[test]
fn ledger_quantity_parameters_contextually_accept_whole_literals() {
    let program = parse(
        "seiyaku C { fn f(AccountId account, AssetDefinitionId asset) { \
                ledger::asset::mint(account: account, asset_definition: asset, amount: 1); \
            } }",
    )
    .expect("parse ledger amount call");
    analyze(&program).expect("whole literal must coerce exactly at a quantity boundary");
}

#[test]
fn canonical_trigger_operations_type_check() {
    let program = parse(
        "fn f() { \
                ledger::trigger::register(Json::parse(\"{}\")); \
                ledger::trigger::unregister(Name::parse(\"wake\")); \
            }",
    )
    .expect("parse trigger aliases");
    analyze(&program).expect("analyze trigger aliases");
}

#[test]
fn trigger_decl_builds_typed_metadata() {
    use iroha_data_model::account::AccountId;

    let authority_literal = sample_account_literal();
    let program = parse(&format!(
        r#"
            seiyaku C {{
                kotoage fn run() authorize("RunTrigger") {{}}
                trigger wake -> run {{
                    on time pre_commit;
                    repeats 2;
                    authority "{authority_literal}";
                    metadata {{ tag: "alpha"; count: 1; enabled: true; }}
                }}
            }}
            "#,
    ))
    .expect("parse trigger decl");
    let typed = analyze(&program).expect("analyze trigger decl");
    assert_eq!(typed.triggers.len(), 1);
    let trigger = &typed.triggers[0];
    assert_eq!(trigger.id.to_string(), "wake");
    assert!(matches!(trigger.filter, EventFilterBox::Time(_)));
    assert_eq!(trigger.repeats, Repeats::Exactly(2));
    assert_eq!(
        trigger.authority,
        Some(
            AccountId::parse_encoded(authority_literal.as_str())
                .map(iroha_data_model::account::ParsedAccountId::into_account_id)
                .expect("authority literal"),
        )
    );
    assert!(!trigger.metadata.is_empty());
}

#[test]
fn trigger_metadata_json_parse_uses_json_literal_diagnostics() {
    let duplicate = analyze_error(include_str!(
        "../../test_sources/trigger_metadata_json_parse_uses_json_literal_diagnostics_1.ko"
    ));
    assert_eq!(duplicate.code, "E_JSON_DUPLICATE_KEY");

    let malformed = analyze_error(include_str!(
        "../../test_sources/trigger_metadata_json_parse_uses_json_literal_diagnostics_2.ko"
    ));
    assert_eq!(malformed.code, "E_JSON_LITERAL_INVALID");
}

#[test]
fn trigger_metadata_json_parse_obeys_the_canonical_call_contract() {
    let trigger_source = |value: &str| {
        format!(
            r#"
                seiyaku C {{
                    kotoage fn run() authorize("RunTrigger") {{}}
                    trigger wake -> run {{
                        on time pre_commit;
                        metadata {{ payload: {value}; }}
                    }}
                }}
                "#,
        )
    };

    for value in [r#"Json::parse("{}")"#, r#"Json::parse(value: "{}")"#] {
        let source = trigger_source(value);
        let program = parse(&source).expect("canonical Json::parse metadata should parse");
        analyze(&program).unwrap_or_else(|error| {
            panic!("canonical trigger metadata `{value}` failed: {error:?}")
        });
    }

    for (value, code, message) in [
        (
            r#"Json::parse(raw: "{}")"#,
            "E_UNKNOWN_NAMED_ARGUMENT",
            "call `Json::parse` has no parameter named `raw`",
        ),
        ("Json::parse()", "K2003", "Json::parse expects one argument"),
        (
            r#"Json::parse("{}", "{}")"#,
            "K2003",
            "Json::parse expects one argument",
        ),
        (
            "Json::parse(value: dynamic)",
            "E_JSON_LITERAL_REQUIRED",
            JSON_LITERAL_REQUIRED_MESSAGE,
        ),
        (
            r#"json("{}")"#,
            "E_NON_CANONICAL_BUILTIN",
            "legacy or non-canonical builtin spelling `json` is not supported; use `Json::parse`",
        ),
    ] {
        let error = analyze_error(&trigger_source(value));
        assert_eq!(error.code, code, "{value}: {error:?}");
        assert_eq!(error.message, message, "{value}: {error:?}");
    }
}

#[test]
fn trigger_decl_supports_data_filter() {
    let program = parse(include_str!(
        "../../test_sources/trigger_decl_supports_data_filter_1.ko"
    ))
    .expect("parse trigger decl");
    let typed = analyze(&program).expect("analyze trigger decl");
    let trigger = &typed.triggers[0];
    assert!(matches!(
        trigger.filter,
        EventFilterBox::Data(DataEventFilter::Any)
    ));
}

#[test]
fn trigger_decl_supports_structured_asset_data_filter() {
    let asset_definition = AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").expect("domain"),
        "rose".parse().expect("name"),
    );
    let asset_definition_literal = asset_definition.to_string();
    let program = parse(&format!(
        r#"
            seiyaku C {{
                kotoage fn run() authorize("RunTrigger") {{}}
                trigger wake -> run {{
                    on data asset added {{
                        asset_definition "{asset_definition_literal}";
                    }}
                }}
            }}
            "#,
    ))
    .expect("parse trigger decl");
    let typed = analyze(&program).expect("analyze trigger decl");
    let trigger = &typed.triggers[0];
    assert_eq!(
        trigger.filter,
        EventFilterBox::Data(DataEventFilter::Asset(
            AssetEventFilter::new()
                .for_events(AssetEventSet::Added)
                .for_asset_definition(asset_definition),
        ))
    );
}

#[test]
fn trigger_decl_supports_transfer_specific_asset_filter() {
    use iroha_data_model::account::ParsedAccountId;

    let source_literal = sample_account_literal();
    let source = AccountId::parse_encoded(source_literal.as_str())
        .map(ParsedAccountId::into_account_id)
        .expect("source account");
    let destination_literal = {
        let key_pair = iroha_crypto::KeyPair::try_random().expect("destination key");
        AccountId::new(key_pair.public_key().clone()).to_string()
    };
    let destination = AccountId::parse_encoded(destination_literal.as_str())
        .map(ParsedAccountId::into_account_id)
        .expect("destination account");
    let asset_definition = AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").expect("domain"),
        "rose".parse().expect("name"),
    );
    let program = parse(&format!(
        r#"
            seiyaku C {{
                kotoage fn run() authorize("RunTrigger") {{}}
                trigger wake -> run {{
                    on data asset transferred {{
                        asset_definition "{asset_definition}";
                        source_account "{source_literal}";
                        destination_account "{destination_literal}";
                    }}
                }}
            }}
            "#
    ))
    .expect("parse transfer trigger");
    let typed = analyze(&program).expect("analyze transfer trigger");
    assert_eq!(
        typed.triggers[0].filter,
        EventFilterBox::Data(DataEventFilter::Asset(
            AssetEventFilter::new()
                .for_events(AssetEventSet::Transferred)
                .for_asset_definition(asset_definition)
                .for_transfer_source_account(source)
                .for_transfer_destination_account(destination),
        ))
    );
}

#[test]
fn trigger_decl_supports_structured_data_filters_for_core_families() {
    use iroha_data_model::{
        account::{AccountId, ParsedAccountId},
        events::{
            EventFilterBox,
            data::{
                DataEventFilter,
                prelude::{
                    AccountEventFilter, AccountEventSet, AssetDefinitionEventFilter,
                    AssetDefinitionEventSet, AssetEventFilter, AssetEventSet,
                    ConfigurationEventFilter, ConfigurationEventSet, DomainEventFilter,
                    DomainEventSet, ExecutorEventFilter, ExecutorEventSet, NftEventFilter,
                    NftEventSet, PeerEventFilter, PeerEventSet, RoleEventFilter, RoleEventSet,
                    TriggerEventFilter, TriggerEventSet,
                },
            },
        },
        nft::NftId,
        peer::PeerId,
        role::RoleId,
        rwa::RwaId,
        trigger::TriggerId,
    };

    let account_literal = sample_account_literal();
    let account = AccountId::parse_encoded(account_literal.as_str())
        .map(ParsedAccountId::into_account_id)
        .expect("account");
    let peer_literal = "ed0120A98BAFB0663CE08D75EBD506FEC38A84E576A7C9B0897693ED4B04FD9EF2D18D";
    let peer: PeerId = peer_literal.parse().expect("peer");
    let domain: DomainId = DomainId::try_new("wonderland", "universal").expect("domain");
    let asset_definition = AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").expect("domain"),
        "rose".parse().expect("name"),
    );
    let asset = AssetId::new(asset_definition.clone(), account.clone());
    let asset_literal = asset.canonical_literal();
    let nft: NftId = "n0$wonderland.universal".parse().expect("nft");
    let rwa: RwaId = format!(
        "{}$wonderland.universal",
        iroha_crypto::Hash::prehashed([7; iroha_crypto::Hash::LENGTH])
    )
    .parse()
    .expect("rwa");
    let trigger_id: TriggerId = "wake".parse().expect("trigger");
    let role_id: RoleId = "auditor".parse().expect("role");

    let cases = vec![
            (
                format!(
                    r#"
                    seiyaku C {{
                kotoage fn run() authorize("RunTrigger") {{}}
                        trigger wake -> run {{
                            on data peer added {{
                                peer "{peer_literal}";
                            }}
                        }}
                    }}
                    "#
                ),
                EventFilterBox::Data(DataEventFilter::Peer(
                    PeerEventFilter::new()
                        .for_events(PeerEventSet::Added)
                        .for_peer(peer),
                )),
            ),
            (
                format!(
                    r#"
                    seiyaku C {{
                        kotoage fn run() authorize("RunTrigger") {{}}
                        trigger wake -> run {{
                            on data domain created {{
                                domain "{domain}";
                            }}
                        }}
                    }}
                    "#
                ),
                EventFilterBox::Data(DataEventFilter::Domain(
                    DomainEventFilter::new()
                        .for_events(DomainEventSet::Created)
                        .for_domain(domain.clone()),
                )),
            ),
            (
                format!(
                    r#"
                    seiyaku C {{
                        kotoage fn run() authorize("RunTrigger") {{}}
                        trigger wake -> run {{
                            on data account created {{
                                account "{account_literal}";
                            }}
                        }}
                    }}
                    "#
                ),
                EventFilterBox::Data(DataEventFilter::Account(
                    AccountEventFilter::new()
                        .for_events(AccountEventSet::Created)
                        .for_account(account.clone()),
                )),
            ),
            (
                format!(
                    r#"
                    seiyaku C {{
                        kotoage fn run() authorize("RunTrigger") {{}}
                        trigger wake -> run {{
                            on data asset added {{
                                asset "{asset_literal}";
                                asset_definition "{asset_definition}";
                            }}
                        }}
                    }}
                    "#
                ),
                EventFilterBox::Data(DataEventFilter::Asset(
                    AssetEventFilter::new()
                        .for_events(AssetEventSet::Added)
                        .for_asset(asset.clone())
                        .for_asset_definition(asset_definition.clone()),
                )),
            ),
            (
                format!(
                    r#"
                    seiyaku C {{
                        kotoage fn run() authorize("RunTrigger") {{}}
                        trigger wake -> run {{
                            on data asset_definition created {{
                                asset_definition "{asset_definition}";
                            }}
                        }}
                    }}
                    "#
                ),
                EventFilterBox::Data(DataEventFilter::AssetDefinition(
                    AssetDefinitionEventFilter::new()
                        .for_events(AssetDefinitionEventSet::Created)
                        .for_asset_definition(asset_definition.clone()),
                )),
            ),
            (
                format!(
                    r#"
                    seiyaku C {{
                        kotoage fn run() authorize("RunTrigger") {{}}
                        trigger wake -> run {{
                            on data nft created {{
                                nft "{nft}";
                            }}
                        }}
                    }}
                    "#
                ),
                EventFilterBox::Data(DataEventFilter::Nft(
                    NftEventFilter::new()
                        .for_events(NftEventSet::Created)
                        .for_nft(nft),
                )),
            ),
            (
                format!(
                    r#"
                    seiyaku C {{
                        kotoage fn run() authorize("RunTrigger") {{}}
                        trigger wake -> run {{
                            on data rwa created {{
                                rwa "{rwa}";
                            }}
                        }}
                    }}
                    "#
                ),
                EventFilterBox::Data(DataEventFilter::Rwa(
                    RwaEventFilter::new()
                        .for_events(RwaEventSet::Created)
                        .for_rwa(rwa),
                )),
            ),
            (
                format!(
                    r#"
                    seiyaku C {{
                        kotoage fn run() authorize("RunTrigger") {{}}
                        trigger wake -> run {{
                            on data trigger created {{
                                trigger "{trigger_id}";
                            }}
                        }}
                    }}
                    "#
                ),
                EventFilterBox::Data(DataEventFilter::Trigger(
                    TriggerEventFilter::new()
                        .for_events(TriggerEventSet::Created)
                        .for_trigger(trigger_id),
                )),
            ),
            (
                format!(
                    r#"
                    seiyaku C {{
                        kotoage fn run() authorize("RunTrigger") {{}}
                        trigger wake -> run {{
                            on data role created {{
                                role "{role_id}";
                            }}
                        }}
                    }}
                    "#
                ),
                EventFilterBox::Data(DataEventFilter::Role(
                    RoleEventFilter::new()
                        .for_events(RoleEventSet::Created)
                        .for_role(role_id),
                )),
            ),
            (
                include_str!("../../test_sources/trigger_decl_supports_structured_data_filters_for_core_families_1.ko")
                .to_string(),
                EventFilterBox::Data(DataEventFilter::Configuration(
                    ConfigurationEventFilter::new().for_events(ConfigurationEventSet::Changed),
                )),
            ),
            (
                include_str!("../../test_sources/trigger_decl_supports_structured_data_filters_for_core_families_2.ko")
                .to_string(),
                EventFilterBox::Data(DataEventFilter::Executor(
                    ExecutorEventFilter::new().for_events(ExecutorEventSet::Upgraded),
                )),
            ),
        ];

    for (src, expected_filter) in cases {
        let program = parse(&src).expect("parse trigger decl");
        let typed = analyze(&program).expect("analyze trigger decl");
        let trigger = &typed.triggers[0];
        assert_eq!(trigger.filter, expected_filter);
    }
}

#[test]
fn trigger_decl_supports_pipeline_filter() {
    use iroha_data_model::events::pipeline::{BlockEventFilter, BlockStatus};

    let program = parse(include_str!(
        "../../test_sources/trigger_decl_supports_pipeline_filter_1.ko"
    ))
    .expect("parse trigger decl");
    let typed = analyze(&program).expect("analyze trigger decl");
    let trigger = &typed.triggers[0];
    assert_eq!(
        trigger.filter,
        EventFilterBox::Pipeline(PipelineEventFilterBox::Block(
            BlockEventFilter::new().for_status(BlockStatus::Approved),
        ))
    );
}

#[test]
fn trigger_decl_supports_pipeline_transaction_approved_filter() {
    use iroha_data_model::events::pipeline::{TransactionEventFilter, TransactionStatus};

    let program = parse(include_str!(
        "../../test_sources/trigger_decl_supports_pipeline_transaction_approved_filter_1.ko"
    ))
    .expect("parse trigger decl");
    let typed = analyze(&program).expect("analyze trigger decl");
    let trigger = &typed.triggers[0];
    assert_eq!(
        trigger.filter,
        EventFilterBox::Pipeline(PipelineEventFilterBox::Transaction(
            TransactionEventFilter::new().for_status(TransactionStatus::Approved),
        ))
    );
}

#[test]
fn trigger_decl_rejects_invalid_data_matcher_literal() {
    let program = parse(include_str!(
        "../../test_sources/trigger_decl_rejects_invalid_data_matcher_literal_1.ko"
    ))
    .expect("parse trigger decl");
    let err = analyze(&program).expect_err("invalid matcher should error");
    assert!(
        err.message
            .contains("invalid `asset_definition` matcher literal")
    );
}

#[test]
fn trigger_decl_rejects_duplicate_data_matchers() {
    let asset_definition_literal = AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").expect("domain"),
        "rose".parse().expect("name"),
    )
    .to_string();
    let program = parse(&format!(
        r#"
            seiyaku C {{
                kotoage fn run() authorize("RunTrigger") {{}}
                trigger wake -> run {{
                    on data asset added {{
                        asset_definition "{asset_definition_literal}";
                        asset_definition "{asset_definition_literal}";
                    }}
                }}
            }}
            "#,
    ))
    .expect("parse trigger decl");
    let err = analyze(&program).expect_err("duplicate matcher should error");
    assert!(err.message.contains("duplicate `asset_definition` matcher"));
}

#[test]
fn trigger_decl_rejects_invalid_authority() {
    let program = parse(include_str!(
        "../../test_sources/trigger_decl_rejects_invalid_authority_1.ko"
    ))
    .expect("parse trigger decl");
    let err = analyze(&program).expect_err("invalid authority should error");
    assert!(err.message.contains("invalid trigger authority"));
}

#[test]
fn trigger_decl_accepts_canonical_domainless_authority() {
    let authority = sample_account_literal();
    let program = parse(&format!(
        r#"
            seiyaku C {{
                kotoage fn run() authorize("RunTrigger") {{}}
                trigger wake -> run {{
                    on time pre_commit;
                    authority "{authority}";
                }}
            }}
            "#,
    ))
    .expect("parse trigger declaration");

    let typed = analyze(&program).expect("canonical domainless authority must type-check");
    assert_eq!(
        typed.triggers[0]
            .authority
            .as_ref()
            .expect("typed trigger authority")
            .to_string(),
        authority,
    );
}

#[test]
fn trigger_decl_requires_kotoage_entrypoint() {
    let program = parse(include_str!(
        "../../test_sources/trigger_decl_requires_kotoage_entrypoint_1.ko"
    ))
    .expect("parse trigger decl");
    let err = analyze(&program).expect_err("non-kotoage target should error");
    assert!(err.message.contains("`kotoage`/`言挙げ` function"));
}

#[test]
fn trigger_decl_cannot_target_lifecycle_entrypoints_through_constructed_ast() {
    for lifecycle in ["hajimari", "kaizen"] {
        let mut program = parse(
                include_str!("../../test_sources/trigger_decl_cannot_target_lifecycle_entrypoints_through_constructed_ast_1.ko"),
            )
            .expect("parse valid trigger declaration");
        let trigger = program
            .items
            .iter_mut()
            .find_map(|item| match item {
                Item::Trigger(trigger) => Some(trigger),
                _ => None,
            })
            .expect("trigger declaration");
        trigger.call.entrypoint = lifecycle.to_owned();

        let error =
            analyze(&program).expect_err("lifecycle entrypoints must never be trigger callbacks");
        assert!(
            error
                .message
                .contains("must call a `kotoage`/`言挙げ` function"),
            "unexpected {lifecycle} callback error: {error:?}"
        );
    }
}

#[test]
fn semantic_analysis_defends_against_lifecycle_permission_hints() {
    let mut program = parse("seiyaku Demo { hajimari() {} }").expect("parse hajimari");
    let Item::Function(hajimari) = &mut program.items[0] else {
        panic!("expected hajimari")
    };
    hajimari.modifiers.permission = Some("SourceOwnedPermission".to_owned());

    let error = analyze(&program).expect_err("lifecycle permission must be rejected");
    assert!(
        error
            .message
            .contains("lifecycle authorization is runtime-defined")
    );
}

#[test]
fn typed_core_queries_expose_declared_projection_and_page_types() {
    let program = parse(include_str!(
        "../../test_sources/typed_core_queries_expose_declared_projection_and_page_types_1.ko"
    ))
    .expect("parse typed core queries");
    let typed = analyze(&program).expect("typed core query surface should type-check");
    let functions = typed
        .items
        .iter()
        .map(|item| match item {
            TypedItem::Function(function) => function,
        })
        .collect::<Vec<_>>();

    let account = functions
        .iter()
        .find(|function| function.name == "account")
        .expect("singular query helper");
    assert!(matches!(
        account.ret_ty,
        Some(Type::Option(ref view))
            if matches!(view.as_ref(), Type::Struct { name, .. } if name == "AccountView")
    ));

    let accounts = functions
        .iter()
        .find(|function| function.name == "accounts")
        .expect("plural query helper");
    let Some(Type::Struct { name, fields }) = &accounts.ret_ty else {
        panic!("plural query must return QueryPage<AccountView>")
    };
    assert_eq!(name, QUERY_PAGE_TYPE_NAME);
    assert_eq!(
        render_type_name(accounts.ret_ty.as_ref().unwrap()),
        "QueryPage<AccountView>"
    );
    assert!(matches!(
        fields.as_ref(),
        [(items, Type::List(view, 64)), (next, Type::Option(offset))]
            if items == "items"
                && next == "next_offset"
                && matches!(view.as_ref(), Type::Struct { name, .. } if name == "AccountView")
                && offset.as_ref() == &Type::Int
    ));
}

#[test]
fn typed_core_query_pages_require_names_and_bounded_constants() {
    let positional = analyze(
        &parse("fn f() { let _page = ledger::query::accounts(0, 64); }")
            .expect("parse positional page call"),
    )
    .expect_err("pagination calls are named-only");
    assert_eq!(positional.code, "E_NAMED_ARGUMENTS_REQUIRED");

    for (source, code) in [
        (
            "fn f() { let _page = ledger::query::accounts(offset: -1, limit: 64); }",
            "E_QUERY_OFFSET",
        ),
        (
            "fn f() { let _page = ledger::query::accounts(offset: 0, limit: 0); }",
            "E_QUERY_LIMIT",
        ),
        (
            "fn f() { let _page = ledger::query::accounts(offset: 0, limit: 65); }",
            "E_QUERY_LIMIT",
        ),
        (
            "fn f() { let _page = ledger::query::accounts(offset: 18446744073709551616, limit: 64); }",
            "E_QUERY_OFFSET",
        ),
        (
            "fn f() { let _page = ledger::query::accounts(offset: 0, limit: 18446744073709551616); }",
            "E_QUERY_LIMIT",
        ),
    ] {
        let error = analyze(&parse(source).expect("parse invalid page bound"))
            .expect_err("invalid literal page bounds must fail during compilation");
        assert_eq!(error.code, code, "{source}: {}", error.message);
    }
}

#[test]
fn typed_core_singular_queries_reject_raw_bytes() {
    let program = parse("fn account(bytes raw) { let _view = ledger::query::account(raw); }")
        .expect("parse raw-byte core query");
    let error = analyze(&program).expect_err("core queries require their declared typed ID");
    assert_eq!(error.code, "E_QUERY_KEY_TYPE");
}

#[test]
fn tail_sums_matches_if_let_and_propagation_type_check_together() {
    let program = parse(include_str!(
        "../../test_sources/tail_sums_matches_if_let_and_propagation_type_check_together_1.ko"
    ))
    .expect("parse active-only sum program");
    analyze(&program).expect("active-only sums and expression control flow must type-check");
}

#[test]
fn divergent_expression_arms_inhabit_the_sibling_value_type() {
    let program = parse(include_str!(
        "../../test_sources/divergent_expression_arms_inhabit_the_sibling_value_type_1.ko"
    ))
    .expect("parse divergent expression arms");
    analyze(&program).expect("a returning arm must not synthesize a unit placeholder value");
}

#[test]
fn discarded_branch_tail_does_not_count_as_function_return_coverage() {
    let program = parse(include_str!(
        "../../test_sources/discarded_branch_tail_does_not_count_as_function_return_coverage_1.ko"
    ))
    .expect("parse non-final mixed control flow");
    let error = analyze(&program)
        .expect_err("a discarded branch value cannot satisfy a declared return type");
    assert_eq!(error.code, "E_MISSING_RETURN");
}

#[test]
fn wholly_divergent_expression_without_a_type_context_fails_closed() {
    let program = parse(include_str!(
        "../../test_sources/wholly_divergent_expression_without_a_type_context_fails_closed_1.ko"
    ))
    .expect("parse context-free divergent expression");
    let error = analyze(&program).expect_err("bottom-like expressions require a concrete context");
    assert_eq!(error.code, "E_DIVERGING_EXPRESSION_CONTEXT");
}

#[test]
fn sum_and_expression_control_flow_fail_closed() {
    for (source, code) in [
        (
            "fn f() { let _value = Option::none; }",
            "E_SUM_MISSING_CONTEXT",
        ),
        (
            "fn f(int value) -> Option<int> { value?; Option::none }",
            "E_PROPAGATE_TYPE",
        ),
        (
            "fn f(Result<int, string> value) -> Result<int, bytes> { Result::ok(value?) }",
            "E_PROPAGATE_ERROR_TYPE",
        ),
        (
            "fn f(Option<int> value) -> int { match value { Option::some(item) => item, } }",
            "E_MATCH_NON_EXHAUSTIVE",
        ),
        (
            "fn f(Option<int> value) -> int { match value { Option::some(item) => item, Option::some(other) => other, Option::none => 0, } }",
            "E_MATCH_DUPLICATE_PATTERN",
        ),
        (
            "fn f(Option<int> value) -> int { match value { Result::ok(item) => item, Result::err(_) => 0, } }",
            "E_PATTERN_FAMILY",
        ),
        (
            "fn f(bool flag) -> int { if flag { 1 } else { false } }",
            "E_BRANCH_TYPE_MISMATCH",
        ),
    ] {
        let program = parse(source).expect("compile-fail sum fixture must parse");
        let error = analyze(&program).expect_err("invalid sum/control-flow source must fail");
        assert_eq!(error.code, code, "{source}: {}", error.message);
    }
}
