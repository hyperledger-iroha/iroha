//! End-to-end obligations: proofs, counterexamples and randomized agreement with enumeration.
#![expect(
    clippy::many_single_char_names,
    reason = "short names mirror the formulas"
)]

use kotodama_verify::{
    Verdict, kernel,
    kernel::Obligation,
    lean, prove,
    rational::Rational,
    search::Limits,
    term::{Arena, FormulaId, Poly, Sort},
};
use std::{cell::RefCell, path::Path, process::Command};

thread_local! {
    /// Lean text of every obligation this thread has proved.
    static EXPORTS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

#[track_caller]
fn proved(arena: &mut Arena, assumptions: Vec<FormulaId>, goal: FormulaId) -> usize {
    let obligation = Obligation { assumptions, goal };
    match prove(arena, &obligation, Limits::default()) {
        Verdict::Proved(certificate) => {
            assert_eq!(kernel::check(arena, &obligation, &certificate), Ok(()));
            EXPORTS.with_borrow_mut(|exports| {
                let name = format!("obligations/{}", exports.len());
                exports.push(lean::export(arena, &name, &obligation, &certificate));
            });
            certificate.nodes()
        }
        other => panic!("expected a proof, got {other:?}"),
    }
}

#[track_caller]
fn refuted(arena: &mut Arena, assumptions: Vec<FormulaId>, goal: FormulaId) {
    let obligation = Obligation { assumptions, goal };
    match prove(arena, &obligation, Limits::default()) {
        Verdict::Refuted(model) => assert!(model.refutes(arena, &obligation)),
        other => panic!("expected a counterexample, got {other:?}"),
    }
}

fn int(arena: &mut Arena, name: &str) -> Poly {
    Poly::term(arena.var(name, Sort::Int))
}

fn rat(arena: &mut Arena, name: &str) -> Poly {
    Poly::term(arena.var(name, Sort::Rat))
}

/// A caller can tell which counterexamples rest on the value of an uninterpreted function.
#[test]
fn counterexamples_name_the_functions_they_give_values() {
    let mut a = Arena::new();
    let x = int(&mut a, "x");
    let length = a.function("length", Sort::Int);
    let context = a.function("context", Sort::Int);
    let applied = a.app(length, vec![x.clone()]);
    let constant = a.app(context, Vec::new());
    let goal = a.eq(&applied, &Poly::int(2));
    let plain = a.eq(&constant, &x);
    for (goal, functions) in [(goal, vec!["length"]), (plain, Vec::new())] {
        let obligation = Obligation {
            assumptions: Vec::new(),
            goal,
        };
        let Verdict::Refuted(model) = prove(&mut a, &obligation, Limits::default()) else {
            panic!("expected a counterexample");
        };
        assert_eq!(model.applied_functions(&a).collect::<Vec<_>>(), functions);
    }
}

#[test]
fn linear_arithmetic_over_both_sorts() {
    let mut a = Arena::new();
    let x = int(&mut a, "x");
    let y = int(&mut a, "y");
    // x < y implies x + 1 <= y over integers.
    let h = a.lt(&x, &y);
    let g = a.le(&x.add(&Poly::int(1)), &y);
    proved(&mut a, vec![h], g);
    let p = rat(&mut a, "p");
    let q = rat(&mut a, "q");
    let h = a.lt(&p, &q);
    let g = a.le(&p.add(&Poly::int(1)), &q);
    refuted(&mut a, vec![h], g);
    // 2x = 2y + 1 is impossible over integers, possible over rationals.
    let two = Rational::from(2);
    let f = a.falsity();
    let h = a.eq(&x.scale(&two), &y.scale(&two).add(&Poly::int(1)));
    proved(&mut a, vec![h], f);
    let h = a.eq(&p.scale(&two), &q.scale(&two).add(&Poly::int(1)));
    refuted(&mut a, vec![h], f);
}

#[test]
fn integer_cuts_need_branching() {
    let mut a = Arena::new();
    let x = int(&mut a, "x");
    let y = int(&mut a, "y");
    // 3x + 3y = 7 has no integer solution; 2x + 3y = 7 with 0 <= x,y has (2, 1).
    let three = Rational::from(3);
    let seven = Poly::int(7);
    let h = a.eq(&x.scale(&three).add(&y.scale(&three)), &seven);
    let f = a.falsity();
    proved(&mut a, vec![h], f);
    let zero = Poly::zero();
    let hx = a.le(&zero, &x);
    let hy = a.le(&zero, &y);
    let h = a.eq(&x.scale(&Rational::from(2)).add(&y.scale(&three)), &seven);
    refuted(&mut a, vec![h, hx, hy], f);
    // 1 < 2x < 3 with x integer forces x = 1 ... and 4x between 1 and 3 is impossible.
    let low = a.lt(&Poly::int(1), &x.scale(&Rational::from(4)));
    let high = a.lt(&x.scale(&Rational::from(4)), &Poly::int(4));
    proved(&mut a, vec![low, high], f);
}

/// `sum(balances) == total` across a deposit.
#[test]
fn savings_deposit_preserves_backing() {
    let mut a = Arena::new();
    let balances = a.map_var("balances", Sort::Rat, true);
    let total = rat(&mut a, "total");
    let owner = int(&mut a, "owner");
    let amount = rat(&mut a, "amount");
    let sum = a.sum(balances);
    let backed = a.eq(&sum, &total);
    let positive = a.lt(&Poly::zero(), &amount);
    let old = a.select(balances, vec![owner.clone()]);
    let next = a.store(balances, vec![owner.clone()], old.add(&amount));
    let next_sum = a.sum(next);
    let goal = a.eq(&next_sum, &total.add(&amount));
    proved(&mut a, vec![backed, positive], goal);
    // Forgetting to update the total is refuted.
    let wrong = a.eq(&next_sum, &total);
    refuted(&mut a, vec![backed, positive], wrong);
    let read = a.select(next, vec![owner]);
    let goal = a.eq(&read, &old.add(&amount));
    proved(&mut a, vec![], goal);
}

/// A transfer between two map entries conserves the sum even when both keys are equal.
#[test]
fn savings_move_conserves_with_aliasing() {
    let mut a = Arena::new();
    let balances = a.map_var("balances", Sort::Rat, true);
    let total = rat(&mut a, "total");
    let source = int(&mut a, "source");
    let destination = int(&mut a, "destination");
    let amount = rat(&mut a, "amount");
    let sum = a.sum(balances);
    let backed = a.eq(&sum, &total);
    let from = a.select(balances, vec![source.clone()]);
    let enough = a.le(&amount, &from);
    let positive = a.lt(&Poly::zero(), &amount);
    let first = a.store(balances, vec![source.clone()], from.sub(&amount));
    let to = a.select(first, vec![destination.clone()]);
    let second = a.store(first, vec![destination.clone()], to.add(&amount));
    let next = a.sum(second);
    let goal = a.eq(&next, &total);
    proved(&mut a, vec![backed, enough, positive], goal);
    // Reading the destination before the source is debited mints value when they are equal.
    let early = a.select(balances, vec![destination.clone()]);
    let buggy = a.store(first, vec![destination], early.add(&amount));
    let buggy_sum = a.sum(buggy);
    let goal = a.eq(&buggy_sum, &total);
    refuted(&mut a, vec![backed, enough, positive], goal);
}

#[test]
fn nonnegative_maps_bound_their_entries() {
    let mut a = Arena::new();
    let m = a.map_var("m", Sort::Rat, true);
    let k = int(&mut a, "k");
    let j = int(&mut a, "j");
    let at_k = a.select(m, vec![k.clone()]);
    let at_j = a.select(m, vec![j.clone()]);
    let sum = a.sum(m);
    let goal = a.le(&at_k, &sum);
    proved(&mut a, vec![], goal);
    let distinct = a.eq(&k, &j);
    let distinct = a.not(distinct);
    let goal = a.le(&at_k.add(&at_j), &sum);
    proved(&mut a, vec![distinct], goal);
    refuted(&mut a, vec![], goal);
    let signed = a.map_var("s", Sort::Rat, false);
    let at = a.select(signed, vec![k]);
    let total = a.sum(signed);
    let goal = a.le(&at, &total);
    refuted(&mut a, vec![], goal);
}

#[test]
fn conditionals_and_joined_maps() {
    let mut a = Arena::new();
    let flag = a.bool_var("flag");
    let x = rat(&mut a, "x");
    let abs_value = {
        let negative = a.lt_zero(&x);
        a.ite(negative, x.neg(), x.clone())
    };
    let goal = a.le(&Poly::zero(), &abs_value);
    proved(&mut a, vec![], goal);
    let m = a.map_var("m", Sort::Rat, true);
    let k = int(&mut a, "k");
    let one = a.store(m, vec![k.clone()], Poly::int(1));
    let joined = a.map_ite(flag, one, m);
    let read = a.select(joined, vec![k.clone()]);
    let goal = a.eq(&read, &Poly::int(1));
    proved(&mut a, vec![flag], goal);
    refuted(&mut a, vec![], goal);
    let before = a.sum(m);
    let after = a.sum(joined);
    let goal = a.eq(&before, &after);
    let not_flag = a.not(flag);
    proved(&mut a, vec![not_flag], goal);
}

#[test]
fn witness_instances_connect_the_same_row_and_cannot_supply_a_missing_fact() {
    use kotodama_verify::search::prove_at_witnesses;

    let mut arena = Arena::new();
    let m = arena.map_var("balances", Sort::Int, false);
    let mut nonnegative = |name| {
        let who = arena.bound(Sort::Int);
        let coin = arena.bound(Sort::Int);
        let row = arena.select(name, vec![Poly::term(who), Poly::term(coin)]);
        let condition = arena.le(&Poly::zero(), &row);
        arena.forall(vec![who, coin], condition)
    };
    let premise = nonnegative(m);
    let goal = nonnegative(m);
    let mut request = Obligation {
        assumptions: vec![premise],
        goal,
    };
    let limits = Limits::default();
    let proof = prove_at_witnesses(&mut arena, &request, limits).expect("same row");
    kernel::check(&mut arena, &request, &proof).expect("checked against the original premise");
    assert!(
        prove_at_witnesses(
            &mut arena,
            &request,
            Limits {
                instances: 0,
                ..limits
            }
        )
        .is_none()
    );
    request.assumptions.clear();
    assert!(prove_at_witnesses(&mut arena, &request, limits).is_none());
    assert!(kernel::check(&mut arena, &request, &proof).is_err());
    let other = arena.map_var("another balance", Sort::Int, false);
    let who = arena.bound(Sort::Int);
    let coin = arena.bound(Sort::Int);
    let row = arena.select(other, vec![Poly::term(who), Poly::term(coin)]);
    let condition = arena.le(&Poly::zero(), &row);
    request
        .assumptions
        .push(arena.forall(vec![who, coin], condition));
    assert!(prove_at_witnesses(&mut arena, &request, limits).is_none());
}

#[test]
fn universal_assumptions_and_goals() {
    let mut a = Arena::new();
    let m = a.map_var("m", Sort::Rat, false);
    let k = a.bound(Sort::Int);
    let at = a.select(m, vec![Poly::term(k)]);
    let nonneg = a.le(&Poly::zero(), &at);
    let all = a.forall(vec![k], nonneg);
    let owner = int(&mut a, "owner");
    let amount = rat(&mut a, "amount");
    let positive = a.le(&Poly::zero(), &amount);
    let old = a.select(m, vec![owner.clone()]);
    let next = a.store(m, vec![owner], old.add(&amount));
    let j = a.bound(Sort::Int);
    let read = a.select(next, vec![Poly::term(j)]);
    let body = a.le(&Poly::zero(), &read);
    let goal = a.forall(vec![j], body);
    proved(&mut a, vec![all, positive], goal);
    let exists = a.exists(vec![j], body);
    proved(&mut a, vec![all, positive], exists);
}

#[test]
fn uninterpreted_functions_are_functions() {
    let mut a = Arena::new();
    let hash = a.function("hash", Sort::Int);
    let verify = a.predicate("verify");
    let x = int(&mut a, "x");
    let y = int(&mut a, "y");
    let hx = a.app(hash, vec![x.clone()]);
    let hy = a.app(hash, vec![y.clone()]);
    let same = a.eq(&x, &y);
    let goal = a.eq(&hx, &hy);
    proved(&mut a, vec![same], goal);
    // Nothing says the function is injective.
    let goal_back = a.eq(&x, &y);
    let same_hash = a.eq(&hx, &hy);
    refuted(&mut a, vec![same_hash], goal_back);
    let vx = a.pred(verify, vec![hx]);
    let vy = a.pred(verify, vec![hy]);
    proved(&mut a, vec![same, vx], vy);
    refuted(&mut a, vec![vx], vy);
}

#[test]
fn products_and_division() {
    let mut a = Arena::new();
    let x = rat(&mut a, "x");
    let y = rat(&mut a, "y");
    let zero = Poly::zero();
    let hx = a.le(&zero, &x);
    let hy = a.le(&zero, &y);
    let goal = a.le(&zero, &x.mul(&y));
    proved(&mut a, vec![hx, hy], goal);
    let square = a.le(&zero, &x.mul(&x));
    proved(&mut a, vec![], square);
    let n = int(&mut a, "n");
    let d = int(&mut a, "d");
    let positive = a.lt(&zero, &d);
    let nonneg = a.le(&zero, &n);
    let q = Poly::term(a.div(n.clone(), d.clone()));
    let r = Poly::term(a.rem(n.clone(), d.clone()));
    let identity = a.eq(&n, &q.mul(&d).add(&r));
    proved(&mut a, vec![positive], identity);
    let bound = a.lt(&r, &d);
    proved(&mut a, vec![positive, nonneg], bound);
    let quotient_nonneg = a.le(&zero, &q);
    proved(&mut a, vec![positive, nonneg], quotient_nonneg);
}

/// A tiny deterministic generator, so failures reproduce from the seed.
struct Rng(u64);

impl Rng {
    fn next(&mut self, bound: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) % bound
    }
}

