//! Comparison of complete artifacts with their sources: what is proved, refuted and refused.

use super::{
    Validation,
    compare::{Sides, discharge},
    executor::End,
    image::{Image, Literal, Op},
    prepare, validate,
};
use crate::{
    compiler::CompilerOptions,
    semantic::{TypedItem, TypedProgram},
    session::{CompileRequest, CompilerSession, run_with_compiler_stack},
    verify::{
        ObligationKind, ObligationReport, ObligationStatus, VerificationOptions,
        VerificationReport, effectful_functions,
        exec::{Machine, decided},
        value,
    },
};
use ivm_abi::{
    IvmEngine, baseline::instruction::wide as baseline, metadata::ProgramMetadata, syscalls,
};

const SAVINGS: &str = r#"
seiyaku Savings {
    permission Operator;
    error enum SavingsError { NotPositive = 1, Insufficient = 2 }

    state StateMap<AccountId, quantity> balances;
    state quantity total;

    invariant backed(sum(balances) == total);

    hajimari() {
        total = 0;
    }

    kotoage fn deposit(AccountId owner, quantity amount) authorize(Operator)
        requires(amount > 0, SavingsError::NotPositive)
        ensures(balances.get(owner).unwrap_or(0) == old(balances.get(owner).unwrap_or(0)) + amount)
        ensures(total == old(total) + amount)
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
}
"#;

const GATE: &str = r#"
seiyaku Gate {
    permission Operator;
    error enum GateError { TooSmall = 1 }
    state int level;
    hajimari() { level = 10; }
    kotoage fn raise(int by) authorize(Operator)
        requires(by > 0, GateError::TooSmall)
        ensures(level > old(level))
    {
        level = level + by;
    }
}
"#;

const HELPER: &str = r#"
seiyaku Helper {
    permission Operator;
    error enum HelperError { Range = 1 }
    state int total;
    hajimari() { total = 0; }
    fn clamp(int _ value, int limit) -> int
        requires(limit >= 0)
        ensures(result >= 0 && result <= limit)
    {
        if value < 0 { 0 } else { if value > limit { limit } else { value } }
    }
    kotoage fn add(int value) authorize(Operator)
        ensures(total >= old(total) && total <= old(total) + 100)
    {
        total = total + clamp(value, limit: 100);
    }
}
"#;

const ACCOUNTS: &str = r#"
seiyaku Accounts {
    permission Operator;
    error enum AccountError { Missing = 1, Empty = 2 }
    state StateMap<AccountId, int> points;
    hajimari() {}
    kotoage fn spend(AccountId owner, int amount) authorize(Operator) -> Result<int, AccountError>
        requires(amount > 0, AccountError::Empty)
        ensures(implies(result.is_ok(), old(points.get(owner)).is_some()))
        ensures(implies(result.is_err(), points.get(owner) == old(points.get(owner))))
        ensures(implies(result.is_ok(), points.get(owner).unwrap_or(0) == old(points.get(owner).unwrap_or(0)) - amount))
    {
        let current = points.get(owner).ok_or(AccountError::Missing)?;
        if current < amount { return Result::err(AccountError::Empty); }
        points[owner] = current - amount;
        Result::ok(current - amount)
    }
    kotoage fn drop(AccountId owner) authorize(Operator) -> int
        ensures(!points.contains(owner))
        ensures(result == old(points.get(owner).unwrap_or(0)))
    {
        let current = points.get(owner).expect(AccountError::Missing);
        let _ = points.remove(owner);
        current
    }
}
"#;

const POSITIVE: &str = r#"
seiyaku Positive {
    permission Operator;
    error enum PositiveError { Negative = 1 }
    state StateMap<AccountId, int> points;
    invariant positive(forall(AccountId owner: points.get(owner).unwrap_or(1) > 0));
    hajimari() {}
    kotoage fn set(AccountId owner, int value) authorize(Operator)
        requires(value > 0, PositiveError::Negative)
    {
        points[owner] = value;
    }
    kotoage fn add(AccountId owner, int value) authorize(Operator)
        requires(value >= 0, PositiveError::Negative)
    {
        points[owner] = points.get(owner).unwrap_or(1) + value;
    }
}
"#;

const LOOPS: &str = r#"
seiyaku Loops {
    permission Operator;
    state int total;
    hajimari() { total = 0; }
    kotoage fn small() authorize(Operator)
        ensures(total == old(total) + 6)
    {
        for i in range(4) { total += i; }
    }
    kotoage fn large() authorize(Operator) -> int
        ensures(result == 1000)
    {
        var count = 0;
        for i in range(1000) invariant(count == i && i <= 1000) {
            count += 1;
        }
        count
    }
}
"#;

const TREASURY: &str = r#"
seiyaku Treasury {
    permission Operator;
    error enum TreasuryError { Same = 1 }
    kotoage fn pay(AccountId source, AccountId destination, AssetDefinitionId asset, quantity amount) authorize(Operator)
        requires(source != destination, TreasuryError::Same)
        ensures(ledger::asset::balance(account: source, asset_definition: asset) == old(ledger::asset::balance(account: source, asset_definition: asset)) - amount)
        ensures(ledger::asset::balance(account: destination, asset_definition: asset) == old(ledger::asset::balance(account: destination, asset_definition: asset)) + amount)
        ensures(ledger::asset::total_supply(asset_definition: asset) == old(ledger::asset::total_supply(asset_definition: asset)))
    {
        ledger::asset::transfer(source: source, destination: destination, asset_definition: asset, amount: amount);
    }
    kotoage fn issue(AccountId account, AssetDefinitionId asset, quantity amount) authorize(Operator)
        ensures(ledger::asset::total_supply(asset_definition: asset) == old(ledger::asset::total_supply(asset_definition: asset)) + amount)
    {
        ledger::asset::mint(account: account, asset_definition: asset, amount: amount);
    }
}
"#;

/// Private calls with product and sum results, a stored product, decimals, an enum and an event.
const CALLS: &str = r#"
seiyaku Calls {
    permission Operator;
    error enum CallError { Small = 1, Large = 2 }
    enum Tier { Low = 1, High = 2 }
    struct Quote { quantity amount; quantity fee; Tier tier; }
    event Paid { AccountId account; quantity amount; }

    state StateMap<AccountId, Quote> quotes;
    state decimal rate;
    state int count;

    hajimari() { rate = 0.5; count = 0; }

    fn quote(quantity amount, decimal share) -> Quote {
        var fee = amount * share;
        if fee > 10 { fee = 10; }
        let level = if amount > 100 { Tier::High } else { Tier::Low };
        Quote { amount: amount, fee: fee, tier: level }
    }

    fn checked(quantity amount) -> Result<quantity, CallError> {
        if amount < 1 { return Result::err(CallError::Small); }
        if amount > 1000 { return Result::err(CallError::Large); }
        Result::ok(amount + 1)
    }

    kotoage fn set(AccountId owner, quantity amount) authorize(Operator) {
        let value = checked(amount).expect(CallError::Small);
        let made = quote(value, rate);
        quotes[owner] = made;
        count = count + 1;
        emit Paid { account: owner, amount: made.amount };
    }

    kotoage fn double(AccountId owner, quantity amount) authorize(Operator) -> Result<quantity, CallError> {
        let first = checked(amount)?;
        let second = checked(first)?;
        let made = quote(second, rate);
        quotes[owner] = made;
        Result::ok(made.fee)
    }

    view fn tier(AccountId owner) authorize(anyone) -> Option<int> {
        match quotes.get(owner) {
            Option::some(found) => {
                if found.tier == Tier::High { Option::some(2) } else { Option::some(1) }
            },
            Option::none => { Option::none }
        }
    }
}
"#;

const ACCEPTANCE: [(&str, &str, usize); 8] = [
    ("Savings", SAVINGS, 3),
    ("Gate", GATE, 2),
    ("Helper", HELPER, 2),
    ("Accounts", ACCOUNTS, 3),
    ("Positive", POSITIVE, 3),
    ("Loops", LOOPS, 3),
    ("Treasury", TREASURY, 2),
    ("Calls", CALLS, 4),
];

fn engines() -> [CompilerOptions; 2] {
    [CompilerOptions::default(), CompilerOptions::c10()]
}

fn request(source: &str) -> CompileRequest<'_> {
    CompileRequest {
        source,
        source_name: Some("test.ko"),
    }
}

fn report(source: &str, options: CompilerOptions) -> VerificationReport {
    CompilerSession::new(options)
        .verify(
            request(source),
            &VerificationOptions {
                bytecode: true,
                ..VerificationOptions::default()
            },
        )
        .unwrap_or_else(|diagnostics| panic!("{}", diagnostics.render_human()))
}

