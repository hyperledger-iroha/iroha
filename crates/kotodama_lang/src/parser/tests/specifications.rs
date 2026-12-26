// Specification clauses, invariants, `prove` and `#[verified]`.
fn specified(source: &str) -> Program {
    parse(source).unwrap_or_else(|error| panic!("{source}\n{error}"))
}
fn specified_function<'a>(program: &'a Program, name: &str) -> &'a Function {
    program
        .items
        .iter()
        .find_map(|item| match item {
            Item::Function(function) if function.name == name => Some(function),
            _ => None,
        })
        .expect("declared function")
}
#[test]
fn clauses_attach_to_every_function_form() {
    let program = specified(
        "誓約 Forms { permission P; error enum E { Bad = 1 } state int n; \
         invariant held(n >= 0,); \
         始まり(int a) requires(a > 0, E::Bad,) ensures(n == a,) { n = a; } \
         改善() ensures(n == old(n)) {} \
         #[verified] 言挙げ fn run(int a) authorize(P) -> int requires(a > 0, E::Bad) ensures(result == a) requires(a > 1, E::Bad) { a } \
         view fn read() authorize(anyone) -> int ensures(result == n) { n } \
         fn helper(int a) -> int requires(a > 0) { a } }",
    );
    assert!(matches!(&program.items[2], Item::Invariant(invariant) if invariant.name == "held"));
    let hook = specified_function(&program, "hajimari");
    assert_eq!((hook.spec.requires.len(), hook.spec.ensures.len()), (1, 1));
    assert!(hook.spec.requires[0].error.is_some());
    assert_eq!(specified_function(&program, "kaizen").spec.ensures.len(), 1);
    let run = specified_function(&program, "run");
    assert!(run.spec.verified);
    assert_eq!((run.spec.requires.len(), run.spec.ensures.len()), (2, 1));
    assert_eq!(specified_function(&program, "read").spec.ensures.len(), 1);
    let helper = specified_function(&program, "helper");
    assert!(helper.spec.requires[0].error.is_none() && !helper.spec.verified);
    assert!(!helper.spec.is_empty() && helper.body.tail.is_some());
    assert_eq!(program.clone(), program);
    assert_ne!(
        program,
        specified(
            "誓約 Forms { permission P; error enum E { Bad = 1 } state int n; \
             始まり(int a) { n = a; } 改善() {} 言挙げ fn run(int a) authorize(P) -> int { a } \
             view fn read() authorize(anyone) -> int { n } fn helper(int a) -> int { a } }",
        )
    );
}
#[test]
fn specification_forms_have_dedicated_nodes_only_inside_specifications() {
    let program = specified(
        "seiyaku Forms { state StateMap<int, int> m; fn sum(int a) -> int { a } fn old(int a) -> int { a } \
         fn run(int a) -> int ensures(forall(int x, Option<int> y: implies(x == a, old(sum(m)) == result)) && exists(int z: z == a)) \
         { let result = sum(a); let implies = old(result); for i in range(2) invariant(i >= 0) invariant(i <= 2) { prove(i < 2); } for x in [1] invariant(true) {} implies } }",
    );
    let run = specified_function(&program, "run");
    let Expr::Binary { left, right, .. } = run.spec.ensures[0].condition.kind() else {
        panic!("conjunction")
    };
    let Expr::Quantified {
        universal: true,
        binders,
        body,
    } = left.kind()
    else {
        panic!("forall")
    };
    assert_eq!(
        binders
            .iter()
            .map(|binder| binder.name.as_str())
            .collect::<Vec<_>>(),
        ["x", "y"]
    );
    assert!(matches!(binders[1].ty.kind(), TypeExpr::Generic { base, .. } if base == "Option"));
    let Expr::SpecCall {
        op: SpecOp::Implies,
        args,
        ..
    } = body.kind()
    else {
        panic!("implies")
    };
    let Expr::Binary {
        left, right: value, ..
    } = args[1].kind()
    else {
        panic!("comparison")
    };
    assert!(matches!(value.kind(), Expr::SpecResult));
    let Expr::Old(inner) = left.kind() else {
        panic!("old")
    };
    assert!(matches!(
        inner.kind(),
        Expr::SpecCall {
            op: SpecOp::Sum,
            ..
        }
    ));
    assert!(matches!(
        right.kind(),
        Expr::Quantified {
            universal: false,
            ..
        }
    ));
    // Executable code keeps ordinary calls and bindings of the same names.
    let Statement::Let { value, .. } = run.body.statements[0].kind() else {
        panic!("binding")
    };
    assert!(matches!(value.kind(), Expr::Call { name, .. } if name == "sum"));
    let Statement::For {
        invariants, body, ..
    } = run.body.statements[2].kind()
    else {
        panic!("range loop")
    };
    assert_eq!(invariants.len(), 2);
    assert!(matches!(body.statements[0].kind(), Statement::Prove(_)));
    let Statement::ForEachMap { invariants, .. } = run.body.statements[3].kind() else {
        panic!("list loop")
    };
    assert_eq!(invariants.len(), 1);
    // The executed balance of a public `requires` is the ordinary builtin.
    let balance = "seiyaku B { error enum E { Bad = 1 } view fn f(AccountId a, AssetDefinitionId d) authorize(anyone) -> int requires(ledger::asset::balance(account: a, asset_definition: d) > 0, E::Bad) ensures(ledger::asset::balance(account: a, asset_definition: d) > 0) { 1 } }";
    let program = specified(balance);
    let read = specified_function(&program, "f");
    for (condition, specification) in [
        (&read.spec.requires[0].condition, false),
        (&read.spec.ensures[0].condition, true),
    ] {
        let Expr::Binary { left, .. } = condition.kind() else {
            panic!("comparison")
        };
        assert_eq!(
            matches!(
                left.kind(),
                Expr::SpecCall {
                    op: SpecOp::LedgerBalance,
                    ..
                }
            ),
            specification
        );
    }
}
#[test]
fn a_declaration_cannot_change_the_parse_of_a_proof_statement() {
    for source in [
        "module Names { fn prove(bool a) {} fn run() { prove(false); } }",
        "module Names { fn run() { prove(false); } fn prove(bool a) {} }",
    ] {
        // Resolution rejects this declaration. The statement always has a proof node.
        let program = specified(source);
        assert!(matches!(
            specified_function(&program, "run").body.statements[0].kind(),
            Statement::Prove(_)
        ));
    }
}
#[test]
fn malformed_specifications_have_stable_codes() {
    for (source, code) in [
        ("module M { invariant i(true); }", "E_SPEC_POSITION"),
        (
            "seiyaku S { fn f(int a) requires(a > 0) -> int { a } }",
            "E_SPEC_POSITION",
        ),
        (
            "seiyaku S { view fn f() ensures(true) authorize(anyone) -> int { 1 } }",
            "E_SPEC_POSITION",
        ),
        (
            "seiyaku S { fn f() ensures(true, true) {} }",
            "E_SPEC_POSITION",
        ),
        (
            "seiyaku S { fn f() { prove(true, true); } }",
            "E_SPEC_POSITION",
        ),
        (
            "seiyaku S { fn f() ensures(forall(int result: true)) {} }",
            "E_SPEC_POSITION",
        ),
        ("seiyaku S { fn f() ensures(old() == 1) {} }", "E_SPEC_TYPE"),
        (
            "seiyaku S { fn f() ensures(old(a: 1) == 1) {} }",
            "E_SPEC_TYPE",
        ),
        ("seiyaku S { fn f() ensures(forall(x: true)) {} }", "K1001"),
        ("seiyaku S { fn f() ensures(true }", "K1001"),
        ("seiyaku S { fn f() { prove(true) } }", "K1001"),
        ("seiyaku S { #[verified] state int n; }", "K1001"),
        ("seiyaku S { #[verified] #[verified] fn f() {} }", "K1001"),
        ("seiyaku S { #[verify] fn f() {} }", "K1001"),
        ("seiyaku S { fn f() require(true) {} }", "E_KEYWORD_TYPO"),
        ("seiyaku S { fn f() ensure(true) {} }", "E_KEYWORD_TYPO"),
    ] {
        let source_file = SourceFile::new(SourceId(0), "spec.ko", source);
        let diagnostics =
            crate::syntax::parse_program(&source_file, FrontendBudget::v1()).diagnostics;
        assert!(
            diagnostics
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == code),
            "expected {code} for {source}: {diagnostics:?}"
        );
    }
}
#[test]
fn a_missing_policy_is_reported_before_the_clauses() {
    let source =
        "seiyaku S { error enum E { Bad = 1 } kotoage fn f(int a) requires(a > 0, E::Bad) {} }";
    let file = SourceFile::new(SourceId(0), "policy.ko", source);
    let diagnostics = crate::syntax::parse_program(&file, FrontendBudget::v1()).diagnostics;
    let diagnostic = diagnostics
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code == "E_KOTOAGE_AUTHORIZATION_MISSING")
        .expect("missing policy");
    let offset = diagnostic
        .primary_span
        .as_ref()
        .and_then(|span| span.byte_range)
        .expect("exact range")
        .start as usize;
    assert!(source[..offset].ends_with("f(int a)"), "{offset}");
}