#[derive(Clone)]
enum Shape {
    Le(Vec<i64>, i64),
    Eq(Vec<i64>, i64),
    Not(Box<Shape>),
    And(Vec<Shape>),
    Or(Vec<Shape>),
    Iff(Box<Shape>, Box<Shape>),
}

impl Shape {
    fn random(rng: &mut Rng, depth: u64, variables: usize) -> Self {
        let pick = if depth == 0 { rng.next(2) } else { rng.next(7) };
        let linear = |rng: &mut Rng| {
            let coefficients = (0..variables)
                .map(|_| i64::try_from(rng.next(5)).expect("small") - 2)
                .collect();
            let constant = i64::try_from(rng.next(7)).expect("small") - 3;
            (coefficients, constant)
        };
        match pick {
            0 => {
                let (c, k) = linear(rng);
                Self::Le(c, k)
            }
            1 => {
                let (c, k) = linear(rng);
                Self::Eq(c, k)
            }
            2 => Self::Not(Box::new(Self::random(rng, depth - 1, variables))),
            3 | 4 => Self::And(
                (0..2)
                    .map(|_| Self::random(rng, depth - 1, variables))
                    .collect(),
            ),
            5 => Self::Or(
                (0..3)
                    .map(|_| Self::random(rng, depth - 1, variables))
                    .collect(),
            ),
            _ => Self::Iff(
                Box::new(Self::random(rng, depth - 1, variables)),
                Box::new(Self::random(rng, depth - 1, variables)),
            ),
        }
    }

