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
pub(super) fn compiled(source: &str, options: CompilerOptions) -> (TypedProgram, Vec<u8>) {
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
    let zero = arena.falsity();
    let guard = arena.ite_formula(a, b, zero);
    let missing = arena.not(guard);
    let clause = arena.implies(a, b);
    let c = arena.bool_var("c");
    let unrelated = arena.and(vec![clause, c]);
    assert_eq!(decided(&arena, &[guard], b), Some(true));
    assert_eq!(decided(&arena, &[missing], b), None);
    assert_eq!(decided(&arena, &[clause], b), None);
    assert_eq!(decided(&arena, &[unrelated], b), None);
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
        // The view precedes the write to the caller's isolated cache.
        // Dropping a view or using another method must fail even though
        // its result has no effect on the later dispatch.
        let cached = route.replace(
            "let result =",
            "let _ = Pool::at(address: addr).owner(); N[2] = 2; let result =",
        );
        let (spec, artifact) = compile(&cached, pool);
        let valid = compare_with(&spec, &artifact);
        assert_eq!(valid.validated, 1, "{}", explain(&valid));
        for altered in [
            cached.replace("let _ = Pool::at(address: addr).owner();", ""),
            cached.replace(".owner()", ".alternative()"),
            cached.replace("N[2] = 2;", "N[2] = 3;"),
            cached.replace(
                "let _ = Pool::at(address: addr).owner();",
                "let _ = Pool::at(address: addr).owner(); let _ = Pool::at(address: addr).owner();",
            ),
        ] {
            let (_, artifact) = compile(&altered, pool);
            assert_eq!(compare_with(&spec, &artifact).validated, 0, "{altered}");
        }
        // Neither another mutating child nor a mint may precede the call.
        for prior in [
            "let _ = Pool::at(address: addr).change();",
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

// Exercise the joined source state directly. These guards are independent of
// whether this particular compiler build happens to join the fixture's paths.
fn check_repeated_call_joins(program: &TypedProgram) {
    use crate::{
        semantic::CallTarget,
        verify::{builtins, state::State},
    };
    let mut machine = Machine::new(program, effectful_functions(program));
    machine.execute_exactly();
    let function = machine.function("relay").expect("relay");
    let entry = machine.exact_entry(function).expect("exact source");
    let mut mutation = None;
    builtins::visit_calls(&function.body, &mut |target, _| {
        if let CallTarget::Contract(method) = target
            && !builtins::is_view_method(method)
        {
            mutation = builtins::call_signature(method);
        }
    });
    let signature = mutation.expect("imported mutation");
    let call = |machine: &mut Machine<'_>, state: &mut State, addr: &str| {
        let args = [entry.locals[addr].clone(), entry.locals["arg"].clone()];
        builtins::nested_call(machine, state, &signature, &args)
    };
    let mut first = entry.clone();
    let initial = call(&mut machine, &mut first, "addr").expect("first call");
    let mut alternate = entry.clone();
    call(&mut machine, &mut alternate, "other_addr").expect("other receiver");
    let mut twice = first.clone();
    let repeated = call(&mut machine, &mut twice, "addr").expect("second call");
    // The same binding and arguments can produce different results after
    // a mutation. Balances and owners must be forgotten again.
    assert_ne!(initial, repeated);
    let a = &first.durable.ledger;
    let b = &twice.durable.ledger;
    assert_ne!(a.queued, b.queued);
    assert_ne!(a.balance, b.balance);
    assert_ne!(a.supply, b.supply);
    assert_ne!(a.nft_owner, b.nft_owner);
    let mut event = first.clone();
    event.durable.ledger.queue(&mut machine.arena, "event", &[]);
    let guard = machine.arena.bool_var("choose");
    let base = (entry.path.len(), entry.commit.len());
    for (name, left, right, allowed) in [
        ("empty branch", &entry, &first, true),
        ("same receiver", &first, &twice, true),
        ("two receivers", &first, &alternate, false),
        ("other effect", &first, &event, false),
    ] {
        for (yes, no) in [(left, right), (right, left)] {
            let merged = State::merge(&mut machine.arena, guard, base, yes, no).expect("merge");
            let mut branch = merged.clone();
            assert_eq!(
                call(&mut machine, &mut branch, "addr").is_ok(),
                allowed,
                "{name}"
            );
            let mut branch = merged;
            assert!(
                call(&mut machine, &mut branch, "other_addr").is_err(),
                "{name}"
            );
        }
    }
}

#[test]
fn repeated_imported_calls_preserve_prefix_replies_and_failure_identity() {
    use crate::linker::{
        ModuleBuildGraph, SourceContractArtifact, SourceLinkRequest, SourceModuleUnit,
    };
    let pool = r"seiyaku Pool {
        state StateMap<int, int> Counts;
        view fn peek() authorize(anyone) -> int { return Counts.get(1).unwrap_or(0); }
        kotoage fn change(int value) authorize(anyone) -> int {
            let prior = Counts.get(1).unwrap_or(0);
            Counts[1] = value;
            return prior;
        }
    }";
    let first = "let first = Pool::at(address: addr).change(value: arg);";
    let view = "let _ = Pool::at(address: addr).peek();";
    let last = "let last = Pool::at(address: addr).change(value: arg);";
    let cache = "N[1] = 1;";
    let sequence = format!("{first} {view} {cache} {last} return last;");
    let transfer = "ledger::asset::transfer(source: a, destination: b, asset_definition: asset, amount: amount);";
    let errors = "rejects with the error of the source";
    let effects = "queued ledger effects";
    let result = "result is the source result";
    let check = |validation: &Validation, name: &str, title: &str, valid: bool| {
        assert!(
            validation
                .units
                .iter()
                .flat_map(|u| &u.obligations)
                .any(|item| item.title.contains(title)
                    && if valid {
                        item.status == ObligationStatus::Proved
                    } else {
                        matches!(
                            item.status,
                            ObligationStatus::Refuted | ObligationStatus::Unknown
                        )
                    }),
            "{name}: {title} (expected proved={valid})\n{}",
            explain(validation)
        );
    };
    for options in engines() {
        let session = CompilerSession::new(options);
        let build = |source: &str| session.build(request(source)).expect("pool").artifact;
        let original = build(pool);
        let rebound = build(&pool.replace("Counts[1] = value;", "Counts[2] = value;"));
        let compile = |body: &str| {
            let mut artifacts = vec![SourceContractArtifact {
                source_name: "pool.to".into(),
                artifact: original.clone(),
            }];
            let extra = if body.contains("Other::") {
                artifacts.push(SourceContractArtifact {
                    source_name: "other.to".into(),
                    artifact: rebound.clone(),
                });
                r#"import seiyaku "other.to" as Other;"#
            } else {
                ""
            };
            let caller = format!(
                r#"seiyaku Relay {{
                import seiyaku "pool.to" as Pool;
                {extra}
                permission Operator;
                state StateMap<int, int> N;
                event Seen {{ int value; }}
                kotoage fn relay(bytes addr, bytes other_addr, int arg, int other,
                    AccountId a, AccountId b, AssetDefinitionId asset, quantity amount)
                    authorize(Operator) -> int {{ {body} }}
            }}"#
            );
            let input = SourceLinkRequest {
                root: SourceModuleUnit {
                    source_name: "app.ko".into(),
                    source: caller,
                },
                artifacts,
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
        let (program, artifact) = compile(&sequence);
        let good = compare_with(&program, &artifact);
        assert_eq!(good.validated, 1, "{}", explain(&good));
        for title in [errors, effects, result] {
            check(&good, "unaltered", title, true);
        }
        check_repeated_call_joins(&program);
        // Keep both ordinals in the reference program. A failure here must
        // come from comparison, not an unmatched artifact binding.
        for (name, body) in [
            (
                "first argument",
                sequence.replace(first, &first.replace("value: arg", "value: other")),
            ),
            (
                "last argument",
                sequence.replace(last, &last.replace("value: arg", "value: other")),
            ),
            ("dropped ignored view", sequence.replace(view, "")),
            (
                "changed order",
                format!("{view} {first} {cache} {last} return last;"),
            ),
        ] {
            let (_, bytes) = compile(&body);
            let bad = compare_with(&program, &bytes);
            assert_eq!(bad.validated, 0, "{name}");
            check(&bad, name, errors, false);
            check(&bad, name, effects, false);
        }
        let (_, stale) = compile(&sequence.replace("return last;", "return first;"));
        let changed = compare_with(&program, &stale);
        check(&changed, "stale reply", errors, true);
        check(&changed, "stale reply", effects, true);
        check(&changed, "stale reply", result, false);

        for (name, body) in [
            (
                "different address",
                sequence.replace(last, &last.replace(": addr", ": other_addr")),
            ),
            (
                "rebound hash",
                sequence.replace(last, &last.replace("Pool::", "Other::")),
            ),
            (
                "other view after mutation",
                sequence.replace(view, &view.replace(": addr", ": other_addr")),
            ),
            (
                "other view first",
                format!("let _ = Pool::at(address: other_addr).peek(); {sequence}"),
            ),
            ("transfer first", format!("{transfer} {sequence}")),
            ("transfer between", sequence.replace(cache, transfer)),
            (
                "event between",
                sequence.replace(cache, "emit Seen { value: arg };"),
            ),
        ] {
            // Compare each caller to its own valid artifact, isolating the
            // unsupported effect history from an ordinary comparison failure.
            let (spec, bytes) = compile(&body);
            let refused = compare_with(&spec, &bytes);
            assert_eq!(
                worst(&refused, None),
                ObligationStatus::Unsupported,
                "{name}: {}",
                explain(&refused)
            );
            assert!(
                refused
                    .units
                    .iter()
                    .flat_map(|u| &u.obligations)
                    .any(|item| item.status == ObligationStatus::Unsupported
                        && item.title.contains("nested call")),
                "{name}: {}",
                explain(&refused)
            );
        }
    }
}

