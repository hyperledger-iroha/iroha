//! Specification clauses: typed forms, placement, purity and code-free lowering.
use super::*;
use crate::{
    compiler::Compiler,
    source::{FrontendBudget, SourceFile},
};

/// The example of `specs/kotodama_verification.md` §2 with one view.
const SAVINGS: &str = r#"seiyaku Savings {
    permission Operator;
    error enum SavingsError { NotPositive = 1, Insufficient = 2 }

    state StateMap<AccountId, quantity> balances;
    state quantity total;

    invariant backed(sum(balances) == total);

    hajimari() {
        total = 0;
    }

    #[verified]
    kotoage fn deposit(AccountId owner, quantity amount) authorize(Operator)
        requires(amount > 0, SavingsError::NotPositive)
        ensures(balances.get(owner).unwrap_or(0) == old(balances.get(owner).unwrap_or(0)) + amount)
        ensures(total == old(total)   +   amount)
    {
        balances[owner] = balances.get(owner).unwrap_or(0) + amount;
        total = total + amount;
    }

    kotoage fn move_between(AccountId source, AccountId destination, quantity amount) authorize(Operator)
        requires(amount > 0, SavingsError::NotPositive)
        requires(balances.get(source).unwrap_or(0) >= amount, SavingsError::Insufficient)
        ensures(total == old(total))
    {
        balances[source] = balances.get(source).unwrap_or(0) - amount;
        balances[destination] = balances.get(destination).unwrap_or(0) + amount;
    }

    view fn held(AccountId owner) authorize(anyone) -> quantity
        ensures(result == balances.get(owner).unwrap_or(0))
    {
        return balances.get(owner).unwrap_or(0);
    }
}
"#;

fn analyze_source(text: &str) -> Result<TypedProgram, Vec<(&'static str, String)>> {
    let source = SourceFile::new(SourceId(7), "specified.ko", text);
    let (program, _) = crate::parser::parse_source_spanned(&source, FrontendBudget::v1())
        .unwrap_or_else(|diagnostics| panic!("{text}\n{diagnostics:?}"));
    let resolved = crate::resolved::resolve(program, &source)
        .unwrap_or_else(|diagnostics| panic!("{text}\n{diagnostics:?}"));
    SemanticContext::new()
        .analyze_resolved(&resolved)
        .map_err(|failures| {
            failures
                .failures
                .into_iter()
                .map(|failure| {
                    // Every specification failure is located in the source it rejects.
                    let reported = failure
                        .diagnostic
                        .as_ref()
                        .and_then(|diagnostic| source.slice(diagnostic.primary.range))
                        .unwrap_or_default()
                        .to_owned();
                    (failure.error.code(), reported)
                })
                .collect()
        })
}
fn typed(text: &str) -> TypedProgram {
    analyze_source(text).unwrap_or_else(|failures| panic!("{text}\n{failures:?}"))
}
fn function<'a>(program: &'a TypedProgram, name: &str) -> &'a TypedFunction {
    program
        .items
        .iter()
        .find_map(|item| {
            let TypedItem::Function(function) = item;
            (function.name == name).then_some(function)
        })
        .expect("declared function")
}
fn rejects(text: &str, code: &str, reported: &str) {
    let Err(failures) = analyze_source(text) else {
        panic!("expected {code}:\n{text}")
    };
    assert_eq!(
        (failures[0].0, failures[0].1.as_str()),
        (code, reported),
        "{text}"
    );
}
/// One seiyaku with a numeric map, a scalar and `body` as its remaining items.
fn seiyaku(body: &str) -> String {
    format!(
        "seiyaku S {{ permission P; error enum E {{ Bad = 1 }} state StateMap<int, int> m; state int n; hajimari() {{ n = 0; }} {body} }}"
    )
}

