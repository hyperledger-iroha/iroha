//! Verification of complete sources: what is proved, refuted and refused.

use super::{ObligationKind, ObligationStatus, VerificationOptions, VerificationReport};

mod decimal_domains;
mod ledger;
mod lists;
mod pages;
mod progress;
mod upgrade;
use crate::{
    compiler::CompilerOptions,
    session::{CompileRequest, CompilerSession},
};

#[test]
fn post_state_bounds_can_be_skipped_only_for_checked_proofs() {
    use kotodama_verify::{
        Verdict,
        kernel::{self, Obligation},
        prove,
        search::Limits,
        term::Arena,
    };

    let mut arena = Arena::new();
    let goal = arena.bool_var("goal");
    let bounds: std::collections::BTreeSet<_> = (0..16)
        .map(|i| arena.bool_var(&format!("bound.{i}")))
        .collect();
    let limits = Limits {
        depth: 4,
        ..Limits::default()
    };
    let long = Obligation {
        assumptions: bounds.iter().copied().chain([goal]).collect(),
        goal,
    };
    assert!(matches!(
        prove(&mut arena, &long, limits),
        Verdict::Unknown(_)
    ));
    let Verdict::Proved(proof) = super::prove_source(&mut arena, &long, &bounds, limits) else {
        panic!("expected a short proof of the final hypothesis");
    };
    assert!(kernel::check(&mut arena, &long, &proof).is_ok());
    let bound = *bounds.first().unwrap();
    let needed = Obligation {
        assumptions: vec![goal, bound],
        goal: bound,
    };
    let Verdict::Proved(proof) = super::prove_source(&mut arena, &needed, &bounds, limits) else {
        panic!("a counterexample missing a needed premise must be discarded");
    };
    assert!(kernel::check(&mut arena, &needed, &proof).is_ok());
    let false_claim = Obligation {
        assumptions: vec![bound, goal],
        goal: arena.not(bound),
    };
    assert!(matches!(
        super::prove_source(&mut arena, &false_claim, &bounds, limits),
        Verdict::Refuted(_)
    ));
}

#[test]
fn certificate_replay_keeps_all_required_premises() {
    use kotodama_verify::{
        Verdict,
        kernel::{self, Obligation},
        prove,
        term::Arena,
    };
    let mut arena = Arena::new();
    let p = arena.bool_var("needed");
    let q = arena.bool_var("irrelevant");
    let original = Obligation {
        assumptions: vec![p, q],
        goal: p,
    };
    let Verdict::Proved(proof) = prove(&mut arena, &original, Default::default()) else {
        panic!("identity");
    };
    let mut reduced = super::replay_obligation(&mut arena, original, &proof);
    assert_eq!(reduced.assumptions, vec![p]);
    assert_eq!(reduced.goal, p);
    assert!(kernel::check(&mut arena, &reduced, &proof).is_ok());
    reduced.assumptions.clear();
    assert!(kernel::check(&mut arena, &reduced, &proof).is_err());
}

fn session() -> CompilerSession {
    CompilerSession::new(CompilerOptions::default())
}

fn verify(source: &str) -> VerificationReport {
    session()
        .verify(
            CompileRequest {
                source,
                source_name: Some("test.ko"),
            },
            &VerificationOptions::default(),
        )
        .unwrap_or_else(|diagnostics| panic!("{}", diagnostics.render_human()))
}

fn describe(report: &VerificationReport) -> String {
    report
        .obligations()
        .map(|(unit, item)| {
            format!(
                "{} {} {:?} {} {:?} {:?}\n",
                unit.name,
                item.kind.map_or("unsupported", ObligationKind::name),
                item.status,
                item.title,
                item.counterexample,
                item.detail
            )
        })
        .collect()
}

#[test]
fn auction_keeps_counterexamples_distinct_from_incomplete_proofs() {
    let mut options = VerificationOptions::default();
    // Bound the nonlinear search. The accounting counterexamples must still replay.
    options.limits.steps = 400;
    let report = session()
        .verify(
            CompileRequest {
                source: include_str!("../../../../mochi/fixtures/proofs/auction.ko"),
                source_name: Some("auction.ko"),
            },
            &options,
        )
        .unwrap_or_else(|diagnostics| panic!("{}", diagnostics.render_human()));
    assert!(!report.is_proved());
    for (name, status) in [
        ("bid", ObligationStatus::Refuted),
        ("close", ObligationStatus::Refuted),
        ("extend", ObligationStatus::Proved),
        ("weight", ObligationStatus::Unknown),
        ("countdown", ObligationStatus::Unsupported),
    ] {
        assert!(
            report
                .obligations()
                .any(|(unit, item)| unit.name == name && item.status == status),
            "{name} {status:?}\n{}",
            describe(&report)
        );
    }
}

#[track_caller]
fn proved(source: &str) -> VerificationReport {
    let report = verify(source);
    assert!(report.is_proved(), "{}", describe(&report));
    assert!(report.count(ObligationStatus::Proved) > 0);
    report
}