#[test]
fn guarded_arithmetic_keeps_failures_and_updates_on_their_own_arm() {
    // Even without the guard failures there are 2^11 paths. Each short
    // update has an overflow check and a nominal rejection.
    let source = r#"
seiyaku Guarded {
    error enum GuardError { TooLarge = 1, Other = 2 }
    view fn count(int bits, int initial, int cap) authorize(anyone) -> int {
        var n = bits;
        var total = initial;
        for _i in range(11) {
            if n % 2 == 1 {
                total = total + 1;
                require(total <= cap, GuardError::TooLarge);
            }
            n = n / 2;
        }
        return total;
    }
}"#;
    let (spec, artifact) = compiled(source, CompilerOptions::default());
    let good = compare_with(&spec, &artifact);
    assert_eq!(good.validated, 1, "{}", explain(&good));
    for changed in [
        source.replace("GuardError::TooLarge", "GuardError::Other"),
        source.replace("total + 1", "total + 2"),
        source.replace("total <= cap", "total < cap"),
    ] {
        let (_, bad) = compiled(&changed, CompilerOptions::default());
        let result = compare_with(&spec, &bad);
        assert!(
            matches!(
                worst(&result, None),
                ObligationStatus::Refuted | ObligationStatus::Unknown
            ),
            "{changed}: {}",
            explain(&result)
        );
    }
}

// Even after joining all the reads there are 2^11 combinations of
// conditional writes. The final guard reads a second map lazily.
const CONDITIONAL_STORES: &str = r#"
seiyaku Maturity {
    permission Operator;
    state StateMap<int, int> live;
    state StateMap<int, int> unlock;
    state StateMap<int, int> closed;
    kotoage fn advance(int now, int key, int other) authorize(Operator) -> int {
        var i = 0;
        for _step in range(10) {
            if live.get(i).unwrap_or(0) == 1 {
                closed[i] = 1;
            }
            i = i + 1;
        }
        if live.get(key).unwrap_or(0) == 1 && now >= unlock.get(key).unwrap_or(0) {
            closed[key] = 2;
        }
        return closed.get(0).unwrap_or(7);
    }
}"#;

#[test]
fn conditional_stores_keep_the_guard_key_and_value() {
    let source = CONDITIONAL_STORES;
    for options in engines() {
        let (spec, artifact) = compiled(source, options.clone());
        let good = compare_with(&spec, &artifact);
        assert_eq!(good.validated, 1, "{}", explain(&good));
        for changed in [
            source.replace("now >=", "now >"),
            source.replace("closed[key]", "closed[other]"),
            source.replace("closed[key] = 2", "closed[key] = 3"),
            source.replace("unlock.get(key)", "unlock.get(other)"),
        ] {
            let (_, bad) = compiled(&changed, options.clone());
            let result = compare_with(&spec, &bad);
            assert!(
                matches!(
                    worst(&result, None),
                    ObligationStatus::Refuted | ObligationStatus::Unknown
                ),
                "{changed}: {}",
                explain(&result)
            );
        }
    }
    // The first iteration may leave the old value in place or replace it.
    // The final store may alias that same key. Observe the actual result.
    for changed in [
        source.replace("closed[i] = 1", "closed[i] = 3"),
        source.replace("closed.get(0)", "closed.get(other)"),
        source.replace("unwrap_or(7)", "unwrap_or(8)"),
    ] {
        differs(
            source,
            &changed,
            "advance",
            "the result is the source result",
        );
    }
}

#[test]
fn conditional_stores_preserve_a_fault_on_the_writing_arm() {
    // The raw instruction mutation helper operates on the baseline engine.
    let artifact = Mutable::new(CONDITIONAL_STORES);
    let stores = artifact.calls(syscalls::SYSCALL_STATE_SET);
    assert!(stores.len() >= 2);
    // Also fault the final write so that all ten independent choices in
    // the loop still precede the failure and force the store join pass.
    for index in [stores[0], *stores.last().unwrap()] {
        let result = artifact.with(index, call(syscalls::SYSCALL_ABORT));
        assert!(
            result
                .units
                .iter()
                .flat_map(|unit| &unit.obligations)
                .any(|item| {
                    item.title
                        .contains("the bytecode returns wherever the source returns")
                        && matches!(
                            item.status,
                            ObligationStatus::Refuted | ObligationStatus::Unknown
                        )
                }),
            "aborting conditional store {index}: {}",
            explain(&result)
        );
        assert_eq!(result.validated, 0);
    }
}