fn bytecode(report: &VerificationReport) -> impl Iterator<Item = (&str, &ObligationReport)> {
    report
        .obligations()
        .filter(|(unit, _)| unit.kind == "bytecode")
        .map(|(unit, item)| (unit.name.as_str(), item))
}

fn describe<'a>(items: impl Iterator<Item = (&'a str, &'a ObligationReport)>) -> String {
    items
        .filter(|(_, item)| item.status != ObligationStatus::Proved)
        .map(|(name, item)| {
            format!(
                "{name}: {:?} {} {:?} {:?}\n",
                item.status, item.title, item.detail, item.counterexample
            )
        })
        .collect()
}

/// A typed program and the artifact the ordinary pipeline emits for it.
fn compiled(source: &str, options: CompilerOptions) -> (TypedProgram, Vec<u8>) {
    let session = CompilerSession::new(options);
    let artifact = session
        .build(request(source))
        .unwrap_or_else(|diagnostics| panic!("{}", diagnostics.render_human()))
        .artifact;
    let parsed = session
        .parse_compilation_unit(request(source))
        .expect("parses");
    let resolved = session.resolve_compilation_unit(parsed).expect("resolves");
    let program = session
        .type_effect_compilation_unit(resolved)
        .expect("checks");
    (program, artifact)
}

fn compare_with(program: &TypedProgram, artifact: &[u8]) -> Validation {
    run_with_compiler_stack(|| {
        validate(
            program,
            artifact,
            &effectful_functions(program),
            &VerificationOptions::default(),
        )
    })
    .expect("a worker is available")
}

/// Worst status of one function, or of all of them.
fn worst(validation: &Validation, function: Option<&str>) -> ObligationStatus {
    let items = || {
        validation
            .units
            .iter()
            .filter(|unit| function.is_none_or(|name| unit.name == name))
            .flat_map(|unit| &unit.obligations)
    };
    [
        ObligationStatus::Refuted,
        ObligationStatus::Unsupported,
        ObligationStatus::Unknown,
    ]
    .into_iter()
    .find(|status| items().any(|item| item.status == *status))
    .unwrap_or(ObligationStatus::Proved)
}

fn explain(validation: &Validation) -> String {
    describe(validation.units.iter().flat_map(|unit| {
        unit.obligations
            .iter()
            .map(|item| (unit.name.as_str(), item))
    }))
}

// ----- parts shared with the source executor ----------------------------------------------------------

#[test]
fn representable_numbers_have_a_mantissa_in_the_integer_domain() {
    use kotodama_verify::rational::{BigInt, Rational};
    let units = |value: BigInt| Rational::from(value);
    let whole = |value: BigInt| units(value * BigInt::from(10).pow(28));
    let limit = BigInt::from(2).pow(511);
    assert!(value::representable(&Rational::zero()));
    assert!(value::representable(&units(limit.clone() - 1)));
    assert!(value::representable(&units(-limit.clone())));
    assert!(!value::representable(&units(limit.clone() + 1)));
    // A whole number of that size has no fraction to store.
    assert!(value::representable(&whole(limit.clone() - 1)));
    assert!(!value::representable(&whole(limit)));
    assert!(!value::representable(
        &Rational::new(BigInt::from(1), BigInt::from(2)).expect("one half")
    ));
}

#[test]
fn path_facts_decide_what_they_imply_propositionally() {
    use kotodama_verify::term::Arena;
    let mut arena = Arena::new();
    let (a, b) = (arena.bool_var("a"), arena.bool_var("b"));
    let not_b = arena.not(b);
    let both = arena.and(vec![a, not_b]);
    let either = arena.or(vec![b, a]);
    assert_eq!(decided(&arena, &[both], a), Some(true));
    assert_eq!(decided(&arena, &[both], b), Some(false));
    assert_eq!(decided(&arena, &[both], either), Some(true));
    assert_eq!(decided(&arena, &[a], b), None);
    assert_eq!(decided(&arena, &[either], either), Some(true));
}

#[test]
fn a_queue_determines_its_instructions() {
    use crate::verify::state::{Fresh, Ledger};
    use kotodama_verify::term::{Arena, Poly};
    let mut arena = Arena::new();
    let start = Ledger::arbitrary(&mut arena, &mut Fresh::default());
    let mut queue = |instructions: &[(&str, i64)]| {
        let mut ledger = start.clone();
        for (label, argument) in instructions {
            ledger.queue(&mut arena, label, &[Poly::int(*argument)]);
        }
        ledger.queued
    };
    let one = queue(&[("a", 1), ("b", 2)]);
    assert_eq!(one, queue(&[("a", 1), ("b", 2)]));
    assert_ne!(one, queue(&[("b", 2), ("a", 1)]));
    assert_ne!(one, queue(&[("a", 1), ("b", 3)]));
    assert_ne!(one, queue(&[("a", 1)]));
}

#[test]
fn values_of_different_types_have_different_labels() {
    use crate::verify::builtins::{schema_label, with_types};
    use ivm_abi::state_value::{StateValueKindV1, StateValueNodeV1};
    let label = |kind| schema_label(&[StateValueNodeV1::Leaf(kind)]);
    let (int, decimal) = (
        label(StateValueKindV1::Int),
        label(StateValueKindV1::Decimal),
    );
    assert_ne!(int, decimal);
    assert_ne!(
        with_types("json_array", core::slice::from_ref(&int)),
        with_types("json_array", &[decimal])
    );
    assert_ne!(
        with_types("json_array", core::slice::from_ref(&int)),
        with_types("json_array", &[int.clone(), int])
    );
}

// ----- what is proved -------------------------------------------------------------------------------

#[test]
fn acceptance_contracts_are_validated_on_both_engines() {
    for (name, source, functions) in ACCEPTANCE {
        for options in engines() {
            let engine = options.engine;
            let report = report(source, options);
            assert_eq!(
                report.bytecode.map(|found| (found.validated, found.total)),
                Some((functions, functions)),
                "{name} {engine:?}\n{}",
                describe(bytecode(&report))
            );
            for (_, item) in bytecode(&report) {
                assert_eq!(item.kind, Some(ObligationKind::Bytecode));
                assert!(item.certificate.as_ref().is_some_and(|c| c.nodes > 0));
            }
        }
    }
}

/// A comparison of contradictory paths would prove anything.
#[test]
fn the_compared_paths_are_possible() {
    for (name, source, _) in ACCEPTANCE {
        let (program, artifact) = compiled(source, CompilerOptions::default());
        run_with_compiler_stack(|| {
            let image = Image::load(&artifact).expect("admitted");
            for TypedItem::Function(function) in &program.items {
                let mut machine = Machine::new(&program, effectful_functions(&program));
                machine.execute_exactly();
                if function.modifiers.kind == crate::ast::FunctionKind::Private {
                    continue;
                }
                let (entry, run) = prepare(&mut machine, &image, function)
                    .unwrap_or_else(|reason| panic!("{}", reason.0))
                    .expect("the artifact declares the entry");
                let possible = Sides::new(function, &entry, &run)
                    .possible(&mut machine)
                    .unwrap_or_else(|reason| panic!("{}", reason.0));
                assert!(possible, "{name}::{}", function.name);
            }
        })
        .expect("a worker is available");
    }
}

/// The example contracts of the IVM documentation: whatever is compared is proved.
#[test]
fn documented_examples_agree_with_their_bytecode() {
    let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ivm/docs/examples");
    let mut compared = 0;
    for entry in std::fs::read_dir(directory).expect("the examples exist") {
        let path = entry.expect("the example is readable").path();
        let Ok(source) = std::fs::read_to_string(&path) else {
            continue;
        };
        // A counted loop of a thousand iterations is covered by `Loops`.
        if path.extension().is_none_or(|extension| extension != "ko")
            || path.ends_with("05_range_for.ko")
        {
            continue;
        }
        let Ok(report) = CompilerSession::new(CompilerOptions::default()).verify(
            request(&source),
            &VerificationOptions {
                bytecode: true,
                ..VerificationOptions::default()
            },
        ) else {
            continue;
        };
        for (function, item) in bytecode(&report) {
            assert!(
                matches!(
                    item.status,
                    ObligationStatus::Proved | ObligationStatus::Unsupported
                ),
                "{} {function}: {} {:?} {:?}",
                path.display(),
                item.title,
                item.detail,
                item.counterexample
            );
        }
        compared += report.bytecode.map_or(0, |found| found.validated);
    }
    assert!(compared > 10, "{compared}");
}

// ----- what is refuted ------------------------------------------------------------------------------