    fn holds(&self, values: &[i64]) -> bool {
        let dot = |c: &[i64], k: i64| c.iter().zip(values).map(|(c, v)| c * v).sum::<i64>() + k;
        match self {
            Self::Le(c, k) => dot(c, *k) <= 0,
            Self::Eq(c, k) => dot(c, *k) == 0,
            Self::Not(inner) => !inner.holds(values),
            Self::And(parts) => parts.iter().all(|part| part.holds(values)),
            Self::Or(parts) => parts.iter().any(|part| part.holds(values)),
            Self::Iff(a, b) => a.holds(values) == b.holds(values),
        }
    }

    fn build(&self, arena: &mut Arena, variables: &[Poly]) -> FormulaId {
        let dot = |c: &[i64], k: i64| {
            let mut out = Poly::int(k);
            for (c, v) in c.iter().zip(variables) {
                out = out.add(&v.scale(&Rational::from(*c)));
            }
            out
        };
        match self {
            Self::Le(c, k) => arena.le_zero(&dot(c, *k)),
            Self::Eq(c, k) => arena.eq_zero(&dot(c, *k)),
            Self::Not(inner) => {
                let inner = inner.build(arena, variables);
                arena.not(inner)
            }
            Self::And(parts) => {
                let parts = parts
                    .iter()
                    .map(|part| part.build(arena, variables))
                    .collect();
                arena.and(parts)
            }
            Self::Or(parts) => {
                let parts = parts
                    .iter()
                    .map(|part| part.build(arena, variables))
                    .collect();
                arena.or(parts)
            }
            Self::Iff(a, b) => {
                let a = a.build(arena, variables);
                let b = b.build(arena, variables);
                arena.iff(a, b)
            }
        }
    }
}