#[test]
fn conditional_stores_keep_nested_word_decisions_independent() {
    use super::word::{Space, Word};
    use kotodama_verify::term::Arena;
    use std::rc::Rc;

    let mut arena = Arena::new();
    let (outer, inner) = (arena.bool_var("outer"), arena.bool_var("inner"));
    let (skip, absent) = (arena.not(outer), arena.not(inner));
    let pointer = Word::Address(Space::Region(1), 0);
    let nested = Word::Choice {
        yes: inner,
        no: absent,
        arms: Rc::new((pointer.clone(), Word::Const(0))),
    };
    let spill = Word::Choice {
        yes: outer,
        no: skip,
        arms: Rc::new((nested, Word::Const(1))),
    };
    assert_eq!(spill.resolve(&[inner]), Err(outer));
    assert_eq!(spill.resolve(&[outer]), Err(inner));
    assert_eq!(spill.resolve(&[inner, outer]), Ok(&pointer));
    assert_eq!(spill.resolve(&[outer, absent]), Ok(&Word::Const(0)));
    assert_eq!(spill.resolve(&[inner, skip]), Ok(&Word::Const(1)));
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
fn complementary_scalar_returns_keep_both_answers() {
    // Nine independent early returns would produce 512 source outcomes.
    let values = (0..9)
        .map(|i| format!("smaller(v{i}, limit: cap)"))
        .collect::<Vec<_>>()
        .join(", ");
    let args = (0..9)
        .map(|i| format!("int v{i}"))
        .collect::<Vec<_>>()
        .join(", ");
    let types = ["int"; 9].join(", ");
    let source = format!(
        r#"
seiyaku Selectors {{
    fn smaller(int _ value, int limit) -> int {{
        if value <= limit {{ return value; }}
        return limit;
    }}
    view fn read({args}, int cap) authorize(anyone) -> ({types}) {{
        return ({values});
    }}
}}"#
    );
    let (spec, artifact) = compiled(&source, CompilerOptions::default());
    let good = compare_with(&spec, &artifact);
    assert_eq!(good.validated, 1, "{}", explain(&good));
    for other in [
        source.replace("return value;", "return limit;"),
        source.replace("return limit;", "return value;"),
    ] {
        let (_, bad) = compiled(&other, CompilerOptions::default());
        let result = compare_with(&spec, &bad);
        assert!(
            matches!(
                worst(&result, None),
                ObligationStatus::Refuted | ObligationStatus::Unknown
            ),
            "{}",
            explain(&result)
        );
    }
}

#[test]
fn exact_entry_retries_only_with_complete_guarded_returns() {
    // Negation can overflow on the negative arm. Its extra check makes
    // the simple equal-prefix scalar join inapplicable (2^9 outcomes).
    let args = (0..9)
        .map(|i| format!("int v{i}"))
        .collect::<Vec<_>>()
        .join(", ");
    let values = (0..9)
        .map(|i| format!("magnitude(v{i})"))
        .collect::<Vec<_>>()
        .join(", ");
    let types = ["int"; 10].join(", ");
    let source = format!(
        r#"
seiyaku Magnitudes {{
    fn magnitude(int _ x) -> int {{
        if x < 0 {{ return 0 - x; }}
        return x;
    }}
    view fn read({args}) authorize(anyone) -> ({types}) {{
        let direction = v0 < v1 ? 1 : 0;
        return ({values}, direction);
    }}
}}"#
    );
    for options in engines() {
        let (spec, artifact) = compiled(&source, options.clone());
        run_with_compiler_stack(|| {
            let image = Image::load(&artifact).expect("admitted");
            let TypedItem::Function(entry) = spec
                .items
                .iter()
                .find(|TypedItem::Function(f)| f.name == "read")
                .expect("declared");
            let mut machine = Machine::new(&spec, effectful_functions(&spec));
            machine.execute_exactly();
            let (initial, run) = prepare(&mut machine, &image, entry)
                .unwrap_or_else(|error| panic!("{}", error.0))
                .expect("compatible descriptor");
            assert!(machine.source_retry && machine.join_exits);
            assert!(
                Sides::new(entry, &initial, &run)
                    .possible(&mut machine)
                    .unwrap_or_else(|error| panic!("{}", error.0))
            );
        })
        .expect("worker");
        let good = compare_with(&spec, &artifact);
        assert_eq!(good.validated, 1, "{}", explain(&good));
        for changed in [
            source.replace("? 1 : 0", "? 1 : 2"),
            source.replace("return x;", "return x + (0 / x);"),
        ] {
            let (_, altered) = compiled(&changed, options.clone());
            let diff = compare_with(&spec, &altered);
            assert_eq!(
                worst(&diff, None),
                ObligationStatus::Refuted,
                "{}",
                explain(&diff)
            );
        }
    }
}

#[test]
fn early_exits_preserve_both_counts_and_rejections() {
    // Each loop has 16 possible breaks and one normal exit. Crossing
    // those paths would exceed the 256-outcome source budget even after
    // joining private returns. Neither loop is summarized by an invariant.
    let source = r#"
seiyaku Counts {
    error enum CountError { Limit = 1, Changed = 2 }
    view fn read(int first, int second, int cap) authorize(anyone) -> (int, int) {
        var a = 0;
        var b = 0;
        for _left in range(16) {
            if a == first { break; }
            require(a != cap, CountError::Limit);
            a = a + 1;
        }
        for _right in range(16) {
            if b == second { break; }
            b = b + 1;
        }
        return (a, b);
    }
}"#;
    for options in engines() {
        let (spec, artifact) = compiled(source, options.clone());
        run_with_compiler_stack(|| {
            let image = Image::load(&artifact).expect("admitted");
            let TypedItem::Function(entry) = spec
                .items
                .iter()
                .find(|TypedItem::Function(f)| f.name == "read")
                .expect("declared");
            let mut machine = Machine::new(&spec, effectful_functions(&spec));
            machine.execute_exactly();
            let (initial, run) = prepare(&mut machine, &image, entry)
                .unwrap_or_else(|error| panic!("{}", error.0))
                .expect("compatible descriptor");
            assert!(machine.join_breaks);
            assert!(
                Sides::new(entry, &initial, &run)
                    .possible(&mut machine)
                    .unwrap_or_else(|error| panic!("{}", error.0))
            );
            assert_eq!(
                run.ends
                    .iter()
                    .filter(|e| matches!(e.what, End::Return { .. }))
                    .count(),
                1
            );
            assert_eq!(
                run.ends
                    .iter()
                    .filter(|e| matches!(e.what, End::Reject { .. }))
                    .count(),
                16
            );
        })
        .expect("worker");
        let good = compare_with(&spec, &artifact);
        assert_eq!(good.validated, 1, "{}", explain(&good));
        for changed in [
            source.replace("CountError::Limit", "CountError::Changed"),
            source.replace("a == first", "a != first"),
            source.replace("b == second", "b != second"),
            source.replace("b = b + 1;", "b = b + (b == 15 ? 2 : 1);"),
        ] {
            let (_, altered) = compiled(&changed, options.clone());
            let diff = compare_with(&spec, &altered);
            assert_eq!(
                worst(&diff, None),
                ObligationStatus::Refuted,
                "{}",
                explain(&diff)
            );
        }
    }
}

const PRIVATE_CLOSE: &str = r#"
seiyaku Closing {
    permission Operator;
    error enum CloseError { Below = 1, Above = 2 }
    state int minimum;
    state int settled;
    hajimari() { minimum = 1; settled = 0; }
    fn totals(int _ tick, int _ scale, quantity _ lot) -> (int, int, quantity) {
        require(tick >= minimum, CloseError::Below);
        return (tick, scale, lot);
    }
    kotoage fn close(int low, int high, int step, quantity size) authorize(Operator) -> quantity {
        let a = totals(low, step, size);
        let b = totals(high, step, size);
        settled = a.0;
        return b.2;
    }
}"#;

/// Use the production retry directly so these small examples do not
/// depend on reaching an enumeration limit in the ordinary comparison.
fn private_close(source: &TypedProgram, artifact: &[u8]) -> value::Modelled<super::UnitReport> {
    use crate::verify::exec::Failure;

    let image = Image::load(artifact).expect("compiled image");
    let mut machine = Machine::new(source, effectful_functions(source));
    machine.execute_exactly();
    let function = machine.function("close").expect("entry");
    let descriptor = super::declared(source, &image, function)?.expect("matching entry");
    let (helper, target) =
        super::private::candidate(&machine, &image, function).expect("one numeric helper");
    assert_eq!(helper.name, "totals");
    let entry = machine.retry_private(function, helper, target)?;
    let run = super::run_entry(&mut machine, &image, function, descriptor.entry_pc, &entry)?;
    let calls = run
        .checks
        .iter()
        .filter(|check| {
            matches!(
                &check.what.failure,
                Failure::NestedCall { binding: None, inputs } if inputs.len() == 3
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(calls.len(), 2);
    // A failure in the second call is reachable only after the first
    // accepted. Its own acceptance may never justify that check.
    for call in &calls {
        assert!(!call.what.prefix.contains(&call.what.condition));
    }
    assert!(calls[1].what.prefix.contains(&calls[0].what.condition));
    let mut unit = super::UnitReport::new("close", "bytecode");
    super::compare_prepared(
        &mut machine,
        &image,
        function,
        &VerificationOptions::default(),
        &mut unit,
        &entry,
        &run,
    )?;
    Ok(unit)
}

#[test]
fn private_comparison_requires_one_read_only_target_and_one_frame() {
    use super::private::candidate;

    run_with_compiler_stack(|| {
        for options in engines() {
            let (source, bytes) = compiled(PRIVATE_CLOSE, options.clone());
            let mut image = Image::load(&bytes).expect("compiled image");
            let mut machine = Machine::new(&source, effectful_functions(&source));
            machine.execute_exactly();
            let close = machine.function("close").expect("entry");
            let (helper, target) = candidate(&machine, &image, close).expect("unique helper");
            let descriptor = super::declared(&source, &image, close)
                .expect("supported")
                .expect("matching entry");
            let mut entry = machine
                .retry_private(close, helper, target)
                .expect("source");
            assert!(machine.private_proof().is_err());
            super::run_entry(&mut machine, &image, close, descriptor.entry_pc, &entry)
                .expect("observe the real frame");
            let (_, seen, frame) = machine.private_proof().expect("both sides").expect("proof");
            assert_eq!(seen, target);
            let args = ["low", "step", "size"].map(|name| entry.locals[name].clone());
            let [mut larger, mut inputs, mut outputs] = [frame; 3];
            larger.caller_bytes += 16;
            inputs.arg_offset += 8;
            outputs.result_offset += 8;
            for (pc, layout) in [
                (target + 1, frame),
                (target, larger),
                (target, inputs),
                (target, outputs),
            ] {
                assert!(machine.private_call(pc, layout, &mut entry, &args).is_err());
            }
            machine
                .private_call(target, frame, &mut entry, &args)
                .expect("original call");

            // Keep the same matching image. Only the source helper now writes.
            let writes = PRIVATE_CLOSE.replace("return (tick,", "settled = tick; return (tick,");
            let (effectful, _) = compiled(&writes, options);
            let mut other = Machine::new(&effectful, effectful_functions(&effectful));
            other.execute_exactly();
            let caller = other.function("close").expect("entry");
            assert!(!other.read_only(other.function("totals").expect("helper")));
            assert!(candidate(&other, &image, caller).is_none());

            // Exercise the selector itself, independently of artifact admission.
            let mut extra = image
                .interface
                .callables
                .iter()
                .find(|c| image.index(c.entry_pc) == Some(target))
                .unwrap()
                .clone();
            extra.entry_pc = (0..image.code.len())
                .map(|i| u64::try_from(i).unwrap() * 4)
                .find(|pc| image.interface.callables.iter().all(|c| c.entry_pc != *pc))
                .expect("unused word");
            image.interface.callables.push(extra);
            assert!(candidate(&machine, &image, close).is_none());
            // Even an incompatible schema must not share the target PC.
            let duplicate = image.interface.callables.last_mut().unwrap();
            duplicate.entry_pc = u64::try_from(target).unwrap() * 4;
            duplicate.arguments.nodes.clear();
            assert!(candidate(&machine, &image, close).is_none());
        }
    })
    .expect("worker");
}

#[test]
fn private_comparison_proves_the_body_before_using_both_calls() {
    run_with_compiler_stack(|| {
        for options in engines() {
            let (source, bytes) = compiled(PRIVATE_CLOSE, options.clone());
            let good = private_close(&source, &bytes).expect("supported");
            assert!(good.is_proved(), "{:?}", good.obligations);
            for private in [true, false] {
                assert!(good.obligations.iter().any(|item| {
                    item.title.starts_with("private `totals`:") == private
                        && item.title.contains("the result is the source result")
                        && item.certificate.as_ref().is_some_and(|c| c.nodes > 0)
                }));
            }

            // A different field, a different rejection, or an extra
            // checked overflow is a failed helper proof. No caller proof
            // may be released in any of these cases.
            for (from, to, title) in [
                ("(tick, scale, lot)", "(scale, tick, lot)", "source result"),
                (
                    "CloseError::Below",
                    "CloseError::Above",
                    "error of the source",
                ),
                (
                    "(tick, scale, lot)",
                    "(tick + 1, scale, lot)",
                    "wherever the source returns",
                ),
            ] {
                let (_, changed) = compiled(&PRIVATE_CLOSE.replace(from, to), options.clone());
                let bad = private_close(&source, &changed).expect("supported helper");
                assert!(
                    bad.obligations
                        .iter()
                        .all(|item| item.title.starts_with("private `totals`:"))
                );
                assert!(
                    bad.obligations.iter().any(|item| {
                        item.title.contains(title) && item.status != ObligationStatus::Proved
                    }),
                    "{to}: {:?}",
                    bad.obligations
                );
            }
        }
    })
    .expect("worker");
}

#[test]
fn private_comparison_checks_arguments_first_failure_and_caller_continuation() {
    run_with_compiler_stack(|| {
        for options in engines() {
            let (source, _) = compiled(PRIVATE_CLOSE, options.clone());
            for (from, to, title) in [
                (
                    "(high, step, size)",
                    "(high, low, size)",
                    "wherever the source returns",
                ),
                ("settled = a.0;", "settled = a.1;", "`settled`"),
                ("return b.2;", "return a.2;", "source result"),
                // Same success set, results and writes. The first failing
                // invocation can differ when both calls fail.
                (
                    "let a = totals(low, step, size);\n        let b = totals(high, step, size);",
                    "let b = totals(high, step, size);\n        let a = totals(low, step, size);",
                    "error of the source",
                ),
            ] {
                let (_, changed) = compiled(&PRIVATE_CLOSE.replace(from, to), options.clone());
                let bad = private_close(&source, &changed).expect("supported caller");
                assert!(
                    bad.obligations.iter().any(|item| {
                        !item.title.starts_with("private `totals`:")
                            && item.title.contains(title)
                            && matches!(
                                item.status,
                                ObligationStatus::Refuted | ObligationStatus::Unknown
                            )
                    }),
                    "{to}: {:?}",
                    bad.obligations
                );
            }
            // An otherwise identical caller may not reuse the entry
            // snapshot for a call after a write to durable state.
            let altered = PRIVATE_CLOSE.replace("let b =", "minimum = low; let b =");
            let (_, changed) = compiled(&altered, options);
            let error = private_close(&source, &changed).expect_err("stale snapshot");
            assert!(error.0.contains("unchanged entry snapshot"), "{}", error.0);
        }
    })
    .expect("worker");
}

#[test]
fn early_exits_meet_inside_a_private_pair_before_combining_the_fees() {
    // Both sides call a helper and write different words. The next
    // calculation must see the conditional values of both words.
    let source = r#"
seiyaku Fees {
    fn charge(int _ amount) -> int { return amount + 1; }
    fn terms(int _ a, int _ b, int _ side) -> (int, int) {
        var base = 0;
        var quote = 0;
        if side > 0 { base = charge(a); }
        else { quote = charge(b); }
        if base > 0 || quote > 0 { base = base + quote; }
        return (base, quote);
    }
    view fn read(int first, int second, int side) authorize(anyone) -> (int, int) {
        var a = 0;
        var b = 0;
        for _left in range(16) {
            if a == first { break; }
            a = a + 1;
        }
        for _right in range(16) {
            if b == second { break; }
            b = b + 1;
        }
        return terms(a, b, side);
    }
}"#;
    for options in engines() {
        let (spec, artifact) = compiled(source, options.clone());
        if options.engine == IvmEngine::Baseline {
            run_with_compiler_stack(|| {
                let image = Image::load(&artifact).expect("admitted");
                let TypedItem::Function(entry) = spec
                    .items
                    .iter()
                    .find(|TypedItem::Function(f)| f.name == "read")
                    .expect("declared");
                let mut machine = Machine::new(&spec, effectful_functions(&spec));
                machine.execute_exactly();
                let (_, run) = prepare(&mut machine, &image, entry)
                    .unwrap_or_else(|error| panic!("{}", error.0))
                    .expect("compatible descriptor");
                assert!(machine.join_breaks);
                assert_eq!(run.ends.len(), 1);
                assert!(matches!(run.ends[0].what, End::Return { .. }));
                assert!(!run.checks.is_empty());
            })
            .expect("worker");
        }
        let good = compare_with(&spec, &artifact);
        assert_eq!(good.validated, 1, "{}", explain(&good));
        let changed = source.replace("base = base + quote;", "base = base + quote + 1;");
        let (_, altered) = compiled(&changed, options);
        let diff = compare_with(&spec, &altered);
        assert_eq!(
            worst(&diff, None),
            ObligationStatus::Refuted,
            "{}",
            explain(&diff)
        );
    }
}

#[test]
fn early_exits_replay_the_reciprocal_under_the_original_sign_choice() {
    // Both helpers have two call sites so the compiler keeps the
    // private call boundaries. A single inlined expression would be
    // compared by the earlier block pass.
    let source = r#"
seiyaku Reciprocal {
    fn magnitude(int _ x) -> int {
        if x < 0 { return 0 - x; }
        return x;
    }
    fn price(int _ x, int _ end) -> int {
        var n = magnitude(x);
        for i in range(16) {
            if i == end { break; }
            n = n / 2;
        }
        if x < 0 { return 100 / n; }
        return n;
    }
    view fn read(int x, int y, int z) authorize(anyone) -> (int, int) {
        let value = price(x, y);
        var count = 0;
        for _j in range(16) {
            if count == z { break; }
            count = count + 1;
        }
        let other = price(z, y);
        return (other + value, count + magnitude(z));
    }
}"#;
    let (spec, artifact) = compiled(source, CompilerOptions::default());
    run_with_compiler_stack(|| {
        let image = Image::load(&artifact).expect("admitted");
        let TypedItem::Function(entry) = spec
            .items
            .iter()
            .find(|TypedItem::Function(f)| f.name == "read")
            .expect("declared");
        let mut machine = Machine::new(&spec, effectful_functions(&spec));
        machine.execute_exactly();
        let (initial, run) = prepare(&mut machine, &image, entry)
            .unwrap_or_else(|error| panic!("{}", error.0))
            .expect("compatible descriptor");
        assert!(machine.join_breaks);
        let divisor = run
            .checks
            .iter()
            .find(|check| {
                matches!(&check.what.failure,
            crate::verify::exec::Failure::Fault(reason) if reason.contains("divisor"))
            })
            .expect("nonconstant reciprocal");
        // Both signs are replayed in source, while the reciprocal still
        // requires the bytecode's negative branch in the actual premise.
        assert!(divisor.forks.is_empty());
        let sign = run.checks[0].what.prefix[initial.path.len()];
        assert!(divisor.what.prefix.contains(&sign));
    })
    .expect("worker");
    let good = compare_with(&spec, &artifact);
    assert_eq!(good.validated, 1, "{}", explain(&good));
    // A shortened replay prefix must not erase the guard of the
    // reciprocal itself. Inverting it changes both results and faults.
    let altered = source.replace("if x < 0 { return 100 / n;", "if x >= 0 { return 100 / n;");
    let (_, bytes) = compiled(&altered, CompilerOptions::default());
    let bad = compare_with(&spec, &bytes);
    assert_eq!(bad.validated, 0, "{}", explain(&bad));
    assert!(
        matches!(
            worst(&bad, None),
            ObligationStatus::Refuted | ObligationStatus::Unknown
        ),
        "{}",
        explain(&bad)
    );
    // The general counterexample search can run out of axiom instances.
    // Specialize both sides to the same witness. The source returns (0, 0)
    // immediately after both breaks. Only the mutant divides by zero.
    let witness = |program: &str| {
        program
            .replace("read(int x, int y, int z)", "read()")
            .replace(
                "let value =",
                "let x = 0; let y = 0; let z = 0; let value =",
            )
    };
    let (fixed, original) = compiled(&witness(source), CompilerOptions::default());
    let (_, mutant) = compiled(&witness(&altered), CompilerOptions::default());
    assert_eq!(compare_with(&fixed, &original).validated, 1);
    let bad = compare_with(&fixed, &mutant);
    assert_eq!(
        worst(&bad, None),
        ObligationStatus::Refuted,
        "{}",
        explain(&bad)
    );
}

/// Compare the production last pass on a small example so a negative
/// control need not first consume a million instructions. A bad proposed
/// sign reduction is injected only into the finished list of implications.
fn compare_guarded(spec: &TypedProgram, bytes: &[u8], corrupt: bool) -> Vec<ObligationReport> {
    run_with_compiler_stack(|| {
        let image = Image::load(bytes).expect("admitted");
        let TypedItem::Function(entry) = spec
            .items
            .iter()
            .find(|TypedItem::Function(f)| f.name == "apply")
            .expect("declared");
        let mut machine = Machine::new(spec, effectful_functions(spec));
        machine.execute_exactly();
        machine.guarded_returns = true;
        let (initial, mut run) = prepare(&mut machine, &image, entry)
            .unwrap_or_else(|error| panic!("{}", error.0))
            .expect("declared");
        assert!(!run.reductions.is_empty(), "no arithmetic branch decision");
        if corrupt {
            let (&(fact, decision), &pc) = run.reductions.iter().next().expect("a reduction");
            run.reductions
                .insert((fact, machine.arena.not(decision)), pc);
        }
        let options = VerificationOptions {
            emit_lean: true,
            ..VerificationOptions::default()
        };
        Sides::new(entry, &initial, &run)
            .aspects(&mut machine)
            .unwrap_or_else(|reason| panic!("{}", reason.0))
            .into_iter()
            .enumerate()
            .map(|(n, aspect)| {
                discharge(&mut machine, entry, aspect, &format!("guard_{n}"), &options)
            })
            .collect()
    })
    .expect("a worker is available")
}

#[test]
fn guarded_rows_preserve_the_last_fee_and_detect_a_wrong_field() {
    // Exercise the exact retry directly so a small negative control need
    // not exhaust the first pass. The only difference is the field loaded
    // by the consumer of the private result.
    let source = r#"
seiyaku RowTest {
    permission Operator;
    state int Latest;
    error enum Fault { Full = 1 }
    hajimari() { Latest = 2; }
    fn rows(int _ choose) -> List<(int, int), 2> {
        var List<(int, int), 2> data = [];
        if choose > 0 { data.try_push((7, 13)).expect(Fault::Full); }
        if choose > 1 { data.try_push((8, 31)).expect(Fault::Full); }
        return data;
    }
    kotoage fn apply_rows(int choose) authorize(Operator) -> int {
        let chosen = rows(choose);
        var last = Latest;
        for row in chosen { last = row.1; }
        Latest = last;
        return last;
    }
}
"#;
    let (spec, correct) = compiled(source, CompilerOptions::default());
    let (_, altered) = compiled(
        &source.replace("row.1", "row.0"),
        CompilerOptions::default(),
    );
    for (artifact, expected) in [
        (correct, ObligationStatus::Proved),
        (altered, ObligationStatus::Refuted),
    ] {
        let results = run_with_compiler_stack(|| {
            let image = Image::load(&artifact).expect("admitted");
            let TypedItem::Function(entry) = spec
                .items
                .iter()
                .find(|TypedItem::Function(f)| f.name == "apply_rows")
                .expect("entry");
            let mut machine = Machine::new(&spec, effectful_functions(&spec));
            machine.execute_exactly();
            machine.source_retry = true;
            machine.join_exits = true;
            machine.private_lists = true;
            machine.track_rows = true;
            machine.join_effects = true;
            machine.join_deletes = true;
            let (initial, run) = prepare(&mut machine, &image, entry)
                .unwrap_or_else(|e| panic!("{}", e.0))
                .expect("declared");
            Sides::new(entry, &initial, &run)
                .reports(
                    &mut machine,
                    &VerificationOptions {
                        emit_lean: true,
                        ..VerificationOptions::default()
                    },
                )
                .unwrap_or_else(|e| panic!("{}", e.0))
        })
        .expect("compiler stack");
        assert!(
            results
                .iter()
                .any(|c| c.title.contains("the result") && c.status == expected),
            "{results:?}"
        );
        assert!(
            results
                .iter()
                .any(|c| c.title.contains("Latest") && c.status == expected),
            "{results:?}"
        );
        if expected == ObligationStatus::Proved {
            assert!(results.iter().all(|c| c.status == expected), "{results:?}");
        }
    }
}

#[test]
fn guarded_returns_prove_sign_decisions_and_replay_rejections() {
    let source = r#"
seiyaku GuardedReturns {
    permission Operator;
    error enum ApplyError { OutOfRange = 1, Other = 2 }
    state int total;
    hajimari() { total = 0; }
    fn checked(int _ x, int limit) {
        if x == 0 { return; }
        require(x <= limit, ApplyError::OutOfRange);
        total = x;
    }
    kotoage fn apply(int change, int x, int limit) authorize(Operator) -> int {
        checked(x, limit: limit);
        if change > 0 {
            if change < 0 { return 9; }
            return 1;
        }
        if change < 0 {
            if change > 0 { return 8; }
            return -1;
        }
        return 0;
    }
}"#;
    for options in engines() {
        let (spec, artifact) = compiled(source, options.clone());
        let good = compare_guarded(&spec, &artifact, false);
        for report in &good {
            assert_eq!(
                report.status,
                ObligationStatus::Proved,
                "{} {:?}",
                report.title,
                report.detail
            );
        }
        let decisions = good
            .iter()
            .find(|o| o.title.contains("arithmetic branch decision"))
            .expect("decisions are checked");
        assert!(decisions.lean.as_ref().is_some_and(|s| !s.is_empty()));
        let corrupt = compare_guarded(&spec, &artifact, true);
        assert!(
            corrupt
                .iter()
                .any(|o| o.title.contains("arithmetic branch decision")
                    && o.status == ObligationStatus::Refuted)
        );
        for changed in [
            source.replace("ApplyError::OutOfRange", "ApplyError::Other"),
            source.replace("x <= limit", "x < limit"),
            source.replace("total = x;", "total = limit;"),
            source.replace("return -1;", "return 0;"),
        ] {
            let (_, bytes) = compiled(&changed, options.clone());
            let bad = compare_guarded(&spec, &bytes, false);
            assert!(
                bad.iter().any(|o| matches!(
                    o.status,
                    ObligationStatus::Refuted | ObligationStatus::Unknown
                )),
                "{changed}"
            );
        }
        // On one arm an arithmetic fault can precede both the nominal
        // rejection and a later branch on the sign of change.
        let altered = source
            .replace("require(x <= limit", "require(x + (0 / change) <= limit")
            .replace(
                "fn checked(int _ x, int limit)",
                "fn checked(int _ x, int limit, int change)",
            )
            .replace(
                "checked(x, limit: limit)",
                "checked(x, limit: limit, change: change)",
            );
        let (other, bytes) = compiled(&altered, options.clone());
        for (program, code, title) in [
            (
                &spec,
                &bytes,
                "the bytecode returns wherever the source returns",
            ),
            (
                &other,
                &artifact,
                "the bytecode returns only where the source returns",
            ),
        ] {
            let bad = compare_guarded(program, code, false);
            assert!(
                bad.iter().any(|o| o.title.contains(title)
                    && matches!(
                        o.status,
                        ObligationStatus::Refuted | ObligationStatus::Unknown
                    )),
                "{title}"
            );
        }
    }
}

#[test]
fn private_returns_preserve_numeric_results_guarded_faults_and_both_index_writes() {
    // Eleven separate calls have 2^11 return paths. The update helper
    // has early exits, a nested call and two correlated map updates.
    let args = (0..11)
        .map(|i| format!("int v{i}"))
        .collect::<Vec<_>>()
        .join(", ");
    let values = (0..11)
        .map(|i| format!("cap(v{i}, bound: limit)"))
        .collect::<Vec<_>>()
        .join(", ");
    let types = ["int"; 11].join(", ");
    let source = format!(
        r#"
seiyaku Index {{
    permission Operator;
    state StateMap<int, int> by_slot;
    state StateMap<int, int> by_id;
    fn cap(int _ x, int bound) -> int {{
        if x <= bound {{ return x; }}
        return bound;
    }}
    fn update(int _ slot, int id, int bound) {{
        if slot < 0 {{
            by_id[id] = -1;
            return;
        }}
        let next = cap(slot, bound: bound) + 1;
        if slot != bound {{
            by_slot[slot] = id;
            by_id[id] = slot;
        }}
        by_slot[next] = 0;
    }}
    kotoage fn apply({args}, int limit) authorize(Operator) -> ({types}) {{
        update(v0, id: v1, bound: limit);
        return ({values});
    }}
}}"#
    );
    for options in engines() {
        let (spec, artifact) = compiled(&source, options.clone());
        let good = compare_with(&spec, &artifact);
        assert_eq!(good.validated, 1, "{}", explain(&good));
        run_with_compiler_stack(|| {
            let image = Image::load(&artifact).expect("admitted");
            let TypedItem::Function(entry) = spec
                .items
                .iter()
                .find(|TypedItem::Function(f)| f.name == "apply")
                .expect("declared");
            let mut machine = Machine::new(&spec, effectful_functions(&spec));
            machine.execute_exactly();
            let (initial, run) = prepare(&mut machine, &image, entry)
                .unwrap_or_else(|error| panic!("{}", error.0))
                .expect("declared");
            assert!(
                machine.join_exits,
                "the fixture must exercise private returns"
            );
            assert!(
                Sides::new(entry, &initial, &run)
                    .possible(&mut machine)
                    .unwrap_or_else(|error| panic!("{}", error.0))
            );
        })
        .expect("a worker is available");
        // An extra fault on just one arm. The value is unchanged
        // wherever the division succeeds. Compare in both directions.
        let changed = source.replace("by_id[id] = -1", "by_id[id] = -1 + (0 / id)");
        let (faulty, altered) = compiled(&changed, options.clone());
        for (result, title) in [
            (
                compare_with(&spec, &altered),
                "the bytecode returns wherever the source returns",
            ),
            (
                compare_with(&faulty, &artifact),
                "the bytecode returns only where the source returns",
            ),
        ] {
            assert!(
                result
                    .units
                    .iter()
                    .flat_map(|unit| &unit.obligations)
                    .any(|item| item.title.contains(title)
                        && matches!(
                            item.status,
                            ObligationStatus::Refuted | ObligationStatus::Unknown
                        )),
                "{title}: {}",
                explain(&result)
            );
        }
        for changed in [
            source.replace("return x;", "return bound;"),
            source.replace("return bound;", "return x;"),
            source.replace("by_id[id] = -1", "by_id[id] = 0"),
            source.replace("by_slot[slot]", "by_slot[id]"),
            source.replace("by_id[id] = slot", "by_id[id] = bound"),
            source.replace("bound: bound) + 1", "bound: bound) + 2"),
        ] {
            let (_, altered) = compiled(&changed, options.clone());
            let bad = compare_with(&spec, &altered);
            assert!(
                matches!(
                    worst(&bad, None),
                    ObligationStatus::Refuted | ObligationStatus::Unknown
                ),
                "{changed}: {}",
                explain(&bad),
            );
        }
    }
    let artifact = Mutable::new(&source);
    let writes = artifact.calls(syscalls::SYSCALL_STATE_SET);
    assert_eq!(writes.len(), 4);
    for at in writes {
        let result = artifact.with(at, call(syscalls::SYSCALL_ABORT));
        assert!(
            result
                .units
                .iter()
                .flat_map(|unit| &unit.obligations)
                .any(|item| {
                    item.title
                        .contains("the bytecode returns wherever the source returns")
                        && matches!(
                            item.status,
                            ObligationStatus::Refuted | ObligationStatus::Unknown
                        )
                }),
            "aborting private write {at}: {}",
            explain(&result)
        );
    }
}

#[test]
fn joined_removals_preserve_keys_values_and_subsequent_pages() {
    // A delete is conditional on membership. Independent removals exceed
    // the path budget. The page after them observes the scan position,
    // while the return and durable checks observe old and new contents.
    let maps = (0..11)
        .map(|i| format!("state StateMap<int, int> M{i};"))
        .collect::<Vec<_>>()
        .join("\n");
    let drops = (1..11)
        .map(|i| format!("let _ = M{i}.remove(k);"))
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        r#"
seiyaku Shrink {{
    permission Operator;
    {maps}
    kotoage fn shrink(int k) authorize(Operator) -> (int, int, Option<StateCursor<int>>) {{
        let old = M0.remove(k).unwrap_or(7);
        {drops}
        let page = M0.page(after: Option::none, limit: 1);
        return (old, page.items.len(), page.next);
    }}
}}"#
    );
    let (spec, artifact) = compiled(&source, CompilerOptions::default());
    let good = compare_with(&spec, &artifact);
    assert_eq!(good.validated, 1, "{}", explain(&good));
    for other in [
        source.replace("M0.remove(k)", "M0.get(k)"),
        source.replace("M4.remove(k)", "M4.remove(k + 1)"),
        source.replace("unwrap_or(7)", "unwrap_or(8)"),
        source.replace("M0.page(", "M1.page("),
    ] {
        let (_, changed) = compiled(&other, CompilerOptions::default());
        let result = compare_with(&spec, &changed);
        assert!(
            matches!(
                worst(&result, None),
                ObligationStatus::Refuted | ObligationStatus::Unknown
            ),
            "{}",
            explain(&result)
        );
    }
}

#[test]
fn map_positions_are_compared_at_return_without_a_scan() {
    let source = r#"
seiyaku Writes {
    permission Operator;
    state StateMap<int, int> values;
    kotoage fn update(int key) authorize(Operator) {
        values[key] = 1;
        values[key] = 2;
    }
}"#;
    // Every version leaves the same membership and value for every key.
    // An overwritten value can vary while the two positions still agree.
    let changed = source.replace("values[key] = 1;", "values[key] = 3;");
    let omitted = source.replace("values[key] = 1;", "");
    for options in engines() {
        let (spec, _) = compiled(source, options.clone());
        let (_, same) = compiled(&changed, options.clone());
        let good = compare_with(&spec, &same);
        assert_eq!(good.validated, 1, "{}", explain(&good));

        // The host's position update is uninterpreted. With just one
        // write the two final position histories cannot be proved equal.
        let (_, shorter) = compiled(&omitted, options);
        let result = compare_with(&spec, &shorter);
        assert_eq!(result.validated, 0, "{}", explain(&result));
        let open = result
            .units
            .iter()
            .flat_map(|unit| &unit.obligations)
            .filter(|item| item.status != ObligationStatus::Proved)
            .collect::<Vec<_>>();
        assert_eq!(open.len(), 1, "{}", explain(&result));
        assert_eq!(open[0].status, ObligationStatus::Unknown);
        assert!(open[0].title.contains("`values`"));
        assert!(
            open[0]
                .detail
                .as_deref()
                .is_some_and(|s| s.contains("map scan positions at return")),
            "{}",
            explain(&result)
        );
    }
}

#[test]
fn absent_removal_preserves_the_map_and_present_removal_is_observable() {
    let source = r#"
seiyaku Dropper {
    permission Operator;
    state StateMap<int, int> Values;
    fn drop(int _ k) -> int {
        if Values.contains(k) {
            let _ = Values.remove(k);
            return 1;
        }
        let _ = Values.remove(k);
        return 0;
    }
    kotoage fn apply(int k) authorize(Operator) -> int { return drop(k); }
}"#;
    let (spec, artifact) = compiled(source, CompilerOptions::default());
    let good = compare_with(&spec, &artifact);
    assert_eq!(good.validated, 1, "{}", explain(&good));
    for other in [
        source.replacen("let _ = Values.remove(k);", "", 1),
        source.replace("return 0;", "Values[k] = 1; return 0;"),
    ] {
        let (_, bad) = compiled(&other, CompilerOptions::default());
        let result = compare_with(&spec, &bad);
        assert!(
            matches!(
                worst(&result, None),
                ObligationStatus::Refuted | ObligationStatus::Unknown
            ),
            "{}",
            explain(&result)
        );
    }
}

#[test]
fn numeric_spills_select_the_matching_read_or_default() {
    // Keep all results live. The two arms spill early reads at distinct
    // instructions, then reload them after the remaining StateMap lookups.
    let calls = (0..24)
        .map(|k| format!("V.get(key: {k}).unwrap_or(default: 0)"))
        .collect::<Vec<_>>()
        .join(", ");
    let types = ["quantity"; 24].join(", ");
    let source = format!(
        r#"
seiyaku Spill {{
    state StateMap<int, quantity> V;
    view fn read() authorize(anyone) -> ({types}) {{
        return ({calls});
    }}
}}"#
    );
    let (spec, artifact) = compiled(&source, CompilerOptions::default());
    let image = Image::load(&artifact).expect("admitted");
    assert!(
        image
            .code
            .iter()
            .filter(|op| matches!(op, Op::Store { base: 31, .. }))
            .count()
            >= 22
    );
    let good = compare_with(&spec, &artifact);
    assert_eq!(good.validated, 1, "{}", explain(&good));
    for changed in [
        source.replacen("default: 0", "default: 1", 1),
        source.replace("key: 0)", "key: 1)"),
    ] {
        let (_, other) = compiled(&changed, CompilerOptions::default());
        let result = compare_with(&spec, &other);
        assert!(
            matches!(
                worst(&result, None),
                ObligationStatus::Refuted | ObligationStatus::Unknown
            ),
            "{}",
            explain(&result)
        );
    }
}

#[test]
fn a_private_read_joins_before_writing_its_result() {
    // Each helper invocation stores either the retrieved or the default
    // scalar in its caller's result table. Splitting all eleven calls
    // independently would exceed the path budget.
    let calls = (0..11)
        .map(|k| format!("fetch({k})"))
        .collect::<Vec<_>>()
        .join(", ");
    let types = ["int"; 11].join(", ");
    let source = format!(
        r#"
seiyaku Returned {{
    state StateMap<int, int> Values;
    fn fetch(int _ index) -> int {{
        return Values.get(key: index).unwrap_or(default: 0);
    }}
    view fn read() authorize(anyone) -> ({types}) {{
        return ({calls});
    }}
}}"#
    );
    let (spec, artifact) = compiled(&source, CompilerOptions::default());
    let image = Image::load(&artifact).expect("admitted");
    assert!(
        image
            .code
            .iter()
            .filter(|op| matches!(op, Op::Jump { link: 1, .. }))
            .count()
            >= 11
    );
    let good = compare_with(&spec, &artifact);
    assert_eq!(good.validated, 1, "{}", explain(&good));
    for changed in [
        source.replace("default: 0", "default: 1"),
        source.replace("fetch(10)", "fetch(0)"),
    ] {
        let (_, other) = compiled(&changed, CompilerOptions::default());
        let result = compare_with(&spec, &other);
        assert!(
            matches!(
                worst(&result, None),
                ObligationStatus::Refuted | ObligationStatus::Unknown
            ),
            "{}",
            explain(&result)
        );
    }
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
fn joined_transfers_retry_from_a_fresh_exact_entry() {
    // Nine independent private exits exceed the ordinary 256 outcomes.
    // Joining the last helper alone leaves 256 paths, each with 16 checks,
    // plus scope lookups. Only joining the transfers makes that retry fit.
    let flags = (0..8)
        .map(|i| format!("bool flag{i}"))
        .collect::<Vec<_>>()
        .join(", ");
    let calls = (0..8)
        .map(|i| format!("send_if(flag{i}, a, b, asset, amount);"))
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        r#"
seiyaku Batch {{
    permission Operator;
    error enum BatchError {{ Denied = 1 }}
    fn send_if(bool _ enabled, AccountId _ a, AccountId _ b, AssetDefinitionId _ asset, quantity _ amount) {{
        if !enabled {{ return; }}
        ledger::asset::transfer(source: a, destination: b, asset_definition: asset, amount: amount);
    }}
    fn check_if(bool _ enabled, bool _ approved) {{
        if !enabled {{ return; }}
        require(approved, BatchError::Denied);
    }}
    kotoage fn pay({flags}, bool extra, bool approved, AccountId a, AccountId b,
                   AssetDefinitionId asset, quantity amount) authorize(Operator) {{
        {calls}
        check_if(extra, approved);
        for i in range(16) {{ require(approved, BatchError::Denied); }}
    }}
}}"#
    );
    let (spec, _) = compiled(&source, CompilerOptions::default());
    run_with_compiler_stack(|| {
        let mut machine = Machine::new(&spec, effectful_functions(&spec));
        machine.execute_exactly();
        let entry = machine.function("pay").expect("entry");
        let initial = machine.exact_entry(entry).expect("automatic effect retry");
        assert!(machine.source_retry && machine.join_exits && machine.join_effects);
        assert!(machine.join_deletes && !machine.join_breaks && !machine.guarded_returns);
        assert!(machine.checks.is_empty());
        let mut fresh = Machine::new(&spec, effectful_functions(&spec));
        fresh.execute_exactly();
        assert_eq!(initial, fresh.entry_state(entry).expect("fresh entry"));
        let outcomes = machine.run_exactly(entry, initial.clone()).expect("replay");
        assert_eq!(outcomes.len(), 1);
        assert_ne!(
            outcomes[0].0.durable.ledger.queued,
            initial.durable.ledger.queued
        );
        assert!(!outcomes[0].0.commit.is_empty());
    })
    .expect("compiler stack");
}

// Compare with an independent two-path source run. The bytecode comparison
// observes the queue on return, but we also need the right balances and
// commit facts for later execution. In particular a skipped transfer must
// neither check the scope nor require a positive amount.
fn check_transfer_arms(machine: &mut Machine<'_>, initial: &super::State, run: &super::Run) {
    use crate::verify::exec::Failure;
    use kotodama_verify::{Verdict, kernel::Obligation, prove};

    let entry = machine.function("pay").expect("entry");
    let enabled = initial.locals["enabled"].boolean().expect("flag");
    let disabled = machine.arena.not(enabled);
    machine.join_effects = false;
    machine.checks.clear();
    let arms = machine
        .run_exactly(entry, initial.clone())
        .expect("separate source paths");
    assert_eq!(arms.len(), 2);
    let arm = |guard| {
        arms.iter()
            .find(|(s, _)| s.path.contains(&guard))
            .map(|(s, _)| s)
            .expect("a path for each guard")
    };
    let paid = arm(enabled);
    let skipped = arm(disabled);
    assert_eq!(skipped.durable.ledger, initial.durable.ledger);
    assert_eq!(skipped.commit, initial.commit);
    assert_ne!(paid.durable.ledger.queued, skipped.durable.ledger.queued);
    assert_ne!(paid.durable.ledger.balance, skipped.durable.ledger.balance);
    assert_ne!(paid.commit, skipped.commit);

    machine.join_effects = true;
    machine.checks.clear();
    let joined = machine
        .run_exactly(entry, initial.clone())
        .expect("joined source");
    assert_eq!(joined.len(), 1, "source failed to join the private exits");
    let returns = run
        .ends
        .iter()
        .filter_map(|end| match &end.what {
            End::Return { state, .. } => Some(state.as_ref()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(returns.len(), 1, "bytecode failed to join the transfer");
    assert!(
        run.ends
            .iter()
            .any(|end| matches!(end.what, End::Reject { .. }))
    );

    // Keep the original execution prefix on each possible scope failure.
    for checks in [
        machine.checks.iter().collect::<Vec<_>>(),
        run.checks.iter().map(|c| &c.what).collect(),
    ] {
        let scope = checks
            .iter()
            .filter(
                |c| matches!(&c.failure, Failure::Fault(title) if title.contains("transfer scope")),
            )
            .collect::<Vec<_>>();
        assert_eq!(scope.len(), 1);
        assert_eq!(
            decided(&machine.arena, &scope[0].prefix, enabled),
            Some(true)
        );
    }

    let arena = &mut machine.arena;
    let on = &paid.durable.ledger;
    let off = &skipped.durable.ledger;
    let queue = arena.ite(enabled, on.queued.clone(), off.queued.clone());
    let balances = [
        arena.map_ite(enabled, on.balance, off.balance),
        arena.map_ite(disabled, off.balance, on.balance),
    ];
    for state in [&joined[0].0, returns[0]] {
        let ledger = &state.durable.ledger;
        assert_eq!(ledger.queued, queue);
        assert!(balances.contains(&ledger.balance));
        assert_eq!(ledger.supply, off.supply);
        assert_eq!(ledger.nft_owner, off.nft_owner);
        for (guard, expected) in [(enabled, paid), (disabled, skipped)] {
            // Each arm must still have a model after the join. An impossible
            // path would vacuously pass the ordinary comparison on that arm.
            let mut assumptions = vec![guard];
            assumptions.extend_from_slice(&state.path);
            assumptions.extend_from_slice(&state.commit);
            let impossible = Obligation {
                assumptions,
                goal: arena.falsity(),
            };
            assert!(
                matches!(
                    prove(arena, &impossible, super::compare::LIMITS),
                    Verdict::Refuted(_)
                ),
                "no witness for {guard:?}"
            );
            for (actual, wanted) in [
                (&state.path, &expected.path),
                (&state.commit, &expected.commit),
            ] {
                let lhs = arena.and(actual.clone());
                let rhs = arena.and(wanted.clone());
                let claim = Obligation {
                    assumptions: vec![guard],
                    goal: arena.iff(lhs, rhs),
                };
                assert!(
                    matches!(
                        prove(arena, &claim, super::compare::LIMITS),
                        Verdict::Proved(_)
                    ),
                    "facts on {guard:?}: {actual:?} vs {wanted:?}"
                );
            }
        }
    }
    machine.checks.clear();
}

#[test]
fn joined_transfers_preserve_the_selected_queue_and_scope_failure_order() {
    let transfer = "ledger::asset::transfer(source: a, destination: b, asset_definition: asset, amount: amount);";
    let send = "let paid = send_if(enabled, a, b, asset, amount);";
    let check = "require(approved, PaymentError::Denied);";
    let source = format!(
        r#"
seiyaku Payment {{
    permission Operator;
    error enum PaymentError {{ Denied = 1, Same = 2 }}
    error enum OtherError {{ Same = 2 }}
    fn send_if(bool _ enabled, AccountId _ a, AccountId _ b, AssetDefinitionId _ asset, quantity _ amount) -> int {{
        if enabled {{
            {transfer}
            return 1;
        }}
        return 0;
    }}
    kotoage fn pay(bool enabled, bool approved, AccountId a, AccountId b, AssetDefinitionId asset,
                   quantity amount, quantity alternative) authorize(Operator) -> int {{
        require(a != b, PaymentError::Same);
        {send} {check}
        return paid;
    }}
}}"#
    );
    for options in engines() {
        let (spec, artifact) = compiled(&source, options.clone());
        let compare = |bytes: &[u8], inspect: bool| {
            run_with_compiler_stack(|| {
                let image = Image::load(bytes).expect("admitted");
                let mut machine = Machine::new(&spec, effectful_functions(&spec));
                let entry = machine.function("pay").expect("entry");
                machine.execute_exactly();
                // Force the effect retry without manufacturing thousands of checks.
                assert!(!machine.join_effects);
                machine.source_retry = true;
                machine.join_exits = true;
                machine.join_effects = true;
                machine.join_deletes = true;
                let (initial, run) = prepare(&mut machine, &image, entry)
                    .unwrap_or_else(|reason| panic!("{}", reason.0))
                    .expect("matching interface");
                assert!(machine.join_effects && !machine.guarded_returns && !machine.join_breaks);
                if inspect {
                    check_transfer_arms(&mut machine, &initial, &run);
                }
                let mut sides = Sides::new(entry, &initial, &run);
                assert!(sides.possible(&mut machine).expect("replay"));
                sides
                    .reports(&mut machine, &VerificationOptions::default())
                    .expect("comparison")
            })
            .expect("compiler stack")
        };
        let good = compare(&artifact, true);
        assert!(
            good.iter()
                .any(|r| r.title.contains("queued ledger effects"))
        );
        for report in &good {
            assert_eq!(
                report.status,
                ObligationStatus::Proved,
                "{} {:?}",
                report.title,
                report.detail
            );
        }
        // Reaching a transfer depends on scope lookup. A modified artifact
        // must leave the corresponding comparison open or refuted.
        let effects = "queued ledger effects";
        let rejection = "rejects with the error";
        for (changed, title) in [
            (source.replace("destination: b", "destination: a"), effects),
            (
                source.replace(send, &send.replace("amount", "alternative")),
                effects,
            ),
            (source.replace(transfer, ""), effects),
            (source.replace("if enabled", "if !enabled"), effects),
            (
                source.replace(&format!("{send} {check}"), &format!("{check} {send}")),
                rejection,
            ),
        ] {
            let (_, bytes) = compiled(&changed, options.clone());
            let reports = compare(&bytes, false);
            assert!(
                reports.iter().any(|r| r.title.contains(title)
                    && matches!(
                        r.status,
                        ObligationStatus::Refuted | ObligationStatus::Unknown
                    )),
                "{changed}: {reports:?}"
            );
        }
        // The first check precedes any scope lookup. A different nominal
        // error with the same numeric code must yield a concrete refutation.
        let (_, wrong) = compiled(
            &source.replace("PaymentError::Same", "OtherError::Same"),
            options.clone(),
        );
        assert!(
            compare(&wrong, false)
                .iter()
                .any(|r| r.title.contains(rejection) && r.status == ObligationStatus::Refuted)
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

/// Force the last retry on a small fixture so that both targets and
/// differing artifacts can be compared without exhausting earlier budgets.
fn segmented(spec: &TypedProgram, bytes: &[u8]) -> (usize, usize, Vec<ObligationReport>) {
    run_with_compiler_stack(|| {
        let image = Image::load(bytes).expect("admitted");
        let TypedItem::Function(entry) = spec
            .items
            .iter()
            .find(|TypedItem::Function(f)| f.name == "apply")
            .expect("declared");
        let mut machine = Machine::new(spec, effectful_functions(spec));
        machine.execute_exactly();
        machine.join_exits = true;
        machine.source_retry = true;
        machine.guarded_returns = true;
        let (initial, run) = prepare(&mut machine, &image, entry)
            .unwrap_or_else(|error| panic!("{}", error.0))
            .expect("matching interface");
        let returns = run
            .ends
            .iter()
            .filter(|e| matches!(e.what, End::Return { .. }))
            .count();
        let rejects = run
            .ends
            .iter()
            .filter(|e| matches!(e.what, End::Reject { .. }))
            .count();
        let options = VerificationOptions {
            emit_lean: true,
            ..VerificationOptions::default()
        };
        let reports = Sides::new(entry, &initial, &run)
            .aspects(&mut machine)
            .unwrap_or_else(|error| panic!("{}", error.0))
            .into_iter()
            .enumerate()
            .map(|(i, a)| discharge(&mut machine, entry, a, &format!("meeting_{i}"), &options))
            .collect();
        (returns, rejects, reports)
    })
    .expect("compiler stack")
}

#[test]
fn repeated_updates_keep_membership_rejections_and_both_arms() {
    let source = r#"
seiyaku RepeatedUpdate {
    permission Operator;
    error enum UpdateError { Missing = 1, Range = 2, Other = 3 }
    state StateMap<int, int> slots;
    state StateMap<int, int> owners;
    state int total;
    hajimari() { total = 0; }
    fn active(int _ x, int limit) -> bool {
        if x == 0 { return false; }
        if x > limit { return false; }
        return true;
    }
    fn record(int _ x) {
        require(x >= 1 && x <= total, UpdateError::Range);
        total = total - 1;
    }
    kotoage fn apply(int budget, int limit) authorize(Operator) -> int {
        var n = 0;
        var i = 1;
        for _step in range(3) {
            if n < budget {
                let x = slots.get(i).unwrap_or(0);
                require(owners.contains(x), UpdateError::Missing);
                if active(x, limit: limit) {
                    record(x);
                } else {
                    i = i + 1;
                }
                n = n + 1;
            }
        }
        return i;
    }
}"#;
    for options in engines() {
        let (spec, artifact) = compiled(source, options.clone());
        let (returns, rejects, reports) = segmented(&spec, &artifact);
        // The baseline emits the local diamond. C10 can lay out its
        // branches differently and explore them separately.
        assert!(returns > 0, "no successful execution");
        if options.engine == IvmEngine::Baseline {
            assert!(returns < 8, "expected local joins, got {returns} returns");
        }
        assert!(rejects >= 6, "missing failure paths: {rejects}");
        for report in &reports {
            assert_eq!(
                report.status,
                ObligationStatus::Proved,
                "{} {:?}",
                report.title,
                report.detail
            );
        }
        assert!(
            reports
                .iter()
                .any(|r| r.lean.as_deref().is_some_and(|s| s.contains("p1 onwards")))
        );
        for changed in [
            source.replace("UpdateError::Missing", "UpdateError::Other"),
            source.replace("UpdateError::Range", "UpdateError::Other"),
            source.replace("total = total - 1", "total = total + 1"),
            source.replace("i = i + 1", "i = i + 2"),
            source.replace("x > limit", "x >= limit"),
        ] {
            let (_, altered) = compiled(&changed, options.clone());
            let (_, _, reports) = segmented(&spec, &altered);
            assert!(
                reports.iter().any(|r| r.status != ObligationStatus::Proved),
                "comparison accepted a changed artifact: {changed}"
            );
        }
    }
}

#[test]
fn conditional_removals_preserve_the_error_and_following_reads() {
    // As in a bounded lifecycle tick, a private helper removes an index
    // entry and requires its old value. A later read sees the deletion
    // precisely when the helper ran and the key was present.
    let source = r#"
seiyaku Release {
    permission Operator;
    error enum SlotError { Missing = 1 }
    error enum OtherError { Missing = 1 }
    state StateMap<int, int> slots;
    state int latest;
    hajimari() { latest = 0; }
    fn release(int _ key) {
        latest = slots.remove(key).expect(SlotError::Missing);
    }
    kotoage fn apply(int budget) authorize(Operator) -> (bool, bool, int) {
        var skipped = 0;
        for i in range(2) {
            if i < budget {
                release(i);
            } else {
                skipped = skipped + 1;
            }
        }
        return (slots.contains(0), slots.contains(1), skipped);
    }
}"#;
    for options in engines() {
        let (spec, artifact) = compiled(source, options.clone());
        let compare = |bytes: &[u8], expected: &str| {
            run_with_compiler_stack(|| {
                let image = Image::load(bytes).expect("admitted");
                let TypedItem::Function(entry) = spec
                    .items
                    .iter()
                    .find(|TypedItem::Function(f)| f.name == "apply")
                    .expect("declared");
                let mut machine = Machine::new(&spec, effectful_functions(&spec));
                machine.execute_exactly();
                // Force the ordinary-entry deletion retry on a small loop.
                machine.guarded_returns = true;
                machine.join_deletes = true;
                let (initial, run) = prepare(&mut machine, &image, entry)
                    .expect("supported")
                    .expect("matching interface");
                assert!(!machine.source_retry && machine.join_deletes);
                let mut rejects = 0;
                for end in &run.ends {
                    if let End::Reject { identity, code, .. } = &end.what {
                        assert_eq!(identity, &format!("{}::{expected}", spec.unit.name));
                        assert_eq!(code, &super::Poly::int(1));
                        rejects += 1;
                    }
                }
                assert!(rejects >= 2, "lost a missing-key rejection");
                let mut sides = Sides::new(entry, &initial, &run);
                assert!(sides.possible(&mut machine).expect("replay"));
                sides
                    .reports(&mut machine, &VerificationOptions::default())
                    .expect("comparison")
            })
            .expect("compiler stack")
        };
        for report in compare(&artifact, "SlotError") {
            assert_eq!(
                report.status,
                ObligationStatus::Proved,
                "{} {:?}",
                report.title,
                report.detail
            );
        }
        // Same numeric code, different nominal type.
        let (_, wrong_error) = compiled(
            &source.replace("SlotError::Missing", "OtherError::Missing"),
            options.clone(),
        );
        assert!(compare(&wrong_error, "OtherError").iter().any(|r| {
            r.title.contains("rejects with the error") && r.status == ObligationStatus::Refuted
        }));
        for changed in ["slots.get(key)", "slots.remove(key + 1)"] {
            let (_, altered) = compiled(
                &source.replace("slots.remove(key)", changed),
                options.clone(),
            );
            let reports = compare(&altered, "SlotError");
            assert!(
                reports
                    .iter()
                    .any(|r| r.status == ObligationStatus::Refuted),
                "accepted or inconclusive for {changed}: {reports:?}"
            );
        }
    }
}