#[test]
fn clauses_invariants_and_entry_checks_have_typed_forms_and_exact_sources() {
    let program = typed(SAVINGS);
    assert_eq!(program.invariants.len(), 1);
    let invariant = &program.invariants[0];
    assert_eq!(invariant.name, "backed");
    assert_eq!(invariant.clause.text, "sum(balances) == total");
    let ExprKind::Binary { left, .. } = invariant.clause.condition.kind() else {
        panic!("invariant comparison")
    };
    assert!(matches!(left.kind(), ExprKind::Spec { op: SpecOp::Sum, args } if args.len() == 1));
    assert_eq!(left.ty, Type::Quantity);

    let deposit = function(&program, "deposit");
    assert!(deposit.spec.verified);
    assert_eq!(deposit.spec.requires.len(), 1);
    assert_eq!(deposit.spec.ensures.len(), 2);
    assert_eq!(deposit.spec.entry_checks, 1);
    assert_eq!(deposit.spec.requires[0].text, "amount > 0");
    assert!(matches!(
        deposit.spec.requires[0]
            .error
            .as_ref()
            .expect("nominal error")
            .ty,
        Type::ErrorEnum(_)
    ));
    // Whitespace is normalized; the range still covers the exact source.
    assert_eq!(deposit.spec.ensures[1].text, "total == old(total) + amount");
    let range = deposit.spec.ensures[1].source.expect("clause source").range;
    let file = &program.source_files[&SourceId(7)];
    assert_eq!(file.slice(range), Some("total == old(total)   +   amount"));
    let ExprKind::Binary { right, .. } = deposit.spec.ensures[1].condition.kind() else {
        panic!("ensures comparison")
    };
    let ExprKind::Binary { left, .. } = right.kind() else {
        panic!("ensures sum")
    };
    assert!(matches!(left.kind(), ExprKind::Old(_)));
    // The entry check is the first statement and carries the clause as its source.
    let TypedStatement::Expr(check) = &deposit.body.statements[0] else {
        panic!("entry check")
    };
    let ExprKind::Call {
        target: CallTarget::Builtin(Builtin::Require),
        args,
    } = check.kind()
    else {
        panic!("require call")
    };
    assert_eq!(args[0], deposit.spec.requires[0].condition);
    assert_eq!(
        deposit
            .body
            .statement_source(0)
            .and_then(|source| file.slice(source.range)),
        Some("amount > 0, SavingsError::NotPositive")
    );
    assert_eq!(
        deposit
            .body
            .statement_source(1)
            .and_then(|source| file.slice(source.range)),
        Some("balances[owner] = balances.get(owner).unwrap_or(0) + amount;")
    );
    assert_eq!(function(&program, "move_between").spec.entry_checks, 2);
    let held = function(&program, "held");
    assert_eq!(held.spec.entry_checks, 0);
    let ExprKind::Binary { left, .. } = held.spec.ensures[0].condition.kind() else {
        panic!("result comparison")
    };
    assert!(matches!(left.kind(), ExprKind::SpecResult));
    assert_eq!(left.ty, Type::Quantity);
}

#[test]
fn every_specification_form_is_typed() {
    let program = typed(
        r#"seiyaku Forms {
        permission P;
        error enum E { Bad = 1 }
        state StateMap<AccountId, quantity> held;
        state decimal rate;
        state StateMap<int, decimal> rates;
        hajimari() { rate = 0.0; }
        fn positive(quantity amount) -> bool { amount > 0 }
        kotoage fn pay(AccountId owner, AssetDefinitionId asset, NftId nft, DataSpaceId space, quantity amount) authorize(P)
            requires(positive(amount), E::Bad)
            requires(ledger::asset::balance(account: owner, asset_definition: asset) >= amount, E::Bad)
            ensures(implies(positive(amount), held.contains(owner) || true))
            ensures(forall(AccountId a, AccountId b: implies(a != owner && a == b, held.get(a) == old(held.get(b)))))
            ensures(exists(AccountId a: a == owner))
            ensures(sum(rates) == old(sum(rates)))
            ensures(ledger::asset::balance(account: owner, asset_definition: asset) == old(ledger::asset::balance(account: owner, asset_definition: asset)))
            ensures(ledger::asset::balance(dataspace: space, account: owner, asset_definition: asset) >= 0)
            ensures(ledger::asset::total_supply(asset_definition: asset) >= 0)
            ensures(ledger::nft::owner(nft) == old(ledger::nft::owner(nft: nft)))
        {
            for i in range(3) invariant(i >= 0) invariant(i <= 3) {
                prove(i < 3,);
            }
            let List<int, 2> items = [1, 2];
            for item in items invariant(items.len() == 2) {
                prove(item == 1 || item == 2);
            }
        }
    }"#,
    );
    let pay = function(&program, "pay");
    // The ledger of a public `requires` is the executed read; everywhere else it is the effect
    // ledger.
    let balance = |clause: &TypedClause| {
        let mut executed = 0;
        let mut effect = Vec::new();
        visit_expressions(
            &clause.condition,
            &mut |expression| match expression.kind() {
                ExprKind::Call {
                    target: CallTarget::Builtin(Builtin::GetAccountBalance),
                    ..
                }
                | ExprKind::NamedCall {
                    target: CallTarget::Builtin(Builtin::GetAccountBalance),
                    ..
                } => executed += 1,
                ExprKind::Spec {
                    op: SpecOp::LedgerBalance,
                    args,
                } => effect.push(args.len()),
                _ => {}
            },
        );
        (executed, effect)
    };
    assert_eq!(balance(&pay.spec.requires[1]), (1, vec![]));
    assert_eq!(balance(&pay.spec.ensures[4]), (0, vec![2, 2]));
    assert_eq!(balance(&pay.spec.ensures[5]), (0, vec![3]));
    let ExprKind::Quantified {
        universal, binders, ..
    } = pay.spec.ensures[1].condition.kind()
    else {
        panic!("quantifier")
    };
    assert!(*universal);
    assert_eq!(
        binders,
        &[
            ("a".to_owned(), Type::AccountId),
            ("b".to_owned(), Type::AccountId)
        ]
    );
    let TypedStatement::For {
        invariants, body, ..
    } = &pay.body.statements[2]
    else {
        panic!("range loop after two entry checks")
    };
    assert_eq!(
        invariants
            .iter()
            .map(|clause| clause.text.as_str())
            .collect::<Vec<_>>(),
        ["i >= 0", "i <= 3"]
    );
    assert!(matches!(&body.statements[0], TypedStatement::Prove(clause) if clause.text == "i < 3"));
    let TypedStatement::ForEachMap { invariants, .. } = &pay.body.statements[4] else {
        panic!("list loop")
    };
    assert_eq!(invariants.len(), 1);
    assert_eq!(specification::body_clauses(&pay.body).len(), 5);
}