#[test]
fn registration_frames_principal_and_commits_only_its_own_global_policy() {
    let source = r#"seiyaku Launch {
        permission Admin;
        kotoage fn create(AssetDefinitionId a, AssetDefinitionId b, DomainId home,
                          AccountId owner, quantity amount) authorize(Admin)
            ensures(forall(AssetDefinitionId coin:
                ledger::asset::total_supply(asset_definition: coin) ==
                    old(ledger::asset::total_supply(asset_definition: coin)) +
                    (coin == a ? amount : 0)))
            ensures(forall(AccountId who, AssetDefinitionId coin:
                ledger::asset::balance(account: who, asset_definition: coin) ==
                    old(ledger::asset::balance(account: who, asset_definition: coin)) +
                    (who == owner && coin == a ? amount : 0)))
        {
            ledger::asset::register(asset_definition: a, name: "SALE",
                spec: NumericSpec::fractional(28), mintable: Mintable::Once, owning_domain: home);
            prove(forall(AssetDefinitionId coin:
                ledger::asset::total_supply(asset_definition: coin) ==
                    old(ledger::asset::total_supply(asset_definition: coin))));
            ledger::asset::mint(account: owner, asset_definition: a, amount: amount);
        }
    }"#;
    proved(source);
    // The same mint can target a restricted partition when it is not
    // the definition just registered. Registration may also fail later.
    for changed in [
        source.replace(
            "register(asset_definition: a",
            "register(asset_definition: b",
        ),
        source
            .replace(
                "ledger::asset::register(",
                "if a == b { ledger::asset::register(",
            )
            .replace("owning_domain: home);", "owning_domain: home); }"),
        source.replace("who == owner && coin == a", "who == owner && coin == b"),
        // Unregistration can retire an existing incarnation. A subsequent
        // registration must not restore the old balance projection.
        source.replace(
            "ledger::asset::register(",
            "ledger::asset::unregister(asset_definition: a);
             ledger::asset::register(",
        ),
        // A returned error rolls back registration and mint together.
        source
            .replace(
                "permission Admin;",
                "permission Admin; error enum E { Stop = 1 }",
            )
            .replace("authorize(Admin)", "authorize(Admin) -> Result<int, E>")
            .replace(
                "amount: amount);",
                "amount: amount); return Result::err(E::Stop);",
            ),
    ] {
        let report = verify(&changed);
        assert!(
            report.obligations().any(|(_, item)| {
                item.kind == Some(ObligationKind::Ensures)
                    && item.title.contains("balance")
                    && item.status != ObligationStatus::Proved
            }),
            "{}",
            describe(&report)
        );
    }
    let zero = source.replace(
        "ensures(forall(AccountId",
        "ensures(old(ledger::asset::total_supply(asset_definition: a)) == 0)
         ensures(forall(AccountId",
    );
    let report = verify(&zero);
    assert!(
        report.obligations().any(|(_, item)| {
            item.kind == Some(ObligationKind::Ensures)
                && item.title.ends_with("== 0")
                && item.status != ObligationStatus::Proved
        }),
        "{}",
        describe(&report)
    );
    let premature = source.replace(
        "amount: amount);",
        "amount: amount);
         prove(ledger::asset::balance(account: owner, asset_definition: a) ==
             old(ledger::asset::balance(account: owner, asset_definition: a)) + amount);",
    );
    let report = verify(&premature);
    assert!(
        report.obligations().any(|(_, item)| {
            item.kind == Some(ObligationKind::Prove)
                && item.title.contains("balance")
                && item.status != ObligationStatus::Proved
        }),
        "{}",
        describe(&report)
    );
}

#[track_caller]
fn fails(source: &str, status: ObligationStatus, kind: Option<ObligationKind>, title: &str) {
    let report = verify(source);
    assert!(
        report.obligations().any(|(_, item)| item.status == status
            && item.kind == kind
            && item.title.contains(title)),
        "{}",
        describe(&report)
    );
}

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

#[test]
fn the_documented_example_is_proved() {
    let report = proved(SAVINGS);
    let kinds: Vec<_> = report
        .obligations()
        .filter_map(|(_, item)| item.kind)
        .collect();
    assert!(kinds.contains(&ObligationKind::Ensures));
    assert!(kinds.contains(&ObligationKind::Invariant));
    for (_, item) in report.obligations() {
        assert!(item.certificate.as_ref().is_some_and(|c| c.nodes > 0));
    }
}

#[test]
fn a_stale_destination_read_is_refuted_with_a_counterexample() {
    let source = SAVINGS.replace(
        "        balances[source] = balances.get(source).unwrap_or(0) - amount;\n        balances[destination] = balances.get(destination).unwrap_or(0) + amount;",
        "        let received = balances.get(destination).unwrap_or(0) + amount;\n        balances[source] = balances.get(source).unwrap_or(0) - amount;\n        balances[destination] = received;",
    );
    let report = verify(&source);
    let failure = report
        .obligations()
        .find(|(_, item)| item.status == ObligationStatus::Refuted)
        .unwrap_or_else(|| panic!("{}", describe(&report)));
    assert_eq!(failure.0.name, "move_between");
    assert_eq!(failure.1.kind, Some(ObligationKind::Invariant));
    let values = &failure.1.counterexample;
    let value = |wanted: &str| {
        values
            .iter()
            .find(|(name, _)| name == wanted)
            .map(|(_, value)| value.clone())
    };
    // The bug needs both accounts to be the same.
    assert_eq!(value("source"), value("destination"), "{values:?}");
}

#[test]
fn a_forgotten_total_breaks_the_invariant() {
    let source = SAVINGS.replace("        total = total + amount;\n", "");
    fails(
        &source,
        ObligationStatus::Refuted,
        Some(ObligationKind::Invariant),
        "backed",
    );
}

#[test]
fn building_an_unproved_specification_fails() {
    let request = |source| CompileRequest {
        source,
        source_name: Some("savings.ko"),
    };
    session()
        .build(request(SAVINGS))
        .unwrap_or_else(|diagnostics| panic!("{}", diagnostics.render_human()));
    let broken = SAVINGS.replace("        total = total + amount;\n", "");
    let error = session()
        .build(request(&broken))
        .expect_err("a refuted specification must not build");
    let rendered = error.render_human();
    assert!(rendered.contains("E_VERIFY_REFUTED"), "{rendered}");
    assert!(rendered.contains("for example when"), "{rendered}");
}

#[test]
fn public_preconditions_are_enforced_and_assumed() {
    let source = r"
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
";
    proved(source);
    let unchecked = source.replace("        requires(by > 0, GateError::TooSmall)\n", "");
    fails(
        &unchecked,
        ObligationStatus::Refuted,
        Some(ObligationKind::Ensures),
        "level > old(level)",
    );
}

#[test]
fn private_functions_are_used_through_their_clauses() {
    let source = r"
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
";
    proved(source);
    let bad_call = source.replace("limit: 100", "limit: 0 - 1");
    fails(
        &bad_call,
        ObligationStatus::Refuted,
        Some(ObligationKind::Precondition),
        "clamp",
    );
    let bad_body = source.replace("value > limit { limit }", "value > limit { limit + 1 }");
    fails(
        &bad_body,
        ObligationStatus::Refuted,
        Some(ObligationKind::Ensures),
        "result",
    );
}

#[test]
fn functions_without_clauses_are_unfolded() {
    proved(
        r"
seiyaku Unfold {
    permission Operator;
    state int total;
    hajimari() { total = 0; }
    fn twice(int _ value) -> int { value + value }
    kotoage fn add(int value) authorize(Operator)
        ensures(total == old(total) + 2 * value)
    {
        total += twice(value);
    }
}
",
    );
}

#[test]
fn options_results_and_rejections() {
    let source = r"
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
";
    proved(source);
}

#[test]
fn universal_map_summaries_compose_at_an_intermediate_state() {
    let source = r"
seiyaku Book {
    permission Operator;
    state StateMap<Name, quantity> units;
    fn add(Name id, quantity amount)
        ensures(forall(Name key: units.get(key).unwrap_or(0) ==
            old(units.get(key).unwrap_or(0)) + (key == id ? amount : 0)))
    {
        units[id] = units.get(id).unwrap_or(0) + amount;
    }
    kotoage fn twice(Name id, quantity q) authorize(Operator)
        ensures(forall(Name key: units.get(key).unwrap_or(0) ==
            old(units.get(key).unwrap_or(0)) + (key == id ? q + q : 0)))
    {
        add(id, q);
        add(id, q);
    }
}
";
    for default in ["0", "7"] {
        let book = source.replace("unwrap_or(0)", &format!("unwrap_or({default})"));
        proved(&book);
        // Both a lost credit and a second credit on the wrong row must fail.
        assert!(!verify(&book.replace("q + q", "q")).is_proved());
        let reversed = book.replace("key == id ? q + q : 0", "key == id ? q : q");
        assert!(!verify(&reversed).is_proved());
    }
}

#[test]
fn a_nonzero_default_is_distinct_from_an_absent_numeric_leaf() {
    let source = r"
seiyaku Fallback {
    permission Operator;
    state StateMap<Name, int> units;
    kotoage fn observe() authorize(Operator)
        ensures(forall(Name key: units.contains(key) || units.get(key).unwrap_or(0) == 0))
        ensures(forall(Name key: units.get(key).unwrap_or(0) <= LIMIT))
        ensures(forall(Name key: units.get(key).unwrap_or(7) ==
                (units.contains(key) ? units.get(key).unwrap_or(0) : 7)))
    {}
}
";
    let source = source.replace("LIMIT", &super::value::max_int().to_string());
    proved(&source);
    assert!(!verify(&source.replace(" : 7)", " : 0)")).is_proved());
}

#[test]
fn quantified_invariants_cover_every_key() {
    let source = r"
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
";
    proved(source);
    let broken = source.replace(
        "value >= 0, PositiveError::Negative",
        "value >= 0 - 5, PositiveError::Negative",
    );
    let report = verify(&broken);
    assert!(!report.is_proved(), "{}", describe(&report));
}

#[test]
fn bounded_loops_unroll_or_use_invariants() {
    proved(
        r"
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
",
    );
}

#[test]
fn storage_only_summaries_preserve_the_callers_pending_ledger() {
    let members = "
    state int count;
    state StateMap<int, int> slots;
    hajimari() { count = 0; }
    fn record(int index) {
        slots[index] = index;
        count = count + 1;
    }
    fn checkpoint(int index) ensures(true) {
        record(index);
    }
    kotoage fn pay(AccountId source, AccountId destination, AssetDefinitionId asset, quantity amount)
        authorize(Operator)
        requires(source != destination, E::Bad)
        ensures(ledger::asset::balance(account: source, asset_definition: asset) ==
            old(ledger::asset::balance(account: source, asset_definition: asset)) - amount)
        ensures(ledger::asset::balance(account: destination, asset_definition: asset) ==
            old(ledger::asset::balance(account: destination, asset_definition: asset)) + amount)
        ensures(forall(AssetDefinitionId coin: ledger::asset::total_supply(asset_definition: coin) ==
            old(ledger::asset::total_supply(asset_definition: coin))))
    {
        ledger::asset::transfer(source: source, destination: destination, asset_definition: asset, amount: amount);
        checkpoint(5);
    }";
    proved(&seiyaku(members));
    // The frame does not grant preservation of scalar or map storage.
    for claim in [
        "count == old(count)",
        "slots.get(5).unwrap_or(0) == old(slots.get(5).unwrap_or(0))",
    ] {
        not_proved(&members.replace(
            "ensures(ledger::asset::balance(account: source",
            &format!("ensures({claim}) ensures(ledger::asset::balance(account: source"),
        ));
    }
}

#[test]
fn a_call_inside_a_map_value_can_invalidate_the_ledger_frame() {
    let members = "
    state StateMap<int, int> slots;
    hajimari() {}
    fn debit(AccountId owner, AssetDefinitionId asset) -> int {
        ledger::asset::burn(account: owner, asset_definition: asset, amount: 1);
        return 1;
    }
    fn write(AccountId owner, AssetDefinitionId asset) {
        slots[0] = debit(owner, asset);
    }
    fn checkpoint(AccountId owner, AssetDefinitionId asset) ensures(true) {
        write(owner, asset);
    }
    kotoage fn run(AccountId owner, AssetDefinitionId asset) authorize(Operator)
        ensures(ledger::asset::total_supply(asset_definition: asset) ==
            old(ledger::asset::total_supply(asset_definition: asset)))
    {
        checkpoint(owner, asset);
    }";
    let report = verify(&seiyaku(members));
    assert!(!report.is_proved(), "{}", describe(&report));
    assert!(!describe(&report).contains("unsupported"));
}

#[test]
fn a_ledger_after_effects_the_model_does_not_follow_may_be_negative() {
    // The projection counts principal movements only, so after a summarized effectful call a
    // balance of it may be below zero; only the entry ledger is a nonnegative snapshot.
    let members = "
    fn spend(AccountId account, AssetDefinitionId asset)
        ensures(true)
    {
        ledger::asset::burn(account: account, asset_definition: asset, amount: 1);
    }
    kotoage fn run(AccountId account, AssetDefinitionId asset) authorize(Operator)
        ensures(ledger::asset::balance(account: account, asset_definition: asset) >= 0)
    {
        spend(account, asset);
    }";
    let report = verify(&seiyaku(members));
    assert!(!report.is_proved(), "{}", describe(&report));
    let text = describe(&report);
    assert!(!text.contains("unsupported"), "{text}");
}

#[test]
fn private_summaries_and_loop_steps_cannot_assume_a_fresh_ledger() {
    for read in [
        "ledger::asset::balance(account: account, asset_definition: asset)",
        "ledger::asset::total_supply(asset_definition: asset)",
    ] {
        // A public entry has a nonnegative projection before any queued effects.
        // A storage-only helper preserves the projection it receives, including
        // any deficit. The disjunction cannot turn that frame into a sign bound.
        let source = seiyaku(&format!(
            "state int count;
    hajimari() {{ count = 0; }}
    fn spend(AccountId account, AssetDefinitionId asset) ensures(true) {{
        ledger::asset::burn(account: account, asset_definition: asset, amount: 1);
    }}
    fn checkpoint(AccountId account, AssetDefinitionId asset)
        ensures({read} >= 0 || {read} != old({read}))
    {{
        count = count + 1;
    }}
    kotoage fn run(AccountId account, AssetDefinitionId asset) authorize(Operator)
        ensures({read} >= 0)
    {{
        spend(account, asset);
        checkpoint(account, asset);
    }}
    kotoage fn repeat_write(AccountId account, AssetDefinitionId asset) authorize(Operator)
        ensures(old({read}) >= 0)
        ensures({read} >= 0)
    {{
        spend(account, asset);
        for i in range(100) invariant(i <= 100) {{ count = count + 1; }}
    }}"
        ));
        let report = verify(&source);
        let text = describe(&report);
        assert!(!text.contains("unsupported"), "{text}");
        for (name, claim, expected) in [
            ("checkpoint", format!("{read} >= 0 ||"), false),
            ("repeat_write", format!("old({read}) >= 0"), true),
            ("repeat_write", format!("{read} >= 0"), false),
        ] {
            assert!(
                report.obligations().any(|(unit, item)| {
                    unit.name == name
                        && item.kind == Some(ObligationKind::Ensures)
                        && item.title.contains(&claim)
                        && (item.status == ObligationStatus::Proved) == expected
                }),
                "{text}"
            );
        }
    }
}

#[test]
fn ledger_effects_are_the_queued_effects() {
    let source = r"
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
";
    proved(source);
    // A fee taken from the source and credited to nobody is found.
    let fee = source.replace(
        "        ledger::asset::transfer(source: source, destination: destination, asset_definition: asset, amount: amount);\n",
        "        ledger::asset::transfer(source: source, destination: destination, asset_definition: asset, amount: amount);\n        ledger::asset::burn(account: source, asset_definition: asset, amount: 2);\n",
    );
    fails(
        &fee,
        ObligationStatus::Refuted,
        Some(ObligationKind::Ensures),
        "total_supply",
    );
    // Without the aliasing check the debit is wrong when both accounts are equal.
    let aliasing = source.replace(
        "        requires(source != destination, TreasuryError::Same)\n",
        "",
    );
    fails(
        &aliasing,
        ObligationStatus::Refuted,
        Some(ObligationKind::Ensures),
        "account: source",
    );
}

#[test]
fn verified_functions_must_not_fault() {
    let source = r"
seiyaku Safe {
    permission Operator;
    error enum SafeError { Range = 1 }
    state int total;
    hajimari() { total = 0; }
    #[verified]
    kotoage fn set(int value) authorize(Operator)
        requires(value >= 0 && value <= 1000, SafeError::Range)
    {
        total = value + 1;
    }
}
";
    proved(source);
    let unbounded = source.replace(
        "        requires(value >= 0 && value <= 1000, SafeError::Range)\n",
        "",
    );
    fails(
        &unbounded,
        ObligationStatus::Refuted,
        Some(ObligationKind::Arithmetic),
        "addition",
    );
    let division = source.replace("total = value + 1;", "total = 10 / value;");
    fails(
        &division,
        ObligationStatus::Refuted,
        Some(ObligationKind::Division),
        "divisor",
    );
}

#[test]
fn prove_statements_hold_where_they_stand() {
    proved(
        r"
seiyaku Checked {
    permission Operator;
    view fn half(int value) authorize(anyone) -> int
        ensures(result <= 50)
    {
        let capped = math::min(value, 100);
        prove(capped <= 100);
        capped / 2
    }
}
",
    );
    fails(
        r"
seiyaku Checked {
    view fn half(int value) authorize(anyone) -> int {
        prove(value >= 0);
        value
    }
}
",
        ObligationStatus::Refuted,
        Some(ObligationKind::Prove),
        "value >= 0",
    );
}

/// A fact that only holds when queued effects apply must not justify anything during execution.
#[test]
fn commit_facts_do_not_leak_into_execution() {
    let source = r"
seiyaku Leak {
    permission Operator;
    #[verified]
    kotoage fn pay(AccountId source, AccountId destination, AssetDefinitionId asset, quantity amount) authorize(Operator) -> int
        ensures(amount > 0)
    {
        ledger::asset::transfer(source: source, destination: destination, asset_definition: asset, amount: amount);
        let divisor = if amount == 0 { 0 } else { 1 };
        1 / divisor
    }
}
";
    let report = verify(source);
    let status = |kind| {
        report
            .obligations()
            .find(|(_, item)| item.kind == Some(kind))
            .map(|(_, item)| item.status)
    };
    // A zero transfer is refused, so a committed payment is positive …
    assert_eq!(
        status(ObligationKind::Ensures),
        Some(ObligationStatus::Proved),
        "{}",
        describe(&report)
    );
    // … but the division runs before the transfer is applied.
    assert_eq!(
        status(ObligationKind::Division),
        Some(ObligationStatus::Refuted),
        "{}",
        describe(&report)
    );
}

#[test]
fn unmodelled_constructs_are_refused_not_skipped() {
    fails(
        r"
seiyaku Lists {
    view fn drain() authorize(anyone) -> int
        ensures(result == 1)
    {
        var List<int, 4> items = [1, 2];
        var total = 0;
        for item in items {
            let _ = items.pop();
            total += item;
        }
        total
    }
}
",
        ObligationStatus::Unsupported,
        None,
        "`pop`",
    );
}

#[test]
fn another_seiyaku_makes_the_effect_ledger_arbitrary_but_not_the_state() {
    // Covered at the machine level by `Ledger::arbitrary`; the raw state API is refused.
    fails(
        r#"
seiyaku Raw {
    permission Operator;
    state int total;
    hajimari() { total = 0; }
    kotoage fn poke(bytes path, bytes value) authorize(Operator)
        ensures(total == old(total))
    {
        state::set(path: path, value: value);
    }
}
"#,
        ObligationStatus::Unsupported,
        None,
        "state::set",
    );
}

#[test]
fn the_report_is_a_valid_document() {
    let report = proved(SAVINGS);
    let document = report.to_json();
    let text = norito::json::to_string(&document).expect("report serializes");
    assert!(text.contains("\"iroha.proof_report.v1\""));
    assert!(text.contains("\"subject\""));
    assert!(text.contains("Savings::deposit/ensures/0"));
    assert!(!report.assumptions.is_empty());
}

/// A seiyaku around the given members.
fn seiyaku(members: &str) -> String {
    format!(
        "seiyaku Subject {{\n    permission Operator;\n    error enum E {{ Bad = 1, Worse = 2 }}\n{members}\n}}\n"
    )
}

#[track_caller]
fn not_proved(members: &str) {
    let report = verify(&seiyaku(members));
    assert!(!report.is_proved(), "{}", describe(&report));
}

/// The placeholder of an inactive payload is no value of its type, so nothing follows from it.
#[test]
fn inactive_payloads_carry_no_facts() {
    for (value, stored) in [
        ("Option<Color>", "Option::none"),
        ("Result<int, E>", "Result::ok(3)"),
    ] {
        not_proved(&format!(
            "enum Color {{ Red = 1, Blue = 2 }}
    state StateMap<int, {value}> slots;
    hajimari() {{}}
    kotoage fn put(int key) authorize(Operator) {{
        slots[key] = {stored};
        let _ = slots.get(key);
        prove(1 == 2);
    }}"
        ));
    }
    proved(&seiyaku(
        "enum Color { Red = 1, Blue = 2 }
    state StateMap<int, Option<Color>> slots;
    hajimari() {}
    kotoage fn put(int key, Option<Color> value) authorize(Operator)
        ensures(slots.get(key).unwrap_or(Option::some(Color::Red)) == value)
        ensures(forall(Option<Color> any: any.is_none() || any == Option::some(Color::Red) || any == Option::some(Color::Blue)))
    {
        slots[key] = value;
    }",
    ));
}

#[test]
fn every_call_proves_the_precondition() {
    let unspecified = seiyaku(
        "fn positive(int _ value) -> int requires(value > 0) ensures(result > 0) { value }
    fn relay(int _ value) -> int { positive(value) }
    kotoage fn run(int value) authorize(Operator) -> int { relay(value) }",
    );
    fails(
        &unspecified,
        ObligationStatus::Refuted,
        Some(ObligationKind::Precondition),
        "positive",
    );
    proved(&unspecified.replace("{ relay(value) }", "{ relay(math::max(value, 1)) }"));
    // Nothing in the unit calls the helper, so it stands for itself.
    not_proved(
        "fn positive(int _ value) -> int requires(value > 0) ensures(result > 0) { value }
    fn relay(int _ value) -> int { positive(value) }",
    );
    // A caller that rules out faults unfolds a helper that does not, and still proves it.
    fails(
        &seiyaku(
            "fn positive(int _ value) -> int requires(value > 0) ensures(result > 0) { value }
    #[verified]
    kotoage fn run() authorize(Operator) -> int { positive(0 - 5) }",
        ),
        ObligationStatus::Refuted,
        Some(ObligationKind::Precondition),
        "positive",
    );
}

#[test]
fn the_error_of_a_public_requires_cannot_leave_the_function() {
    let source = seiyaku(
        "state int total;
    hajimari() { total = 0; }
    fn pick(int _ value) -> Result<E, E> {
        if value > 10 { return Result::err(E::Worse); }
        Result::ok(E::Bad)
    }
    kotoage fn run(int value) authorize(Operator) -> Result<int, E>
        requires(value > 0, pick(value)?)
        ensures(result.is_ok())
    { Result::ok(1) }",
    );
    let errors = session()
        .verify(
            CompileRequest {
                source: &source,
                source_name: Some("test.ko"),
            },
            &VerificationOptions::default(),
        )
        .expect_err("an error argument cannot return before the check");
    assert!(errors.diagnostics.iter().any(|d| d.code == "E_SPEC_IMPURE"));
    proved(&source.replace("pick(value)?", "E::Bad"));
}

#[test]
fn public_checks_cannot_write_state_before_old_is_taken() {
    let source = seiyaku(
        "state int total;
    hajimari() { total = 0; }
    fn count() -> E { total = total + 1; E::Bad }
    kotoage fn run(int value) authorize(Operator) -> Result<int, E>
        requires(value > 0, count())
        ensures(total == old(total) - 1)
    { Result::err(E::Worse) }",
    );
    let errors = session()
        .build(CompileRequest {
            source: &source,
            source_name: Some("test.ko"),
        })
        .expect_err("an error helper cannot change the entry state");
    assert!(errors.diagnostics.iter().any(|d| d.code == "E_SPEC_IMPURE"));
    // A body write still rolls back to the entry value on an outer Err.
    let source = source
        .replace("value > 0, count()", "value > 0, E::Bad")
        .replace(
            "{ Result::err(E::Worse) }",
            "{ let _ = count(); Result::err(E::Worse) }",
        );
    proved(&source.replace("total == old(total) - 1", "total == old(total)"));
    fails(
        &source,
        ObligationStatus::Refuted,
        Some(ObligationKind::Ensures),
        "total",
    );
}

#[test]
fn the_error_of_expect_can_leave_the_function() {
    not_proved(
        "state StateMap<int, int> slots;
    hajimari() {}
    fn pick(int _ value) -> Result<E, E> {
        if value > 10 { return Result::err(E::Worse); }
        Result::ok(E::Bad)
    }
    kotoage fn run(int key) authorize(Operator) -> Result<int, E>
        ensures(result.is_ok())
    {
        let value = slots.get(key).expect(pick(key)?);
        Result::ok(value)
    }",
    );
}

/// Values of different types can have the same numeric leaves.
#[test]
fn an_operation_on_several_types_is_several_functions() {
    for (left, right) in [
        ("string::from(flag)", "string::from(1)"),
        ("codec::encode(flag)", "codec::encode(1)"),
        ("json { a: flag }", "json { a: 1 }"),
        ("json [flag]", "json [1]"),
        (
            "json { a: 1.0 }",
            "json { a: 10000000000000000000000000000 }",
        ),
        (
            r#"json { "a\u{1f}b": 1, "c": 2 }"#,
            r#"json { "a": 1, "b\u{1f}c": 2 }"#,
        ),
        (r#"json { "a,1:b": 1 }"#, r#"json { "a": 1, "b": 1 }"#),
    ] {
        not_proved(&format!(
            "kotoage fn run(bool flag) authorize(Operator)
        requires(flag, E::Bad)
    {{
        let left = {left};
        let right = {right};
        prove(left == right);
    }}"
        ));
    }
    proved(&seiyaku(
        "kotoage fn run(int value) authorize(Operator) {
        let left = string::from(value);
        prove(left == string::from(value));
    }",
    ));
}

#[test]
fn labelled_arguments_are_evaluated_where_they_are_written() {
    let source = seiyaku(
        "state int total;
    hajimari() { total = 0; }
    fn count() -> E { total = total + 1; E::Bad }
    kotoage fn run() authorize(Operator) {
        total = 0;
        require(error: count(), condition: total == 1);
        prove(total == 1);
        prove(1 == 2);
    }",
    );
    fails(
        &source,
        ObligationStatus::Refuted,
        Some(ObligationKind::Prove),
        "1 == 2",
    );
    proved(&source.replace("        prove(1 == 2);\n", ""));
    // The rounding scale is not the divisor.
    not_proved(
        "kotoage fn run(decimal value, decimal divisor) authorize(Operator) {
        let rounded = value.div_round(scale: 0, divisor: divisor, mode: Rounding::floor);
        prove(1 == 2);
    }",
    );
}

/// The default is computed only when the key is absent, wherever its label is written.
#[test]
fn a_computed_default_is_lazy() {
    let source = seiyaku(
        "state StateMap<int, int> slots;
    state int total;
    hajimari() { total = 0; }
    fn count() -> int { total = total + 1; 7 }
    kotoage fn run(int key) authorize(Operator)
        ensures(implies(old(slots.contains(key)), total == old(total)))
        ensures(implies(!old(slots.contains(key)), total == old(total) + 1))
    {
        let value = slots.get_or_insert(key: key, default: count());
    }",
    );
    proved(&source);
    proved(&source.replace("key: key, default: count()", "default: count(), key: key"));
    proved(&source.replace("key: key, default: count()", "key, count()"));
}

#[test]
fn functions_in_specifications_keep_their_control_flow() {
    for body in [
        "let y = if value > 0 { return 1; } else { 2 };
        y + 10",
        "var y = 0;
        let z = if value > 0 { y = 5; 1 } else { 2 };
        y + z",
    ] {
        fails(
            &seiyaku(&format!(
                "fn helper(int _ value) -> int {{
        {body}
    }}
    view fn run(int value) authorize(anyone) -> int
        ensures(implies(value > 0, helper(value) == 11 || helper(value) == 1))
    {{ 0 }}"
            )),
            ObligationStatus::Unsupported,
            None,
            "a function used in a specification",
        );
    }
}