/// The artifact of another program is not an artifact of this one.
fn miscompiled(source: &str, other: &str, function: &str, status: ObligationStatus, title: &str) {
    for options in engines() {
        let (program, _) = compiled(source, options.clone());
        let (_, artifact) = compiled(other, options);
        let validation = compare_with(&program, &artifact);
        let found = validation
            .units
            .iter()
            .find(|unit| unit.name == function)
            .expect("the function is compared");
        assert!(
            found
                .obligations
                .iter()
                .any(|item| item.status == status && item.title.contains(title)),
            "{}",
            explain(&validation)
        );
    }
}

/// The artifact of another program is not proved to implement this one, whether the difference
/// is refuted or rests on what the host returns.
fn differs(source: &str, other: &str, function: &str, title: &str) {
    for options in engines() {
        let (program, _) = compiled(source, options.clone());
        let (_, artifact) = compiled(other, options);
        let validation = compare_with(&program, &artifact);
        let found = validation
            .units
            .iter()
            .find(|unit| unit.name == function)
            .expect("the function is compared");
        assert!(
            found.obligations.iter().any(|item| {
                item.title.contains(title)
                    && matches!(
                        item.status,
                        ObligationStatus::Refuted | ObligationStatus::Unknown
                    )
            }),
            "{}",
            explain(&validation)
        );
    }
}

#[test]
fn bytecode_of_another_source_is_refuted() {
    // Without its specification, so the second source builds too.
    let plain = SAVINGS
        .lines()
        .filter(|line| !line.contains("invariant") && !line.trim().starts_with("ensures"))
        .collect::<Vec<_>>()
        .join("\n");
    let replaced = |from: &str, to: &str| {
        assert!(plain.contains(from), "{from}");
        plain.replace(from, to)
    };
    let refuted = ObligationStatus::Refuted;
    miscompiled(
        &plain,
        &replaced("        total = total + amount;\n", ""),
        "deposit",
        refuted,
        "`total`",
    );
    miscompiled(
        &plain,
        &replaced(
            "        balances[source] = balances.get(source).unwrap_or(0) - amount;\n        balances[destination] = balances.get(destination).unwrap_or(0) + amount;",
            "        let received = balances.get(destination).unwrap_or(0) + amount;\n        balances[source] = balances.get(source).unwrap_or(0) - amount;\n        balances[destination] = received;",
        ),
        "move_between",
        refuted,
        "`balances`",
    );
    // A dropped check, a stronger check and another error.
    miscompiled(
        &plain,
        &replaced(
            "        requires(balances.get(source).unwrap_or(0) >= amount, SavingsError::Insufficient)\n",
            "",
        ),
        "move_between",
        refuted,
        "with the error of the source",
    );
    miscompiled(
        &plain,
        &replaced(
            "requires(amount > 0, SavingsError::NotPositive)",
            "requires(amount > 1, SavingsError::NotPositive)",
        ),
        "deposit",
        refuted,
        "returns wherever the source returns",
    );
    miscompiled(
        &plain,
        &replaced("SavingsError::Insufficient)", "SavingsError::NotPositive)"),
        "move_between",
        refuted,
        "with the error of the source",
    );
    // Another authorization is another entry.
    miscompiled(
        &plain,
        &replaced(
            "quantity amount) authorize(Operator)",
            "quantity amount) authorize(anyone)",
        ),
        "deposit",
        refuted,
        "declares the entry",
    );
}

#[test]
fn a_counterexample_names_source_values() {
    let plain = |update: &str| {
        format!(
            "seiyaku Counter {{ permission Operator; state int level; hajimari() {{ level = 0; }} \
             kotoage fn add(int by) authorize(Operator) {{ level = level {update} by; }} }}"
        )
    };
    let (program, _) = compiled(&plain("+"), CompilerOptions::default());
    let (_, artifact) = compiled(&plain("-"), CompilerOptions::default());
    let validation = compare_with(&program, &artifact);
    let item = validation
        .units
        .iter()
        .flat_map(|unit| &unit.obligations)
        .find(|item| item.status == ObligationStatus::Refuted)
        .unwrap_or_else(|| panic!("{}", explain(&validation)));
    assert!(item.counterexample.iter().any(|(name, _)| name == "by"));
    assert!(item.location.is_some());
}

#[test]
fn imported_calls_authenticate_target_binding_arguments_prefix_and_failures() {
    use crate::linker::{
        ModuleBuildGraph, SourceContractArtifact, SourceLinkRequest, SourceModuleUnit,
    };
    let pool = r"seiyaku Pool {
        state StateMap<int, int> Counts;
        view fn owner() authorize(anyone) -> AccountId { return context::authority(); }
        view fn alternative() authorize(anyone) -> AccountId { return context::authority(); }
        kotoage fn change() authorize(anyone) -> AccountId { Counts[1] = 1; return context::authority(); }
    }";
    let caller = r#"seiyaku Caller {
        import seiyaku "pool.to" as Pool;
        kotoage fn read(bytes address, bytes alternate) authorize(anyone) -> AccountId {
            return Pool::at(address: address).owner();
        }
    }"#;
    for options in engines() {
        let session = CompilerSession::new(options);
        let compile = |source: &str, callee: &str| {
            let artifact = session.build(request(callee)).expect("callee").artifact;
            let input = SourceLinkRequest {
                root: SourceModuleUnit {
                    source_name: "app.ko".into(),
                    source: source.into(),
                },
                artifacts: vec![SourceContractArtifact {
                    source_name: "pool.to".into(),
                    artifact,
                }],
                sources: vec![],
                imports: vec![],
                packages: vec![],
            };
            let program = ModuleBuildGraph::default()
                .link(input, session.linker_options())
                .expect("linked")
                .program;
            let artifact = session
                .build_typed_program(program.clone(), Some("app.ko"))
                .expect("caller")
                .artifact;
            (program, artifact)
        };
        let (program, artifact) = compile(caller, pool);
        let same = compare_with(&program, &artifact);
        assert_eq!(same.validated, 1, "{}", explain(&same));
        for altered in [
            caller.replace("address: address", "address: alternate"),
            caller.replace(".owner()", ".alternative()"),
            caller.replace(".owner()", ".change()"),
        ] {
            let (_, changed) = compile(&altered, pool);
            assert_eq!(compare_with(&program, &changed).validated, 0, "{altered}");
        }
        // When both receivers fail, a different call could propagate a
        // different child error. Check this independently of success output.
        let (_, changed_target) = compile(
            &caller.replace("address: address", "address: alternate"),
            pool,
        );
        let changed = compare_with(&program, &changed_target);
        assert!(
            changed
                .units
                .iter()
                .flat_map(|unit| &unit.obligations)
                .any(
                    |item| item.title.contains("rejects with the error of the source")
                        && matches!(
                            item.status,
                            ObligationStatus::Unknown | ObligationStatus::Refuted
                        )
                ),
            "{}",
            explain(&changed)
        );
        let price = r"seiyaku Prices {
            view fn quote(quantity input, int side, quantity minimum, bool full) authorize(anyone) -> (quantity, int) {
                return (input, side);
            }
        }";
        let relay = r#"seiyaku Relay {
            import seiyaku "pool.to" as Pool;
            view fn relay(bytes addr, quantity a, quantity b, int side) authorize(anyone) -> (quantity, int) {
                return Pool::at(address: addr).quote(side: side, full: true, input: a, minimum: b);
            }
        }"#;
        let (program, artifact) = compile(relay, price);
        let valid = compare_with(&program, &artifact);
        assert_eq!(valid.validated, 1, "{}", explain(&valid));
        for changed in [
            relay.replace("full: true", "full: false"),
            relay.replace("minimum: b", "minimum: a"),
        ] {
            let (_, altered) = compile(&changed, price);
            assert_eq!(compare_with(&program, &altered).validated, 0);
        }
        let (program, _) = compile(caller, pool);
        let mutating = caller.replace(".owner()", ".change()");
        let (source, artifact) = compile(&mutating, pool);
        let valid = compare_with(&source, &artifact);
        assert_eq!(valid.validated, 1, "{}", explain(&valid));

        // A child may consume a prefunded balance. The transfer prefix
        // must agree even on paths where that child aborts.
        let route = r#"seiyaku Route {
            import seiyaku "pool.to" as Pool;
            permission Operator;
            state StateMap<int, int> N;
            kotoage fn route(bytes addr, AccountId a, AccountId b, AssetDefinitionId asset,
                quantity amount, quantity other) authorize(Operator) -> AccountId {
                ledger::asset::transfer(source: a, destination: b, asset_definition: asset, amount: amount);
                let result = Pool::at(address: addr).change();
                N[1] = 1;
                return result;
            }
        }"#;
        let (source, artifact) = compile(route, pool);
        let valid = compare_with(&source, &artifact);
        assert_eq!(valid.validated, 1, "{}", explain(&valid));
        for alteration in ["amount: other", "amount: 1"] {
            let (_, artifact) = compile(&route.replace("amount: amount", alteration), pool);
            let changed = compare_with(&source, &artifact);
            for aspect in [
                "rejects with the error of the source",
                "queued ledger effects",
            ] {
                assert!(
                    changed
                        .units
                        .iter()
                        .flat_map(|u| &u.obligations)
                        .any(|claim| claim.title.contains(aspect)
                            && matches!(
                                claim.status,
                                ObligationStatus::Unknown | ObligationStatus::Refuted
                            )),
                    "{}",
                    explain(&changed)
                );
            }
        }
        let transfer = "ledger::asset::transfer(source: a, destination: b, asset_definition: asset, amount: amount);";
        let other = transfer.replace("amount: amount", "amount: other");
        let ordered = route.replace(transfer, &format!("{transfer} {other}"));
        let reversed = route.replace(transfer, &format!("{other} {transfer}"));
        let (spec, artifact) = compile(&ordered, pool);
        let valid = compare_with(&spec, &artifact);
        assert_eq!(valid.validated, 1, "{}", explain(&valid));
        let (_, artifact) = compile(&reversed, pool);
        let changed = compare_with(&spec, &artifact);
        assert!(
            changed
                .units
                .iter()
                .flat_map(|u| &u.obligations)
                .any(
                    |claim| claim.title.contains("rejects with the error of the source")
                        && matches!(
                            claim.status,
                            ObligationStatus::Unknown | ObligationStatus::Refuted
                        )
                ),
            "{}",
            explain(&changed)
        );
        // No second child, local state changes or non-transfer prefixes.
        for prior in [
            "let _ = Pool::at(address: addr).change();",
            "N[1] = 2;",
            "ledger::asset::mint(account: b, asset_definition: asset, amount: amount);",
        ] {
            let unsupported = route.replace("let result =", &format!("{prior} let result ="));
            let (program, artifact) = compile(&unsupported, pool);
            assert_eq!(
                worst(&compare_with(&program, &artifact), None),
                ObligationStatus::Unsupported
            );
        }
        let (_, rebound) = compile(caller, &pool.replace("alternative", "new_view"));
        assert_eq!(compare_with(&program, &rebound).validated, 0);
    }
}