/// On bounded integer variables the verdict must be exactly what enumeration says.
#[test]
fn agrees_with_enumeration_on_bounded_integers() {
    const BOUND: i64 = 3;
    const VARIABLES: usize = 3;
    for seed in 0..400_u64 {
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0x5EED);
        let hypothesis = Shape::random(&mut rng, 3, VARIABLES);
        let goal = Shape::random(&mut rng, 3, VARIABLES);
        let mut valid = true;
        for x in -BOUND..=BOUND {
            for y in -BOUND..=BOUND {
                for z in -BOUND..=BOUND {
                    let values = [x, y, z];
                    valid &= !hypothesis.holds(&values) || goal.holds(&values);
                }
            }
        }
        let mut a = Arena::new();
        let variables: Vec<Poly> = ["x", "y", "z"]
            .iter()
            .map(|name| int(&mut a, name))
            .collect();
        let mut assumptions = vec![hypothesis.build(&mut a, &variables)];
        for variable in &variables {
            assumptions.push(a.le(&Poly::int(-BOUND), variable));
            assumptions.push(a.le(variable, &Poly::int(BOUND)));
        }
        let goal = goal.build(&mut a, &variables);
        if valid {
            proved(&mut a, assumptions, goal);
        } else {
            refuted(&mut a, assumptions, goal);
        }
    }
}