/// A block in expression position assigns the variables of the enclosing function.
#[test]
fn assignments_inside_expression_blocks_are_kept() {
    for body in [
        "let z = if value > 0 { y = 5; 1 } else { 2 };",
        "match Option::some(value) { Option::some(v) => { if v > 0 { y = 5; } }, Option::none => {} }",
        "let b = value > 0 && (if value > 1 { y = 5; true } else { y = 5; false });",
        "let z = value > 0 ? (if value > 1 { y = 5; 1 } else { y = 5; 2 }) : 3;",
        "for i in range(3) { let z = if value > i { y = 5; 1 } else { 2 }; }",
    ] {
        let source = |claim: &str| {
            seiyaku(&format!(
                "view fn run(int value) authorize(anyone) -> int
        ensures({claim})
    {{
        var y = 0;
        {body}
        return y;
    }}"
            ))
        };
        proved(&source("result == (value > 0 ? 5 : 0)"));
        fails(
            &source("result == 0"),
            ObligationStatus::Refuted,
            Some(ObligationKind::Ensures),
            "",
        );
    }
    // A loop summarized by its invariants forgets what such a block assigns.
    let summarized = |claim: &str| {
        format!(
            "view fn run(int value) authorize(anyone) -> int
        ensures({claim})
    {{
        var y = 0;
        for i in range(100)
            invariant(y == 0 || y == 5)
        {{
            let z = if value > i {{ y = 5; 1 }} else {{ 2 }};
        }}
        return y;
    }}"
        )
    };
    proved(&seiyaku(&summarized("result == 0 || result == 5")));
    not_proved(&summarized("result == 0"));
}