#[test]
fn independent_optional_reads_preserve_each_key_and_default() {
    // A complete enumeration would require 4096 paths.
    let maps = (0..12)
        .map(|i| format!("state StateMap<Name, int> A{i};"))
        .collect::<Vec<_>>()
        .join("\n");
    let values = (0..12)
        .map(|i| format!("A{i}.get(key: k).unwrap_or(default: 0)"))
        .collect::<Vec<_>>()
        .join(", ");
    let types = ["int"; 12].join(", ");
    let source = format!(
        "seiyaku Mirrors {{
        {maps}
        view fn read(Name k) authorize(anyone) -> ({types}) {{
            return ({values});
        }}
    }}"
    );
    for options in engines() {
        let result = report(&source, options);
        assert_eq!(
            result.bytecode.map(|b| (b.validated, b.total)),
            Some((1, 1)),
            "{}",
            describe(bytecode(&result))
        );
    }
    for other in [
        source.replacen("default: 0", "default: 1", 1),
        source.replace("A11.get", "A0.get"),
    ] {
        differs(&source, &other, "read", "the result is the source result");
    }
    // A failure reached only on the present arm must not disappear at a join.
    let artifact = Mutable::new(&source);
    let calls = artifact.calls(syscalls::SYSCALL_STATE_VALUE_DECODE);
    assert_eq!(calls.len(), 12);
    artifact.does_not_survive(calls[0], call(syscalls::SYSCALL_ABORT));
}

#[test]
fn spilled_optional_accounts_are_resolved_at_private_calls() {
    // Exceed the first enumeration budget. An account pointer cannot be
    // selected as a numeric envelope. Both its present and absent values
    // must survive the intervening reads and the private argument table.
    let maps = (0..11)
        .map(|i| format!("state StateMap<Name, int> A{i};"))
        .collect::<Vec<_>>()
        .join("\n");
    let values = (0..11)
        .map(|i| format!("A{i}.get(key: k).unwrap_or(default: 0)"))
        .collect::<Vec<_>>()
        .join(", ");
    let types = ["int"; 11].join(", ");
    let source = format!(
        "seiyaku Owners {{
            {maps}
            state StateMap<Name, AccountId> Owner;
            fn copy_account(AccountId _ value) -> AccountId {{ return value; }}
            view fn read(Name k, Name other, AccountId fallback, AccountId alternate)
                authorize(anyone) -> ({types}, AccountId) {{
                let owner = Owner.get(key: k).unwrap_or(default: fallback);
                return ({values}, copy_account(owner));
            }}
        }}"
    );
    for options in engines() {
        let result = report(&source, options);
        assert_eq!(
            result.bytecode.map(|b| (b.validated, b.total)),
            Some((1, 1)),
            "{}",
            describe(bytecode(&result))
        );
    }
    for other in [
        source.replace("default: fallback", "default: alternate"),
        source.replace("Owner.get(key: k)", "Owner.get(key: other)"),
    ] {
        differs(&source, &other, "read", "the result is the source result");
    }
}

#[test]
fn asset_definition_reads_compare_the_key_and_optional_scale() {
    let source = r"seiyaku Precision {
        error enum Failure { Missing = 1, Same = 2 }
        view fn scale(AssetDefinitionId asset, AssetDefinitionId other) authorize(anyone) -> int {
            require(asset != other, Failure::Same);
            let definition = ledger::query::asset_definition(asset).expect(Failure::Missing);
            return definition.numeric_scale.unwrap_or(28);
        }
    }";
    for options in engines() {
        let result = report(source, options);
        assert_eq!(
            result.bytecode.map(|b| (b.validated, b.total)),
            Some((1, 1)),
            "{}",
            describe(bytecode(&result))
        );
    }
    for other in [
        source.replace("asset_definition(asset)", "asset_definition(other)"),
        source.replace("unwrap_or(28)", "unwrap_or(9)"),
    ] {
        differs(source, &other, "scale", "the result is the source result");
    }
    let artifact = Mutable::new(source);
    let calls = artifact.calls(syscalls::SYSCALL_CORE_QUERY_GET);
    assert_eq!(calls.len(), 1);
    artifact.does_not_survive(calls[0], nothing());
}

#[test]
fn asset_definition_optional_fields_are_independent_and_only_split_when_used() {
    // Six successful queries would have 4^6 combinations of description
    // and scale, even though this function observes neither of those fields.
    let source = r"seiyaku Snapshot {
        error enum Failure { Missing = 1 }
        view fn amounts(AssetDefinitionId a, AssetDefinitionId b, AssetDefinitionId c,
                        AssetDefinitionId d, AssetDefinitionId e, AssetDefinitionId f)
          authorize(anyone) -> (quantity, quantity, quantity, quantity, quantity, quantity) {
            let x = ledger::query::asset_definition(a).expect(Failure::Missing);
            let y = ledger::query::asset_definition(b).expect(Failure::Missing);
            let z = ledger::query::asset_definition(c).expect(Failure::Missing);
            let w = ledger::query::asset_definition(d).expect(Failure::Missing);
            let u = ledger::query::asset_definition(e).expect(Failure::Missing);
            let v = ledger::query::asset_definition(f).expect(Failure::Missing);
            return (x.total_quantity, y.total_quantity, z.total_quantity,
                    w.total_quantity, u.total_quantity, v.total_quantity);
        }
        view fn flags(AssetDefinitionId a) authorize(anyone) -> (bool, bool) {
            let x = ledger::query::asset_definition(a).expect(Failure::Missing);
            return (x.description.is_some(), x.numeric_scale.is_some());
        }
    }";
    for options in engines() {
        let result = report(source, options);
        assert_eq!(
            result.bytecode.map(|b| (b.validated, b.total)),
            Some((2, 2)),
            "{}",
            describe(bytecode(&result))
        );
    }
    differs(
        source,
        &source.replace("x.description.is_some()", "x.numeric_scale.is_some()"),
        "flags",
        "the result is the source result",
    );
}