/// Lake writes module outputs in the project. A simultaneous formal build
/// must never race this test for an olean, or supply a cached certificate.
struct CertificateProject(std::path::PathBuf);

impl Drop for CertificateProject {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn copy_lean_modules(source: &Path, dest: &Path) -> std::io::Result<()> {
    std::fs::create_dir(dest)?;
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let path = entry.path();
        let copy = dest.join(entry.file_name());
        if kind.is_dir() {
            copy_lean_modules(&path, &copy)?;
        } else if kind.is_file() && path.extension().is_some_and(|ext| ext == "lean") {
            std::fs::copy(path, copy)?;
        }
    }
    Ok(())
}

fn certificate_project() -> CertificateProject {
    use std::fs::{self, DirBuilder};
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../formal/lean");
    let mut builder = DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    let temp = std::env::temp_dir();
    let pid = std::process::id();
    // Only take ownership of a directory we exclusively created.
    let project = (0_u32..)
        .find_map(|slot| {
            let root = temp.join(format!("kotodama-lean-{pid}-{slot}"));
            match builder.create(&root) {
                Ok(()) => Some(CertificateProject(root)),
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => None,
                Err(err) => panic!("cannot create Lean project: {err}"),
            }
        })
        .expect("available Lean project directory");
    for file in [
        "lean-toolchain",
        "lakefile.toml",
        "lake-manifest.json",
        "Kotodama.lean",
    ] {
        fs::copy(source.join(file), project.0.join(file)).expect("pinned Lean project inputs");
    }
    copy_lean_modules(&source.join("Kotodama"), &project.0.join("Kotodama"))
        .expect("Kotodama proof sources");
    project
}