#[test]
fn specifications_are_contextual_names_elsewhere() {
    typed(
        "module Names { fn requires(int ensures) -> int { let invariant = ensures; invariant } fn old(int value) -> int { value } fn sum(int a, int b) -> int { a + b } fn implies(bool a) -> bool { a } fn forall(int value) -> int { value } fn exists(int result) -> int { let int total = sum(old(result), forall(1)); requires(total) } fn prove(int value) {} fn call() { prove(1); let _ = exists(1); let _ = implies(true); } }",
    );
}

#[test]
fn misplaced_and_ill_typed_specifications_have_stable_codes() {
    for (body, code, reported) in [
        // Conditions are `bool`.
        ("fn f(int a) requires(a) {}", "E_SPEC_TYPE", "a"),
        ("fn f(int a) ensures(a + 1) {}", "E_SPEC_TYPE", "a + 1"),
        ("invariant i(n);", "E_SPEC_TYPE", "n"),
        ("fn f() { prove(n); }", "E_SPEC_TYPE", "n"),
        (
            "fn f() { for i in range(2) invariant(i) {} }",
            "E_SPEC_TYPE",
            "i",
        ),
        ("fn f() ensures(forall(int x: x)) {}", "E_SPEC_TYPE", "x"),
        ("fn f() ensures(implies(n, true)) {}", "E_SPEC_TYPE", "n"),
        ("fn f() ensures(sum(n) == 0) {}", "E_SPEC_TYPE", "n"),
        (
            "fn f() ensures(old(m).get(1) == Option::none) {}",
            "E_SPEC_TYPE",
            "m",
        ),
        ("fn f(int a) ensures(n / a == 1) {}", "E_SPEC_TYPE", "n / a"),
        ("fn f(int a) ensures(n % a == 1) {}", "E_SPEC_TYPE", "n % a"),
        (
            "fn f() ensures(forall(StateMap<int, int> x: true)) {}",
            "E_SPEC_TYPE",
            "StateMap<int, int>",
        ),
        (
            "fn f(int a) ensures(ledger::nft::owner(nft: a) == ledger::nft::owner(nft: a)) {}",
            "E_SPEC_TYPE",
            "a",
        ),
        // `result` and `old`.
        (
            "fn f(int a) requires(result == a) {}",
            "E_RESULT_OUTSIDE_ENSURES",
            "result",
        ),
        (
            "kotoage fn f(int a) authorize(P) requires(result == a, E::Bad) {}",
            "E_RESULT_OUTSIDE_ENSURES",
            "result",
        ),
        (
            "fn f() ensures(result == 1) {}",
            "E_RESULT_OUTSIDE_ENSURES",
            "result",
        ),
        (
            "fn f() -> int ensures(old(result) == 1) { 1 }",
            "E_RESULT_OUTSIDE_ENSURES",
            "result",
        ),
        (
            "fn f() { let result = 1; prove(result == 1); }",
            "E_RESULT_OUTSIDE_ENSURES",
            "result",
        ),
        (
            "invariant i(result == 1);",
            "E_RESULT_OUTSIDE_ENSURES",
            "result",
        ),
        (
            "fn f() requires(old(n) == 1) {}",
            "E_OLD_OUTSIDE_POST",
            "old(n)",
        ),
        (
            "kotoage fn f() authorize(P) requires(old(n) == 1, E::Bad) {}",
            "E_OLD_OUTSIDE_POST",
            "old(n)",
        ),
        ("invariant i(old(n) == n);", "E_OLD_OUTSIDE_POST", "old(n)"),
        // Errors of `requires`.
        (
            "kotoage fn f(int a) authorize(P) requires(a > 0) {}",
            "E_REQUIRES_ERROR_MISSING",
            "a > 0",
        ),
        (
            "view fn f(int a) authorize(anyone) -> int requires(a > 0) { a }",
            "E_REQUIRES_ERROR_MISSING",
            "a > 0",
        ),
        (
            "kaizen(int a) requires(a > 0) {}",
            "E_REQUIRES_ERROR_MISSING",
            "a > 0",
        ),
        (
            "fn f(int a) requires(a > 0, E::Bad) {}",
            "E_REQUIRES_ERROR_PRIVATE",
            "E::Bad",
        ),
        (
            "kotoage fn f(int a) authorize(P) requires(a > 0, \"no\") {}",
            "K2003",
            "\"no\"",
        ),
        // Specification-only operations in an executed clause.
        (
            "kotoage fn f() authorize(P) requires(sum(m) == 0, E::Bad) {}",
            "E_SPEC_POSITION",
            "sum(m)",
        ),
        (
            "kotoage fn f() authorize(P) requires(implies(true, true), E::Bad) {}",
            "E_SPEC_POSITION",
            "implies(true, true)",
        ),
        (
            "kotoage fn f() authorize(P) requires(forall(int x: x == x), E::Bad) {}",
            "E_SPEC_POSITION",
            "forall(int x: x == x)",
        ),
        (
            "kotoage fn f(AssetDefinitionId a) authorize(P) requires(ledger::asset::total_supply(asset_definition: a) > 0, E::Bad) {}",
            "E_SPEC_POSITION",
            "ledger::asset::total_supply(asset_definition: a)",
        ),
        // Invariants mention durable state and constants only.
        (
            "invariant i(context::authority() == context::authority());",
            "E_SPEC_POSITION",
            "context::authority()",
        ),
        (
            "fn who() -> AccountId { context::authority() } invariant i(who() == who());",
            "E_SPEC_POSITION",
            "who() == who()",
        ),
        // Purity.
        (
            "fn f(Option<int> a) -> Option<int> ensures(a? == 1) { a }",
            "E_SPEC_IMPURE",
            "a?",
        ),
        (
            "fn f(Option<int> a) ensures(a.expect(E::Bad) == 1) {}",
            "E_SPEC_IMPURE",
            "a.expect(E::Bad)",
        ),
        (
            "fn f() ensures(m.get_or_insert(1, 2) == 2) {}",
            "E_SPEC_IMPURE",
            "m.get_or_insert(1, 2)",
        ),
        (
            "fn f() ensures(if true { n = 1; true } else { false }) {}",
            "E_SPEC_IMPURE",
            "n = 1;",
        ),
        (
            "fn f() ensures(if true { var x = 1; x == 1 } else { false }) {}",
            "E_SPEC_IMPURE",
            "var x = 1;",
        ),
        (
            "fn f() ensures(if true { require(true, E::Bad); true } else { false }) {}",
            "E_SPEC_IMPURE",
            "require(true, E::Bad);",
        ),
        (
            "fn bump() -> int { n = n + 1; n } fn f() ensures(bump() == 1) {}",
            "E_SPEC_IMPURE",
            "bump() == 1",
        ),
        (
            "fn bump() -> int { n = n + 1; n } fn inner() -> int { bump() } fn f() { prove(inner() == 1); }",
            "E_SPEC_IMPURE",
            "inner() == 1",
        ),
        (
            "fn bump() -> int { n = n + 1; n } invariant i(bump() == 1);",
            "E_SPEC_IMPURE",
            "bump() == 1",
        ),
    ] {
        rejects(&seiyaku(body), code, reported);
    }
}