#[test]
fn fresh_query_after_option_splits_uses_its_own_key() {
    let source = r"seiyaku Pair {
        error enum Failure { Missing = 1 }
        view fn scales(AssetDefinitionId a, AssetDefinitionId b) authorize(anyone) -> (int, int) {
            let x = ledger::query::asset_definition(a).expect(Failure::Missing);
            let y = ledger::query::asset_definition(b).expect(Failure::Missing);
            return (x.numeric_scale.unwrap_or(28), y.numeric_scale.unwrap_or(28));
        }
    }";
    let artifact = Mutable::new(source);
    assert_eq!(artifact.calls(syscalls::SYSCALL_CORE_QUERY_GET).len(), 2);
    differs(
        source,
        &source.replace("asset_definition(b)", "asset_definition(a)"),
        "scales",
        "the result is the source result",
    );
}

#[test]
fn conversion_to_integer_preserves_input_and_rounding_mode() {
    let source = "seiyaku Convert {
        view fn rounded(decimal a, decimal b) authorize(anyone) -> int {
            return decimal::to_int_round(value: a, mode: Rounding::ceil);
        }
        view fn truncate(decimal x) authorize(anyone) -> int {
            return decimal::to_int_trunc(x);
        }
    }";
    for options in engines() {
        let result = report(source, options);
        assert_eq!(
            result.bytecode.map(|b| (b.validated, b.total)),
            Some((2, 2)),
            "{}",
            describe(bytecode(&result))
        );
    }
    for other in [
        source.replace("::ceil", "::floor"),
        source.replace("value: a", "value: b"),
    ] {
        differs(source, &other, "rounded", "the result is the source result");
    }
}

#[test]
fn trigger_json_reads_compare_both_field_names() {
    let source = r#"seiyaku Trigger {
        permission Admin;
        trigger settlement -> settle {
            on execute trigger settlement;
            repeats indefinitely;
        }
        kotoage fn settle() authorize(Admin) -> int {
            let trigger_event = context::trigger_event();
            if let Option::some(id) = trigger_event.get_name(Name::parse("escrow_id")) {
                if let Option::some(code) = trigger_event.get_int(Name::parse("condition_code")) {
                    return code;
                }
            }
            return 0;
        }
    }"#;
    for options in engines() {
        let result = report(source, options);
        assert_eq!(
            result.bytecode.map(|b| (b.validated, b.total)),
            Some((1, 1)),
            "{}",
            describe(bytecode(&result))
        );
    }
    for key in ["escrow_id", "condition_code"] {
        differs(
            source,
            &source.replace(key, "other"),
            "settle",
            "the result is the source result",
        );
    }
}

#[test]
fn asset_registration_compares_all_five_arguments() {
    let source = r#"seiyaku Launch {
        permission Admin;
        kotoage fn create(AssetDefinitionId a, AssetDefinitionId b, DomainId home, DomainId other) authorize(Admin) {
            ledger::asset::register(asset_definition: a, name: "SALE",
                spec: NumericSpec::fractional(28), mintable: Mintable::Once, owning_domain: home);
        }
    }"#;
    for options in engines() {
        let result = report(source, options);
        assert_eq!(
            result.bytecode.map(|b| (b.validated, b.total)),
            Some((1, 1)),
            "{}",
            describe(bytecode(&result))
        );
    }
    for other in [
        source.replace("asset_definition: a", "asset_definition: b"),
        source.replace("SALE", "ROSE"),
        source.replace("fractional(28)", "fractional(27)"),
        source.replace("Mintable::Once", "Mintable::Infinitely"),
        source.replace("owning_domain: home", "owning_domain: other"),
    ] {
        differs(source, &other, "create", "queued ledger effects");
    }
}

#[test]
fn permissions_preserve_the_account_token_and_operation() {
    for ty in ["Name", "Json"] {
        let source = format!(
            "seiyaku Access {{
                permission Admin;
                kotoage fn permit(AccountId a, AccountId b, {ty} x, {ty} y) authorize(Admin) {{
                    ledger::permission::grant(account: a, permission: x);
                    ledger::permission::revoke(account: b, permission: y);
                }}
            }}"
        );
        let artifact = Mutable::new(&source);
        let calls = artifact.calls(syscalls::SYSCALL_GRANT_PERMISSION);
        assert_eq!(calls.len(), 1);
        artifact.does_not_survive(calls[0], call(syscalls::SYSCALL_REVOKE_PERMISSION));
        for other in [
            source.replace("account: a", "account: b"),
            source.replace("permission: x", "permission: y"),
        ] {
            differs(&source, &other, "permit", "queued ledger effects");
        }
    }
}

#[test]
fn recoverable_quantity_conversions_compare_both_outcomes() {
    for ty in ["int", "decimal"] {
        let source = format!(
            "seiyaku Conversion {{
                view fn amount({ty} value) authorize(anyone) -> quantity {{
                    return match quantity::try_from_{ty}(value: value) {{
                        Result::ok(converted) => converted,
                        Result::err(_) => 0,
                    }};
                }}
            }}"
        );
        for options in engines() {
            let result = report(&source, options);
            assert_eq!(
                result.bytecode.map(|b| (b.validated, b.total)),
                Some((1, 1)),
                "{}",
                describe(bytecode(&result))
            );
        }
        for other in [
            source.replace("=> converted", "=> 0"),
            source.replace("=> 0", "=> 1"),
        ] {
            differs(&source, &other, "amount", "the result is the source result");
        }
    }
}

#[test]
fn trigger_updates_compare_the_name_and_enabled_word() {
    let source = r#"seiyaku Switch {
        permission Operator;
        kotoage fn configure(bool enabled) authorize(Operator) {
            ledger::trigger::set_enabled(trigger: Name::parse("tick"), enabled: enabled);
        }
    }"#;
    for options in engines() {
        let result = report(source, options);
        assert_eq!(
            result.bytecode.map(|b| (b.validated, b.total)),
            Some((1, 1)),
            "{}",
            describe(bytecode(&result))
        );
    }
    for other in [
        source.replace("tick", "other"),
        source.replace("enabled: enabled", "enabled: 0 == 1"),
        source.replace("enabled: enabled", "enabled: 1 == 1"),
    ] {
        miscompiled(
            source,
            &other,
            "configure",
            ObligationStatus::Refuted,
            "queued ledger effects",
        );
    }
}

#[test]
fn transfer_scope_failure_cannot_move_past_a_nominal_rejection() {
    // Same queue on every success. If the asset is restricted, the first
    // version traps even for a == b, while the second rejects with Same.
    let transfer = "ledger::asset::transfer(source: a, destination: b, asset_definition: asset, amount: amount);";
    let guard = "require(a != b, RouteError::Same);";
    let contract = |body: &str| {
        format!(
            "seiyaku Route {{ permission Operator; error enum RouteError {{ Same = 1 }}
         kotoage fn pay(AccountId a, AccountId b, AssetDefinitionId asset, quantity amount)
             authorize(Operator) {{ {body} }} }}"
        )
    };
    let before = contract(&format!("{transfer} {guard}"));
    let after = contract(&format!("{guard} {transfer}"));
    differs(
        &before,
        &after,
        "pay",
        "rejects with the error of the source",
    );
    differs(
        &after,
        &before,
        "pay",
        "rejects with the error of the source",
    );
}

#[test]
fn queued_instructions_are_compared_one_by_one() {
    // Even a self-transfer is an effect. The difference depends on
    // transfer scope being available, so it is unknown rather than a
    // concrete counterexample. Never accept either altered trace.
    let contract = |body: &str| {
        format!(
            "seiyaku Loopback {{ permission Operator; kotoage fn pay(AccountId a, AccountId b, AssetDefinitionId asset, quantity amount) authorize(Operator) {{ {body} }} }}"
        )
    };
    let transfer = "ledger::asset::transfer(source: a, destination: b, asset_definition: asset, amount: amount);";
    let nothing = "ledger::asset::transfer(source: a, destination: a, asset_definition: asset, amount: amount);";
    miscompiled(
        &contract(transfer),
        &contract(&format!("{nothing} {transfer}")),
        "pay",
        ObligationStatus::Unknown,
        "queued ledger effects",
    );
    miscompiled(
        &contract(&format!("{nothing} {transfer}")),
        &contract(&format!("{transfer} {nothing}")),
        "pay",
        ObligationStatus::Unknown,
        "queued ledger effects",
    );
}