#[test]
fn numeric_domains_include_their_edges() {
    let least = "6703903964971298549787012499102923063739682910296196688861780721860882015036773488400937149083451713845015929093243025426876941405973284973216824503042047";
    not_proved(&format!(
        "kotoage fn run(decimal value) authorize(Operator) {{
        prove(value >= 0.0 - {least}.0);
    }}"
    ));
    proved(&seiyaku(&format!(
        "kotoage fn run(decimal value) authorize(Operator) {{
        prove(value >= 0.0 - {least}.0 - 1.0);
    }}"
    )));
    // The ceiling of the smallest `int` by -1, and any rounded quotient, may be out of range.
    for body in [
        "math::div_ceil(value, 0 - 1)",
        "decimal::to_int_trunc(decimal::from_int(value).div_round(divisor: decimal::from_int(divisor), scale: value, mode: Rounding::floor))",
    ] {
        not_proved(&format!(
            "#[verified]
    view fn run(int value, int divisor) authorize(anyone) -> int
        requires(divisor != 0, E::Bad)
    {{ {body} }}"
        ));
    }
}

#[test]
fn a_verified_migration_reads_only_what_it_wrote() {
    let source = seiyaku(
        "state int total;
    state int added;
    hajimari() { total = 0; added = 0; }
    #[verified]
    kaizen() {
        added = 1;
        let value = added;
    }",
    );
    // A read dominated by the write has no remaining presence obligation.
    // That alone must not earn an empty proof report a positive verdict.
    let checked = verify(&source);
    assert_eq!(checked.obligations().count(), 0, "{}", describe(&checked));
    assert!(!checked.is_proved());
    proved(&source.replace(
        "let value = added;",
        "let value = added; prove(value == 1);",
    ));
    fails(
        &source.replace("        added = 1;\n", ""),
        ObligationStatus::Unknown,
        Some(ObligationKind::Presence),
        "added",
    );
}