#[test]
fn a_specification_cannot_depend_on_itself() {
    for body in [
        "fn f(int a) -> int ensures(f(a) == a) { a }",
        "fn g(int a) -> int { f(a) } fn f(int a) -> int ensures(g(a) == a) { a }",
    ] {
        let failures = analyze_source(&seiyaku(body)).expect_err("cyclic specification");
        assert_eq!(failures[0].0, "K2006", "{failures:?}");
    }
}

#[test]
fn test_functions_and_modules_reject_specifications() {
    let analyze = |source: &str| {
        let program = crate::parser::parse(source).unwrap_or_else(|error| panic!("{error}"));
        SemanticContext::with_capabilities(false, true)
            .analyze(&program)
            .map(|_| ())
            .map_err(|error| error.code())
    };
    for body in [
        "#[test] fn t() ensures(true) {}",
        "#[test] #[verified] fn t() {}",
        "#[test] fn t() { prove(true); }",
        "#[test] fn t() { for i in range(1) invariant(true) {} }",
    ] {
        assert_eq!(analyze(&seiyaku(body)), Err("E_SPEC_POSITION"), "{body}");
    }
    assert!(
        crate::parser::parse("module M { invariant i(true); }")
            .expect_err("module invariant")
            .contains("E_SPEC_POSITION")
    );
}