#[test]
fn a_scalar_that_disappears_is_a_difference() {
    // A view leaves `level` alone; nothing it does may remove it.
    let source = "seiyaku Gate { permission Operator; state int level; hajimari() { level = 1; } view fn read() authorize(anyone) -> int { level } }";
    let (program, artifact) = compiled(source, CompilerOptions::default());
    let statuses = run_with_compiler_stack(|| {
        let image = Image::load(&artifact).expect("admitted");
        let TypedItem::Function(function) = program
            .items
            .iter()
            .find(|TypedItem::Function(function)| function.name == "read")
            .expect("declared");
        let mut machine = Machine::new(&program, effectful_functions(&program));
        machine.execute_exactly();
        let (entry, mut run) = prepare(&mut machine, &image, function)
            .unwrap_or_else(|reason| panic!("{}", reason.0))
            .expect("the artifact declares the entry");
        let mut statuses = Vec::new();
        for exists in [true, false] {
            for end in &mut run.ends {
                if let End::Return { present, .. } = &mut end.what {
                    present.insert("level".to_owned(), exists);
                }
            }
            let aspects = Sides::new(function, &entry, &run)
                .aspects(&mut machine)
                .unwrap_or_else(|reason| panic!("{}", reason.0));
            let worst = aspects
                .into_iter()
                .map(|aspect| {
                    discharge(
                        &mut machine,
                        function,
                        aspect,
                        "level",
                        &VerificationOptions::default(),
                    )
                    .status
                })
                .max();
            statuses.push(worst);
        }
        statuses
    })
    .expect("a worker is available");
    assert_eq!(
        statuses,
        [
            Some(ObligationStatus::Proved),
            Some(ObligationStatus::Refuted)
        ]
    );
}

// ----- mutation of single instructions ----------------------------------------------------------------

/// An artifact of the default engine whose instruction words can be replaced.
struct Mutable {
    program: TypedProgram,
    artifact: Vec<u8>,
    code: usize,
}

impl Mutable {
    fn new(source: &str) -> Self {
        let (program, artifact) = compiled(source, CompilerOptions::default());
        let profile = ivm_abi::IvmProfileId::declared(&artifact).expect("a declared profile");
        assert_eq!(profile.engine(), IvmEngine::Baseline);
        let code = ProgramMetadata::parse_for_profile(&artifact, profile)
            .expect("metadata")
            .code_offset;
        let original = compare_with(&program, &artifact);
        assert_eq!(
            worst(&original, None),
            ObligationStatus::Proved,
            "{}",
            explain(&original)
        );
        Self {
            program,
            artifact,
            code,
        }
    }

    fn image(&self) -> Image {
        Image::load(&self.artifact).expect("admitted")
    }

    fn word(&self, index: usize) -> u32 {
        let at = self.code + 4 * index;
        let bytes: [u8; 4] = self.artifact[at..at + 4].try_into().expect("a word");
        u32::from_le_bytes(bytes)
    }

    /// The comparison after replacing one instruction.
    fn with(&self, index: usize, word: u32) -> Validation {
        assert_ne!(self.word(index), word, "instruction {index}");
        let mut artifact = self.artifact.clone();
        let at = self.code + 4 * index;
        artifact[at..at + 4].copy_from_slice(&word.to_le_bytes());
        compare_with(&self.program, &artifact)
    }

    /// Positions of one host call.
    fn calls(&self, number: u32) -> Vec<usize> {
        let image = self.image();
        (0..image.code.len())
            .filter(|index| image.code[*index] == Op::Syscall(number))
            .collect()
    }

    #[track_caller]
    fn dies(&self, index: usize, word: u32, status: ObligationStatus) {
        let validation = self.with(index, word);
        assert_eq!(
            worst(&validation, None),
            status,
            "instruction {index} as {word:#010x}\n{}",
            explain(&validation)
        );
    }

    #[track_caller]
    fn does_not_survive(&self, index: usize, word: u32) {
        let validation = self.with(index, word);
        assert_ne!(
            worst(&validation, None),
            ObligationStatus::Proved,
            "instruction {index} as {word:#010x} survives"
        );
        assert!(validation.validated < validation.total);
    }
}

/// A host call of the frozen engine.
fn call(number: u32) -> u32 {
    match u8::try_from(number) {
        Ok(short) => baseline_word(baseline::system::SCALL, 0, 0, short),
        Err(_) => (u32::from(baseline::system::SYSTEM) << 24) | number,
    }
}

fn baseline_word(op: u8, a: u8, b: u8, c: u8) -> u32 {
    u32::from_be_bytes([op, a, b, c])
}

/// An instruction without effect.
fn nothing() -> u32 {
    baseline_word(baseline::arithmetic::ADDI, 0, 0, 0)
}

#[test]
fn a_replaced_host_call_is_refuted() {
    let gate = Mutable::new(GATE);
    let refuted = ObligationStatus::Refuted;
    let add = gate.calls(syscalls::SYSCALL_INT_ADD)[0];
    gate.dies(add, call(syscalls::SYSCALL_INT_SUB), refuted);
    gate.dies(add, call(syscalls::SYSCALL_INT_MIN), refuted);
    let compare = gate.calls(syscalls::SYSCALL_INT_GT)[0];
    gate.dies(compare, call(syscalls::SYSCALL_INT_GE), refuted);
    gate.dies(compare, call(syscalls::SYSCALL_INT_LT), refuted);
    for set in gate.calls(syscalls::SYSCALL_STATE_SET) {
        gate.dies(set, call(syscalls::SYSCALL_STATE_DEL), refuted);
        gate.dies(set, nothing(), refuted);
    }

    let savings = Mutable::new(SAVINGS);
    for add in savings.calls(syscalls::SYSCALL_QUANTITY_ADD) {
        savings.dies(add, call(syscalls::SYSCALL_QUANTITY_SUB), refuted);
    }
    for set in savings.calls(syscalls::SYSCALL_STATE_SET) {
        savings.dies(set, nothing(), refuted);
    }

    let treasury = Mutable::new(TREASURY);
    let mint = treasury.calls(syscalls::SYSCALL_MINT_ASSET)[0];
    treasury.dies(mint, call(syscalls::SYSCALL_BURN_ASSET), refuted);
    let transfer = treasury.calls(syscalls::SYSCALL_TRANSFER_ASSET_SCOPED)[0];
    // Dropping or inserting a transfer can change an immediate scope
    // fault. Its availability is an opaque host decision.
    treasury.dies(transfer, nothing(), ObligationStatus::Unknown);
    // A transfer of the destination to itself, where an envelope was published.
    let publish = treasury
        .calls(syscalls::SYSCALL_INPUT_PUBLISH_TLV)
        .into_iter()
        .filter(|index| *index < transfer)
        .rev()
        .nth(3)
        .expect("the source, destination, definition and amount are published");
    treasury.dies(
        publish,
        call(syscalls::SYSCALL_TRANSFER_ASSET_SCOPED),
        ObligationStatus::Unknown,
    );
}

/// Every host call matters, except the publication of an envelope that denotes the same value.
#[test]
fn no_host_call_can_be_dropped() {
    for source in [GATE, HELPER, TREASURY] {
        let mutable = Mutable::new(source);
        let image = mutable.image();
        let mut dropped = 0;
        for (index, op) in image.code.iter().enumerate() {
            let Op::Syscall(number) = op else { continue };
            if *number == syscalls::SYSCALL_INPUT_PUBLISH_TLV {
                continue;
            }
            mutable.does_not_survive(index, nothing());
            dropped += 1;
        }
        assert!(dropped > 3);
    }
}

#[test]
fn control_flow_and_data_mutations_do_not_survive() {
    let gate = Mutable::new(GATE);
    let image = gate.image();
    let mut kinds = std::collections::BTreeSet::new();
    for (index, op) in image.code.iter().enumerate() {
        let word = gate.word(index);
        match op {
            // The other condition, and a target one instruction off.
            Op::Branch { .. } => {
                gate.does_not_survive(index, word ^ (1 << 24));
                gate.does_not_survive(index, word + 1);
                kinds.insert("branch");
            }
            // Another literal.
            Op::LiteralPointer { .. } | Op::LiteralWord { .. } => {
                for other in 0..image.literals.len() {
                    let other = u32::try_from(other).expect("few literals");
                    if (word & 0xffff) != other {
                        gate.does_not_survive(index, (word & 0xffff_0000) | other);
                    }
                }
                kinds.insert("literal");
            }
            // A return to another address.
            Op::JumpRegister { .. } => {
                gate.does_not_survive(index, word + (1 << 8));
                kinds.insert("return");
            }
            _ => {}
        }
    }
    assert_eq!(kinds.len(), 3);
    assert!(
        image
            .literals
            .iter()
            .any(|literal| matches!(literal, Literal::Pointer { .. }))
    );
}