#[test]
fn effect_sets_and_asset_attributes_are_attached_to_their_declarations() {
    let program = specified(
        r#"seiyaku Bounds {
        #[asset("unit")] struct Rose { quantity value }
        #[effects(state, ledger, event, call, host,)] #[verified] hajimari() {}
        #[effects()] fn pure() {}
        fn unannotated() {}
    }"#,
    );
    assert!(
        matches!(&program.items[0], Item::Struct(definition) if definition.asset.as_deref()==Some("unit"))
    );
    let hook = specified_function(&program, "hajimari");
    assert!(hook.spec.verified);
    assert_eq!(
        hook.modifiers.effects,
        Some(DeclaredEffects {
            state: true,
            ledger: true,
            event: true,
            call: true,
            host: true,
        })
    );
    assert_eq!(
        specified_function(&program, "pure").modifiers.effects,
        Some(DeclaredEffects::default())
    );
    assert!(
        specified_function(&program, "unannotated")
            .modifiers
            .effects
            .is_none()
    );
    for invalid in [
        "seiyaku S { #[effects(state, state)] fn f() {} }",
        "seiyaku S { #[effects(write)] fn f() {} }",
        "seiyaku S { #[effects()] #[effects(state)] fn f() {} }",
        "seiyaku S { #[effects()] struct Money { quantity value } }",
        "seiyaku S { #[asset(id)] struct Money { quantity value } }",
        r#"seiyaku S { #[asset("id")] #[asset("id")] struct Money { quantity value } }"#,
        r#"seiyaku S { #[asset("id")] fn f() {} }"#,
        r#"module M { #[asset("id")] export struct Money { quantity value } }"#,
    ] {
        assert!(parse(invalid).is_err(), "{invalid}");
    }
}

#[test]
fn lemma_attribute_is_exclusive_to_private_seiyaku_functions() {
    let valid = specified("seiyaku Logic { #[lemma] fn reflexive(int x) -> bool { x == x } }");
    assert!(specified_function(&valid, "reflexive").modifiers.is_lemma);
    for invalid in [
        "module Logic { #[lemma] fn law() -> bool { true } }",
        "seiyaku Logic { #[lemma] view fn law() authorize(anyone) -> bool { true } }",
        "seiyaku Logic { #[lemma] #[lemma] fn law() -> bool { true } }",
        "seiyaku Logic { #[test] #[lemma] fn law() {} }",
        "seiyaku Logic { #[effects()] #[lemma] fn law() -> bool { true } }",
        "seiyaku Logic { #[lemma] #[verified] fn law() -> bool { true } }",
    ] {
        assert!(parse(invalid).is_err(), "{invalid}");
    }
}