#[test]
fn old_in_an_unfolded_helper_is_the_helper_entry() {
    proved(&seiyaku(
        "state int total;
    hajimari() { total = 0; }
    fn add(int _ amount) {
        total = total + amount;
        prove(total == old(total) + amount);
    }
    kotoage fn run() authorize(Operator)
        ensures(total == old(total) + 3)
    {
        add(1);
        add(2);
    }",
    ));
}

/// A counterexample is reported only when the program can produce it.
#[test]
fn abstractions_do_not_refute() {
    for (members, title) in [
        (
            "view fn run() authorize(anyone) -> int
        ensures(result == 10)
    {
        var count = 0;
        for i in range(10) invariant(count >= 0) { count += 1; }
        count
    }",
            "result == 10",
        ),
        (
            "fn positive(int _ value) -> int requires(value > 0) ensures(result > 0) { value }
    view fn run() authorize(anyone) -> int
        ensures(result == 1)
    { positive(1) }",
            "result == 1",
        ),
        (
            "view fn run() authorize(anyone) -> int
        ensures(result == 2)
    { string::len(\"ab\") }",
            "result == 2",
        ),
    ] {
        fails(
            &seiyaku(members),
            ObligationStatus::Unknown,
            Some(ObligationKind::Ensures),
            title,
        );
    }
    // An invariant that an iteration breaks is refuted from the state it allows.
    fails(
        &seiyaku(
            "view fn run() authorize(anyone) -> int {
        var count = 0;
        for i in range(10) invariant(count <= 5) { count += 1; }
        count
    }",
        ),
        ObligationStatus::Refuted,
        Some(ObligationKind::LoopStep),
        "count <= 5",
    );
}

#[test]
fn a_map_with_boolean_keys_has_two_entries() {
    proved(&seiyaku(
        "state StateMap<bool, int> votes;
    hajimari() {}
    view fn total() authorize(anyone) -> int
        ensures(sum(votes) == votes.get(true).unwrap_or(0) + votes.get(false).unwrap_or(0))
    { 0 }",
    ));
}

#[test]
fn a_negative_quantity_is_the_only_conversion_failure() {
    proved(&seiyaku(
        "view fn run() authorize(anyone) -> bool
        ensures(result)
    {
        match quantity::try_from_int(0 - 1) {
            Result::ok(value) => false,
            Result::err(fault) => fault == NumericError::NegativeQuantity,
        }
    }",
    ));
}

/// An alias can be bound to another account between invocations.
#[test]
fn invariants_do_not_rest_on_account_aliases() {
    fails(
        &seiyaku(
            "state AccountId owner;
    invariant owned(owner == AccountId::parse(\"alice@paynet\"));
    hajimari() { owner = AccountId::parse(\"alice@paynet\"); }",
        ),
        ObligationStatus::Unsupported,
        None,
        "alias",
    );
}

#[test]
fn state_frames_preserve_presence_and_compare_the_entry_state() {
    let members = r"
        state StateMap<int, int> data;
        state int count;
        hajimari() { count = 0; }
        kotoage fn record(int key, int other) authorize(Operator)
            ensures(unchanged(count))
            ensures(unchanged_except(data, key, other))
        {
            data[key] = 0;
            data[other] = 1;
        }
    ";
    proved(&seiyaku(members));
    not_proved(&members.replace("data[other] = 1;", "data[other] = 1; count = 5;"));
    not_proved(&members.replace("data[other] = 1;", "data[other] = 1; data[3] = 0;"));
    let one = members
        .replace("data[other] = 1;", "")
        .replace("data, key, other", "data, key");
    proved(&seiyaku(&one));
    let none = one.replace("unchanged_except(data, key)", "unchanged(data)");
    not_proved(&none);
    proved(&seiyaku(&none.replace("data[key] = 0;", "")));
    for invalid in [
        "unchanged(key)",
        "unchanged_except(count, key)",
        "unchanged_except(data, true)",
    ] {
        let source = seiyaku(&members.replace("unchanged(count)", invalid));
        let err = session()
            .verify(
                CompileRequest {
                    source: &source,
                    source_name: None,
                },
                &VerificationOptions::default(),
            )
            .unwrap_err();
        assert!(
            err.render_human().contains("E_SPEC_TYPE"),
            "{}",
            err.render_human()
        );
    }
}

#[test]
fn rollback_only_is_separate_from_an_unreachable_return() {
    let source = seiyaku(
        r"
      kotoage fn refuse() authorize(Operator) -> Result<int, E>
          ensures(result.is_err())
      { Result::err(E::Bad) }
      view fn ordinary() authorize(anyone) -> int { 1 }
    ",
    );
    let report = proved(&source);
    assert_eq!(
        report.entries[0].success,
        super::ReturnFeasibility::RollbackOnly
    );
    assert_eq!(
        report.entries[1].success,
        super::ReturnFeasibility::NotChecked
    );
    let strict = session()
        .verify(
            CompileRequest {
                source: &source,
                source_name: None,
            },
            &VerificationOptions {
                bytecode: true,
                require_coverage: true,
                ..VerificationOptions::default()
            },
        )
        .unwrap();
    assert!(!strict.is_proved());
}

#[test]
fn ghost_snapshots_are_local_immutable_and_erased() {
    let member = r"
        state int count;
        hajimari() { count = 0; }
        kotoage fn change(int x) authorize(Operator) {
            count = x;
            ghost let first = count;
            count = 4;
            ghost let difference = count - first;
            prove(difference == 4 - x);
        }
    ";
    let source = seiyaku(member);
    proved(&source);
    not_proved(&member.replace("4 - x", "4 - x + 1"));
    let plain = source
        .lines()
        .filter(|line| !line.contains("ghost let") && !line.contains("prove("))
        .collect::<Vec<_>>()
        .join("\n");
    let build = |source: &str| {
        session().build(CompileRequest {
            source,
            source_name: Some("snapshot.ko"),
        })
    };
    assert_eq!(
        build(&source).unwrap().artifact,
        build(&plain).unwrap().artifact
    );
    for changed in [
        source.replace("count = 4;", "count = first;"),
        source.replace("count = 4;", "first = 4;"),
        source.replace("count = 4;", "let first = 4;"),
        source.replace(
            "ghost let first = count;",
            "if x > 0 { ghost let first = count; }",
        ),
        source.replace(
            "ghost let first = count;",
            "ghost let first = { count = 4; count };",
        ),
    ] {
        assert!(build(&changed).is_err(), "{changed}");
    }
}

#[test]
fn transition_rules_apply_to_every_ordinary_entry_but_are_never_assumed() {
    let members = r"
        state bool closed;
        state int rounds;
        invariant valid(rounds >= 0);
        transition irreversible(implies(old(closed), closed));
        transition progress(rounds >= old(rounds));
        hajimari() { closed = false; rounds = 0; }
        kotoage fn close() authorize(Operator) { closed = true; }
        kotoage fn advance() authorize(Operator) { rounds += 1; }
        kotoage fn try_again() authorize(Operator) -> Result<int, E> {
            closed = false; Result::err(E::Bad)
        }
    ";
    let report = proved(&seiyaku(members));
    assert!(
        report
            .entries
            .iter()
            .filter(|e| e.kind == "kotoage")
            .all(|e| e.transitions == 2)
    );
    for mutation in [
        members.replace("rounds += 1;", "rounds = 0;"),
        members.replace("rounds += 1;", "closed = false;"),
        members.replace("Result::err(E::Bad)", "Result::ok(1)"),
        members.replace(
            "kotoage fn close()",
            "kotoage fn reset() authorize(Operator) { closed = false; } kotoage fn close()",
        ),
    ] {
        let changed = verify(&seiyaku(&mutation));
        assert!(
            changed
                .obligations()
                .any(|(_, o)| o.kind == Some(ObligationKind::Transition)
                    && o.status == ObligationStatus::Refuted),
            "{}",
            describe(&changed)
        );
    }
    not_proved("transition empty(true); view fn quote() authorize(anyone) -> int { 1 }");
}

#[test]
fn lemmas_require_universal_proofs_even_when_unused_and_erase_from_code() {
    let source = r#"seiyaku Order {
        #[lemma] fn ordered(int x, int y) -> bool { x <= y || y < x }
        view fn echo(int x) authorize(anyone) -> int ensures(ordered(result, x)) {
            prove(ordered(x, 0));
            x
        }
    }"#;
    let report = proved(source);
    assert!(report.obligations().any(|(unit, _)| unit.name == "ordered"));
    let build = |source: &str| {
        session().build(CompileRequest {
            source,
            source_name: Some("order.ko"),
        })
    };
    let plain = "seiyaku Order { view fn echo(int x) authorize(anyone) -> int { x } }";
    assert_eq!(
        build(source).unwrap().artifact,
        build(plain).unwrap().artifact
    );
    let unused = source
        .replace(" ensures(ordered(result, x))", "")
        .replace("prove(ordered(x, 0));", "");
    assert!(
        proved(&unused)
            .obligations()
            .any(|(unit, _)| unit.name == "ordered")
    );
    for invalid in [
        unused.replace("x <= y || y < x", "x < y || y < x"),
        unused.replace("x <= y || y < x", "x + 1 > x"),
        source.replace("x <= y || y < x", "x == y"),
    ] {
        let report = verify(&invalid);
        assert!(!report.is_proved(), "{}", describe(&report));
        assert!(build(&invalid).is_err(), "{invalid}");
    }
}

#[test]
fn settlement_projects_the_actual_burn_on_success_and_on_charged_rejection() {
    let members = r"
       kotoage fn pay(AccountId src, AccountId dst, AccountId sponsor, AssetDefinitionId asset,
                       AssetDefinitionId fee, quantity amount, quantity cost, bool accepted) authorize(Operator)
           requires(src != dst, E::Bad)
           ensures(settlement::balance(account: src, payer: sponsor, asset_definition: asset,
               fee_asset: fee, applied: accepted, charge: cost)
               == old(ledger::asset::balance(account: src, asset_definition: asset))
                   - (accepted ? amount : 0) - (src == sponsor && asset == fee ? cost : 0))
           ensures(settlement::total_supply(asset_definition: fee, fee_asset: fee,
               applied: accepted, charge: cost)
               == old(ledger::asset::total_supply(asset_definition: fee)) - cost)
       {
           ledger::asset::transfer(source: src, destination: dst, asset_definition: asset, amount: amount);
       }
    ";
    proved(&seiyaku(members));
    not_proved(&members.replace("accepted ? amount : 0", "amount"));
    not_proved(&members.replace(
        "src == sponsor && asset == fee",
        "accepted && src == sponsor && asset == fee",
    ));
    not_proved(&members.replace("src == sponsor && asset == fee", "asset == fee"));
    not_proved(&members.replace("fee)) - cost", "fee))"));
    let rejection = members
        .replace("applied: accepted", "applied: false")
        .replace("accepted ? amount : 0", "cost - cost");
    proved(&seiyaku(&rejection));
    // Rejecting the payment must not assume that there were sufficient funds to apply it.
    not_proved(&rejection.replace(
        "charge: cost)\n               == old(ledger::asset::balance",
        "charge: cost) >= amount + old(ledger::asset::balance",
    ));
}

#[test]
fn typed_verification_cannot_claim_a_requested_bytecode_check_without_an_image() {
    let source = seiyaku(
        "#[verified] view fn quote(int x) authorize(anyone) -> int ensures(result == x) { x }",
    );
    let parsed = crate::parser::parse(&source).expect("valid seiyaku");
    let program = crate::semantic::analyze(&parsed).expect("valid typed program");
    let source_only = super::verify(&program, &VerificationOptions::default());
    assert!(source_only.is_proved(), "{}", describe(&source_only));
    assert!(source_only.bytecode.is_none());
    assert!(source_only.compared_artifact.is_none());
    for require_coverage in [false, true] {
        let options = VerificationOptions {
            bytecode: true,
            require_coverage,
            ..VerificationOptions::default()
        };
        let checked = session()
            .verify(
                CompileRequest {
                    source: &source,
                    source_name: None,
                },
                &options,
            )
            .unwrap_or_else(|diagnostics| panic!("{}", diagnostics.render_human()));
        assert!(checked.is_proved(), "{}", describe(&checked));
        let coverage = checked.bytecode.expect("compared bytecode");
        assert_eq!((coverage.validated, coverage.total), (1, 1));
        assert!(
            checked
                .compared_artifact
                .is_some_and(|image| !image.is_empty())
        );

        let report = super::verify(&program, &options);
        assert!(
            !report.is_proved(),
            "typed result lacks an image, strict={require_coverage}"
        );
        assert!(report.bytecode.is_none());
        assert!(report.compared_artifact.is_none());
        assert_eq!(report.count(ObligationStatus::Unsupported), 1);
        assert!(report.obligations().any(|(_, item)| {
            item.status == ObligationStatus::Unsupported && item.title.contains("CompilerSession")
        }));
        assert!(super::diagnostics(&program, &report).is_some());
        assert_eq!(
            report.to_json().get("proved").and_then(|v| v.as_bool()),
            Some(false)
        );
    }
}
#[test]
fn strict_coverage_requires_a_contract_for_every_public_entry() {
    let options = VerificationOptions {
        bytecode: true,
        require_coverage: true,
        ..VerificationOptions::default()
    };
    let checked = |members: &str| {
        let source = seiyaku(members);
        session()
            .verify(
                CompileRequest {
                    source: &source,
                    source_name: None,
                },
                &options,
            )
            .unwrap_or_else(|e| panic!("{}", e.render_human()))
    };
    let good =
        "#[verified] view fn quote(int x) authorize(anyone) -> int ensures(result == x) { x }";
    assert!(checked(good).is_proved());
    for missing in [
        good.replace("result == x", "true"),
        good.replace("result == x", "result == result"),
        good.replace("#[verified]", ""),
        format!("{good} view fn extra() authorize(anyone) -> int {{ 3 }}"),
    ] {
        let report = checked(&missing);
        assert!(!report.is_proved(), "{missing}");
        assert!(report.units.iter().any(|unit| unit.kind == "coverage"));
    }
    let guards = seiyaku("view fn guard(bool ready) authorize(anyone) requires(ready, E::Bad) {}");
    for bytecode in [true, false] {
        let report = session()
            .verify(
                CompileRequest {
                    source: &guards,
                    source_name: None,
                },
                &VerificationOptions {
                    bytecode,
                    ..VerificationOptions::default()
                },
            )
            .unwrap();
        assert!(report.specified);
        assert!(!report.is_proved());
    }
}