#[test]
fn a_private_call_must_preserve_the_registers_of_its_caller() {
    let calls = Mutable::new(CALLS);
    let image = calls.image();
    let callables: Vec<usize> = image
        .interface
        .callables
        .iter()
        .filter(|callable| {
            !image
                .interface
                .entrypoints
                .iter()
                .any(|entry| entry.entry_pc == callable.entry_pc)
        })
        .filter_map(|callable| image.index(callable.entry_pc))
        .collect();
    assert!(!callables.is_empty(), "a function stays private");
    let mut restores = 0;
    for start in callables {
        // The restores of the epilogue stand between the result table and the return.
        let end = (start..image.code.len())
            .find(|index| matches!(image.code[*index], Op::JumpRegister { .. }))
            .expect("the function returns");
        for index in start..end {
            let Op::Load {
                rd,
                base: 31,
                offset,
            } = image.code[index]
            else {
                continue;
            };
            // Saved registers are stored by the prologue at the same offset.
            let saved = image.code[start..index].iter().any(|op| {
                matches!(op, Op::Store { value, base: 31, offset: at } if *value == rd && *at == offset)
            });
            if saved && rd < 29 {
                let validation = calls.with(index, nothing());
                if worst(&validation, None) != ObligationStatus::Proved {
                    restores += 1;
                }
            }
        }
    }
    assert!(restores > 0, "some caller relies on a restored register");
}

// ----- what is refused ------------------------------------------------------------------------------

#[test]
fn unmodelled_constructs_are_refused_not_skipped() {
    let report = report(
        r"
seiyaku Mixed {
    permission Operator;
    state int total;
    hajimari() { total = 0; }
    kotoage fn add(int value) authorize(Operator) { total = total + value; }
    view fn first(Json value, Name key) authorize(anyone) -> bool {
        value.get_bool(key).unwrap_or(false)
    }
}
",
        CompilerOptions::default(),
    );
    let coverage = report.bytecode.expect("the comparison ran");
    assert_eq!((coverage.validated, coverage.total), (2, 3));
    assert_eq!(coverage.status(), "partial");
    assert!(!report.is_proved());
    let refused: Vec<_> = bytecode(&report)
        .filter(|(_, item)| item.status == ObligationStatus::Unsupported)
        .collect();
    assert_eq!(refused.len(), 1);
    assert_eq!(refused[0].0, "first");
    assert!(
        refused[0].1.title.contains("JSON_GET_BOOL"),
        "{}",
        refused[0].1.title
    );
    assert_eq!(refused[0].1.kind, Some(ObligationKind::Bytecode));
    assert!(refused[0].1.id.contains("first/bytecode/"));
}

/// Lists a function allocates are compared like every other value: mutation through shared
/// handles, the bounded operations and their rejections, traversal, and durable state, which holds
/// contents that each read allocates anew.
#[test]
fn local_lists_are_compared() {
    let report = report(
        r"
seiyaku Lists {
    permission Operator;
    state List<int, 4> saved;
    hajimari() { saved = []; }
    view fn alias(int value) authorize(anyone) -> (int, int) {
        var List<int, 4> first = [1, 2];
        var second = first;
        second.push(value);
        (first.len(), first.get(2).unwrap_or(0))
    }
    view fn fallible(int index) authorize(anyone) -> (bool, bool, int, int) {
        var List<int, 2> items = [5];
        let pushed = items.try_push(6);
        let set = items.try_set(index, 7);
        let last = items.pop();
        (pushed.is_ok(), set.is_ok(), last.unwrap_or(0), items.len())
    }
    view fn checked(int index) authorize(anyone) -> int {
        var List<int, 4> items = [1, 2];
        items.set(index, 5);
        items.get(index).unwrap_or(0)
    }
    view fn shapes() authorize(anyone) -> (int, int, int) {
        let List<int, 4> numbers = [1, 2, 3];
        let doubled = [number * 2 for number in numbers if number > 1];
        let first = numbers.take(2);
        (doubled.len(), doubled.get(1).unwrap_or(0), first.len())
    }
    view fn live() authorize(anyone) -> int {
        var List<int, 4> numbers = [1, 2, 3];
        var total = 0;
        for number in numbers {
            if total == 0 {
                numbers.set(2, 10);
            }
            total += number;
        }
        total
    }
    kotoage fn store(int value) authorize(Operator) -> int {
        var List<int, 4> items = [value];
        saved = items;
        items.push(6);
        let copy = saved;
        copy.len()
    }
}
",
        CompilerOptions::default(),
    );
    let coverage = report.bytecode.expect("the comparison ran");
    let status = |name: &str| {
        bytecode(&report)
            .filter(|(unit, _)| *unit == name)
            .map(|(_, item)| item.status)
            .max_by_key(|status| *status != ObligationStatus::Proved)
    };
    for name in [
        "hajimari", "alias", "shapes", "live", "fallible", "checked", "store",
    ] {
        assert_eq!(
            status(name),
            Some(ObligationStatus::Proved),
            "{name}: {}",
            describe(bytecode(&report))
        );
    }
    assert_eq!((coverage.validated, coverage.total), (7, 7));
    // The stored list is compared by its contents.
    assert!(bytecode(&report).any(|(name, item)| {
        name == "store"
            && item
                .title
                .contains("`saved` is left as the source leaves it")
            && item.status == ObligationStatus::Proved
    }));
    // A position that is not constant is split into its values; the rest is proved unreachable.
    assert!(bytecode(&report).any(|(name, item)| name == "checked"
        && item.title.contains("is enumerated")
        && item.status == ObligationStatus::Proved));
}

const BOUNDARY: &str = r"
seiyaku Boundary {
    permission Operator;
    state List<int, 3> stored;
    hajimari() { stored = [1]; }
    view fn append(List<int, 3> items, int value) authorize(anyone) -> (bool, List<int, 3>) {
        var output = items;
        let pushed = output.try_push(value);
        (pushed.is_ok(), output)
    }
    view fn same(List<int, 4> items) authorize(anyone) -> List<int, 4> {
        items
    }
    view fn nested(List<List<int, 2>, 2> rows) authorize(anyone) -> (int, Option<List<int, 2>>) {
        (rows.len(), rows.get(0))
    }
    view fn present(Option<List<int, 2>> items) authorize(anyone) -> Option<List<int, 2>> {
        items
    }
    kotoage fn keep(List<int, 3> items) authorize(Operator) -> List<int, 3> {
        let previous = stored;
        stored = items;
        previous
    }
}
";

/// Lists cross the public boundary as allocations the host materializes from the argument record
/// and reads back from the result table: one path per length, compared by contents.
#[test]
fn public_lists_are_compared() {
    for options in engines() {
        let report = report(BOUNDARY, options);
        let coverage = report.bytecode.expect("the comparison ran");
        assert_eq!(
            (coverage.validated, coverage.total),
            (6, 6),
            "{}",
            describe(bytecode(&report))
        );
        assert!(bytecode(&report).any(|(name, item)| {
            name == "keep"
                && item
                    .title
                    .contains("`stored` is left as the source leaves it")
                && item.status == ObligationStatus::Proved
        }));
    }
    let refuted = ObligationStatus::Refuted;
    let replaced = |from: &str, to: &str| {
        assert!(BOUNDARY.contains(from), "{from}");
        BOUNDARY.replace(from, to)
    };
    miscompiled(
        BOUNDARY,
        &replaced("output.try_push(value)", "output.try_push(value + 1)"),
        "append",
        refuted,
        "the result is the source result",
    );
    miscompiled(
        BOUNDARY,
        &replaced("(rows.len(), rows.get(0))", "(rows.len(), rows.get(1))"),
        "nested",
        refuted,
        "the result is the source result",
    );
    miscompiled(
        BOUNDARY,
        &replaced("stored = items;", "stored = previous;"),
        "keep",
        refuted,
        "`stored`",
    );
}