#[test]
fn certificate_checks_have_private_lake_projects() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../formal/lean");
    let first = &certificate_project().0;
    let second = &certificate_project().0;
    assert_ne!(
        first.canonicalize().unwrap(),
        source.canonicalize().unwrap()
    );
    assert_ne!(
        first.canonicalize().unwrap(),
        second.canonicalize().unwrap()
    );
    for project in [first, second] {
        assert!(!project.join(".lake").exists());
        for file in [
            "lean-toolchain",
            "lakefile.toml",
            "lake-manifest.json",
            "Kotodama.lean",
            "Kotodama/Checker.lean",
            "Kotodama/StateRead/AccessLog.lean",
        ] {
            let path = project.join(file);
            assert_eq!(
                std::fs::read(&path).unwrap(),
                std::fs::read(source.join(file)).unwrap()
            );
            assert_ne!(
                path.canonicalize().unwrap(),
                source.join(file).canonicalize().unwrap()
            );
        }
    }
}

/// Lean's kernel accepts the exported certificate of every obligation above. Skipped when Lean is
/// not installed.
#[test]
fn lean_accepts_the_exported_certificates() {
    linear_arithmetic_over_both_sorts();
    integer_cuts_need_branching();
    savings_deposit_preserves_backing();
    savings_move_conserves_with_aliasing();
    nonnegative_maps_bound_their_entries();
    conditionals_and_joined_maps();
    universal_assumptions_and_goals();
    uninterpreted_functions_are_functions();
    products_and_division();
    agrees_with_enumeration_on_bounded_integers();
    let exports = EXPORTS.with_borrow_mut(std::mem::take);
    eprintln!("{} exported certificates", exports.len());
    assert!(exports.len() > 50);
    let project = &certificate_project().0;
    let lake = |arguments: &[&str]| {
        Command::new("lake")
            .args(arguments)
            .current_dir(project)
            .output()
    };
    if lake(&["--version"]).is_err_and(|err| err.kind() == std::io::ErrorKind::NotFound) {
        eprintln!("Lean is not installed; the exported certificates were not checked");
        return;
    }
    let built = lake(&["build", "Kotodama"]).expect("lake runs");
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stdout)
    );
    let check = |name: &str, text: &str| {
        let file = project.join(format!("kotodama_{name}.lean"));
        std::fs::write(&file, format!("{}{text}", lean::HEADER)).expect("temporary file");
        let checked = lake(&["env", "lean", file.to_str().expect("a path")]).expect("lake runs");
        let output = String::from_utf8_lossy(&checked.stdout).into_owned();
        (checked.status.success() && output.is_empty(), output)
    };
    let (accepted, output) = check("exports", &exports.concat());
    assert!(accepted, "{output}");

    // Without its assumptions the same certificate proves nothing.
    let mut arena = Arena::new();
    let x = int(&mut arena, "x");
    let obligation = Obligation {
        assumptions: vec![arena.lt(&x, &Poly::int(1))],
        goal: arena.le(&x, &Poly::int(2)),
    };
    let Verdict::Proved(certificate) = prove(&mut arena, &obligation, Limits::default()) else {
        panic!("expected a proof");
    };
    let invalid = Obligation {
        assumptions: Vec::new(),
        goal: obligation.goal,
    };
    let text = lean::export(&arena, "invalid", &invalid, &certificate);
    let (accepted, output) = check("invalid", &text);
    assert!(!accepted && output.contains("decide"), "{output}");
}