#[test]
fn secrets_never_enter_a_specification() {
    let program = crate::parser::parse(
        "seiyaku S { fn f(Secret<int> a) ensures(crypto::valcom(left: a, right: a) == crypto::valcom(left: a, right: a)) {} }",
    )
    .expect("parse secret specification");
    let error = SemanticContext::with_zk_enabled(true)
        .analyze(&program)
        .expect_err("secret specification");
    assert_eq!(error.code(), "E_SPEC_IMPURE");
}

#[test]
fn every_failing_clause_of_a_function_is_reported() {
    let failures = analyze_source(&seiyaku(
        "fn f(int a) requires(a) ensures(result == 1) ensures(sum(n) == 0) { let int b = true; }",
    ))
    .expect_err("four failures");
    assert_eq!(
        failures.iter().map(|failure| failure.0).collect::<Vec<_>>(),
        [
            "E_SPEC_TYPE",
            "E_RESULT_OUTSIDE_ENSURES",
            "E_SPEC_TYPE",
            "E_TYPE_ANNOTATION_MISMATCH"
        ]
    );
}

/// Remove every specification from `source` while keeping each remaining byte where it was, so
/// the two sources differ in nothing the compiler records.
fn without(source: &str, specifications: &[&str]) -> String {
    let mut stripped = source.to_owned();
    for specification in specifications {
        assert_eq!(source.matches(specification).count(), 1, "{specification}");
        let blank = specification
            .chars()
            .map(|character| if character == '\n' { '\n' } else { ' ' })
            .collect::<String>();
        stripped = stripped.replace(specification, &blank);
    }
    stripped
}
/// Compile typed HIR directly: these sources exercise code generation, not proofs.
fn compile(source: &str) -> (Vec<u8>, ivm_abi::metadata::EmbeddedContractInterfaceV1) {
    let output = Compiler::new()
        .compile_typed_program_with_manifest_and_report_diagnostics(
            typed(source),
            Some("specified.ko"),
        )
        .unwrap_or_else(|error| panic!("{source}\n{error}"));
    (output.artifact, output.contract_interface)
}