const PAGES: &str = r"
seiyaku Pages {
    permission Operator;
    state StateMap<int, int> values;
    state StateMap<(int, bool), quantity> pairs;
    state Option<StateCursor<int>> resume;
    hajimari() { resume = Option::none; }
    view fn first() authorize(anyone) -> StatePage<int, int, 3> {
        values.page(after: Option::none, limit: 3)
    }
    view fn resumed(Option<StateCursor<int>> cursor) authorize(anyone) -> StatePage<int, int, 2> {
        values.page(after: cursor, limit: 2)
    }
    view fn tuples(Option<StateCursor<(int, bool)>> cursor) authorize(anyone) -> StatePage<(int, bool), quantity, 2> {
        pairs.page(after: cursor, limit: 2)
    }
    view fn total() authorize(anyone) -> int {
        var sum = 0;
        for item in values.take(3) {
            sum = sum + item.1;
        }
        sum
    }
    kotoage fn advance() authorize(Operator) -> int {
        let page = values.page(after: resume, limit: 2);
        resume = page.next;
        page.items.len()
    }
    view fn pair() authorize(anyone) -> (int, int) {
        let head = values.page(after: Option::none, limit: 2);
        let tail = values.page(after: head.next, limit: 2);
        (head.items.len(), tail.items.len())
    }
    kotoage fn rewritten() authorize(Operator) -> int {
        values[0] = 1;
        let page = values.take(1);
        values[0] = 5;
        var out = 0;
        for item in page {
            out = item.1;
        }
        out
    }
    kotoage fn written(int key) authorize(Operator) -> (int, Option<StateCursor<int>>) {
        values[key] = 1;
        let _ = values.remove(key + 1);
        let page = values.page(after: Option::none, limit: 2);
        (page.items.len(), page.next)
    }
}
";

/// A page is the host's function of the map's positions, the continuation and the limit: the
/// bytecode's scan and key reads return the source's page, one path per length and continuation,
/// and continuations cross the public boundary and durable state with their key schema checked.
#[test]
fn pages_and_cursors_are_compared() {
    for options in engines() {
        let report = report(PAGES, options);
        let coverage = report.bytecode.expect("the comparison ran");
        assert_eq!(
            (coverage.validated, coverage.total),
            (9, 9),
            "{}",
            describe(bytecode(&report))
        );
        for state in ["`resume`", "`values`"] {
            assert!(bytecode(&report).any(|(name, item)| {
                name == "advance"
                    && item.title.contains(state)
                    && item.status == ObligationStatus::Proved
            }));
        }
    }
    let replaced = |from: &str, to: &str| {
        assert!(PAGES.contains(from), "{from}");
        PAGES.replace(from, to)
    };
    // Another limit is another page.
    miscompiled(
        PAGES,
        &replaced(
            "values.page(after: cursor, limit: 2)\n",
            "values.page(after: Option::none, limit: 2)\n",
        ),
        "resumed",
        ObligationStatus::Unknown,
        "the result is the source result",
    );
    miscompiled(
        PAGES,
        &replaced("sum = sum + item.1;", "sum = sum + item.0;"),
        "total",
        ObligationStatus::Unknown,
        "the result is the source result",
    );
    // Whether the page continues is the host's, so a difference that needs it is `unknown`.
    miscompiled(
        PAGES,
        &replaced("resume = page.next;", "resume = Option::none;"),
        "advance",
        ObligationStatus::Unknown,
        "`resume`",
    );
    // A page's values are each side's own: a different value written before the scan is a
    // different result, not two contradictory facts about one shared value.
    differs(
        PAGES,
        &replaced("values[0] = 1;", "values[0] = 2;"),
        "rewritten",
        "the result is the source result",
    );
    // A second page from the first key again is not the page after the first one.
    differs(
        PAGES,
        &replaced(
            "values.page(after: head.next, limit: 2)",
            "values.page(after: Option::none, limit: 2)",
        ),
        "pair",
        "the result is the source result",
    );
    // A removal leaves a position the next scan meets.
    miscompiled(
        PAGES,
        &replaced("        let _ = values.remove(key + 1);\n", ""),
        "written",
        ObligationStatus::Unknown,
        "the result is the source result",
    );
}

const COLLECTIONS: &str = r"
seiyaku Collections {
    permission Operator;
    error enum CollectionError { Missing = 1 }
    event Batch { List<int, 3> items; int total; }
    state StateMap<int, List<int, 2>> slots;
    state StateMap<int, (bool, List<bool, 2>)> flags;
    hajimari() {}
    kotoage fn announce(List<int, 3> items, int total) authorize(Operator) {
        emit Batch { items: items, total: total };
    }
    kotoage fn store(int key, List<int, 2> items) authorize(Operator) {
        slots[key] = items;
    }
    view fn load(int key) authorize(anyone) -> Option<List<int, 2>> {
        slots.get(key)
    }
    kotoage fn grow(int key, int value) authorize(Operator) -> int {
        var items = slots.get(key).expect(CollectionError::Missing);
        let pushed = items.try_push(value);
        slots[key] = items;
        if pushed.is_ok() { items.len() } else { 0 }
    }
    kotoage fn mark(int key, (bool, List<bool, 2>) value) authorize(Operator) -> Option<(bool, List<bool, 2>)> {
        let previous = flags.remove(key);
        flags[key] = value;
        previous
    }
    view fn encoded(List<int, 2> items, int extra) authorize(anyone) -> Json {
        json { items: items, extra: extra }
    }
}
";

/// Lists inside events, JSON values and `StateMap` values are their contents: the length and the
/// active elements, as the machine encodes them.
#[test]
fn lists_in_events_json_and_maps_are_compared() {
    for options in engines() {
        let report = report(COLLECTIONS, options);
        let coverage = report.bytecode.expect("the comparison ran");
        assert_eq!(
            (coverage.validated, coverage.total),
            (7, 7),
            "{}",
            describe(bytecode(&report))
        );
    }
    let replaced = |from: &str, to: &str| {
        assert!(COLLECTIONS.contains(from), "{from}");
        COLLECTIONS.replace(from, to)
    };
    differs(
        COLLECTIONS,
        &replaced(
            "emit Batch { items: items,",
            "emit Batch { items: [total, total],",
        ),
        "announce",
        "the queued ledger effects are those of the source",
    );
    differs(
        COLLECTIONS,
        &replaced("slots[key] = items;\n    }", "slots[key] = [key];\n    }"),
        "store",
        "`slots`",
    );
    differs(
        COLLECTIONS,
        &replaced("items.try_push(value)", "items.try_push(value + 1)"),
        "grow",
        "`slots`",
    );
    differs(
        COLLECTIONS,
        &replaced("        previous\n", "        flags.get(key)\n"),
        "mark",
        "the result is the source result",
    );
    differs(
        COLLECTIONS,
        &replaced("json { items: items,", "json { items: [extra, extra],"),
        "encoded",
        "the result is the source result",
    );
}

#[test]
fn an_artifact_that_is_not_admitted_is_refused() {
    let (program, mut artifact) = compiled(GATE, CompilerOptions::default());
    let last = artifact.len() - 1;
    artifact.truncate(last);
    let validation = compare_with(&program, &artifact);
    assert_eq!(worst(&validation, None), ObligationStatus::Unsupported);
    assert_eq!(validation.validated, 0);
    assert!(explain(&validation).contains("not admitted"));
}

// ----- reports --------------------------------------------------------------------------------------

#[test]
fn the_report_lists_the_comparison_as_its_own_checker() {
    let checkers = |report: &VerificationReport| {
        let text = norito::json::to_string(&report.to_json()).expect("serializes");
        let at = text.find("ivm-bytecode").expect("the checker is listed");
        let start = text[..at].rfind('{').expect("an object");
        let end = at + text[at..].find("}]").expect("the last checker");
        text[start..=end].to_owned()
    };
    let without = CompilerSession::new(CompilerOptions::default())
        .verify(request(GATE), &VerificationOptions::default())
        .expect("checks");
    assert!(without.bytecode.is_none());
    assert!(checkers(&without).contains("\"status\":\"not_run\""));
    let with = report(GATE, CompilerOptions::default());
    let checker = checkers(&with);
    assert!(checker.contains("\"status\":\"checked\""), "{checker}");
    assert!(checker.contains("\"validated\":2"), "{checker}");
    assert!(
        with.assumptions
            .iter()
            .any(|assumption| assumption.contains("bytecode comparison"))
    );
    // Every obligation has its own identity.
    let ids: std::collections::BTreeSet<_> = with
        .obligations()
        .map(|(_, item)| item.id.clone())
        .collect();
    assert_eq!(ids.len(), with.obligations().count());
}

#[test]
fn proofs_of_the_comparison_can_be_exported() {
    let report = CompilerSession::new(CompilerOptions::default())
        .verify(
            request(GATE),
            &VerificationOptions {
                bytecode: true,
                emit_lean: true,
                ..VerificationOptions::default()
            },
        )
        .expect("checks");
    for (_, item) in bytecode(&report) {
        assert!(
            item.lean
                .as_ref()
                .is_some_and(|text| text.contains("theorem"))
        );
    }
}

#[test]
fn building_does_not_need_the_comparison() {
    // `koto build` proves the specification and emits; it does not compare.
    CompilerSession::new(CompilerOptions::default())
        .build(request(CALLS))
        .unwrap_or_else(|diagnostics| panic!("{}", diagnostics.render_human()));
}