#[test]
fn specifications_do_not_change_the_artifact() {
    let source = r#"seiyaku Same {
        permission P;
        error enum E { Bad = 1 }
        struct Pair { int left, int right }
        state StateMap<int, int> m;
        state int n;
        invariant bounded(n >= 0 && sum(m) >= 0);
        hajimari() ensures(n == 0) { n = 0; }
        fn unused(int a) -> bool { a > 0 }
        #[verified]
        fn add(int a, int b) -> int
            requires(a >= 0)
            ensures(result == a + b)
        { prove(a + b >= b); a + b }
        kotoage fn run(int a) authorize(P) -> int
            ensures(implies(unused(a), result >= old(n)))
            ensures(forall(int k: implies(k != a, m.get(k) == old(m.get(k)))))
        {
            let Pair { left, right } = Pair { left: a, right: n };
            var int total = add(a: left, b: right);
            for i in range(4) invariant(total >= 0) invariant(match m.get(i) { Option::some(v) => { let doubled = v + v; doubled >= v }, Option::none => true, }) {
                total = total + i;
                prove(total >= i);
            }
            let List<Pair, 2> pairs = [Pair { left: 1, right: 2 }];
            for Pair { left: x, right: y } in pairs invariant(pairs.len() <= 2) {
                total = total + x + y;
            }
            prove(exists(int k: k == total));
            m[a] = total;
            n = total;
            return total;
        }
        view fn read() authorize(anyone) -> int ensures(result == n) { return n; }
    }"#;
    let specifications = [
        "invariant bounded(n >= 0 && sum(m) >= 0);",
        "ensures(n == 0)",
        "#[verified]",
        "requires(a >= 0)",
        "ensures(result == a + b)",
        "prove(a + b >= b);",
        "ensures(implies(unused(a), result >= old(n)))",
        "ensures(forall(int k: implies(k != a, m.get(k) == old(m.get(k)))))",
        "invariant(total >= 0) invariant(match m.get(i) { Option::some(v) => { let doubled = v + v; doubled >= v }, Option::none => true, })",
        "prove(total >= i);",
        "invariant(pairs.len() <= 2)",
        "prove(exists(int k: k == total));",
        "ensures(result == n)",
    ];
    assert_eq!(compile(source), compile(&without(source, &specifications)));
}

#[test]
fn public_requires_compiles_to_the_require_call_it_names() {
    let clause = r#"seiyaku Entry {
        permission P;
        error enum E { Bad = 1, Low = 2 }
        state StateMap<int, int> m;
        state int n;
        hajimari(int start) requires(start > 0, E::Bad) { n = start; }
        kotoage fn run(int a, Option<int> b) authorize(P) -> int
            requires(a > 0, E::Bad)
            requires(match b { Option::some(v) => v > n, Option::none => false, }, E::Low)
        { m[a] = n; return a; }
        view fn read(int a) authorize(anyone) -> int requires(m.contains(a), E::Low) { return a; }
    }"#;
    let written = r#"seiyaku Entry {
        permission P;
        error enum E { Bad = 1, Low = 2 }
        state StateMap<int, int> m;
        state int n;
        hajimari(int start) { require(start > 0, E::Bad); n = start; }
        kotoage fn run(int a, Option<int> b) authorize(P) -> int
        {
            require(a > 0, E::Bad);
            require(match b { Option::some(v) => v > n, Option::none => false, }, E::Low);
            m[a] = n; return a;
        }
        view fn read(int a) authorize(anyone) -> int { require(m.contains(a), E::Low); return a; }
    }"#;
    assert_eq!(compile(clause), compile(written));
    let (clause, written) = (typed(clause), typed(written));
    for name in ["hajimari", "run", "read"] {
        assert_eq!(
            function(&clause, name).body,
            function(&written, name).body,
            "{name}"
        );
    }
}

#[test]
fn specifications_contribute_no_access_effect_or_secret_flow() {
    let program = typed(&seiyaku(
        "view fn pure(int a) authorize(anyone) -> int ensures(m.get(a) == old(m.get(a)) && n == n) { prove(m.contains(a) || true); return a; }",
    ));
    let (reads, writes) = function_state_accesses(function(&program, "pure"), &program.states);
    assert!(
        reads.is_empty() && writes.is_empty(),
        "{reads:?} {writes:?}"
    );
}

#[test]
fn names_mentioned_only_by_a_specification_count_as_used() {
    let source = "seiyaku Used { state StateMap<int, int> seen; invariant i(sum(seen) == 0); fn helper(int a) -> bool { a > 0 } fn f(int _ignored, int only) -> int ensures(helper(only)) { let Result<int, int> outcome = Result::ok(1); prove(outcome.is_ok()); 1 } kotoage fn run() authorize(anyone) -> int { let kept = 1; prove(kept == 1); return f(1, 2); } }";
    let (program, _) = {
        let source = SourceFile::new(SourceId(7), "used.ko", source);
        crate::parser::parse_source_spanned(&source, FrontendBudget::v1()).expect("parse")
    };
    let mut plain = program.program;
    crate::ast::strip_program_provenance(&mut plain);
    let warnings = crate::lint::lint_program(&plain);
    assert!(
        warnings
            .iter()
            .all(|warning| !warning.code.starts_with("unused")),
        "{warnings:?}"
    );
    typed(&source.replace(
        "state StateMap<int, int> seen;",
        "state StateMap<int, int> seen; error enum U { No = 1 }",
    ));
}
