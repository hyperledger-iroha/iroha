//! Certificates for invalid obligations. The kernel must reject every one of them.

use kotodama_verify::{
    kernel::{Certificate, Lemma, LemmaPoly, Obligation, check, instantiate},
    term::{Arena, FormulaId, Poly, Sort},
};

fn conflict(formula: FormulaId) -> Certificate {
    Certificate::Conflict { formula }
}

fn split(atom: FormulaId, yes: Certificate, no: Certificate) -> Certificate {
    Certificate::Split {
        atom,
        yes: Box::new(yes),
        no: Box::new(no),
    }
}

fn using(lemmas: Vec<Lemma>, certificate: Certificate) -> Certificate {
    lemmas
        .into_iter()
        .rev()
        .fold(certificate, |then, lemma| Certificate::Use {
            lemma,
            then: Box::new(then),
        })
}

fn instance(forall: FormulaId, value: &Poly) -> Lemma {
    Lemma::Instance {
        forall,
        with: vec![LemmaPoly::from(value)],
    }
}

/// `forall k. not (forall k. k <= 0)` is true, and its instance `k := 0` is not `false`: the inner
/// quantifier binds its own `k`.
#[test]
fn instances_do_not_reach_under_a_quantifier_of_the_same_variable() {
    let mut arena = Arena::new();
    let k = arena.bound(Sort::Int);
    let small = arena.le(&Poly::term(k), &Poly::zero());
    let inner = arena.forall(vec![k], small);
    let not_inner = arena.not(inner);
    let outer = arena.forall(vec![k], not_inner);
    let obligation = Obligation {
        assumptions: vec![outer],
        goal: arena.falsity(),
    };
    let not_outer = arena.not(outer);
    let certificate = using(
        vec![instance(outer, &Poly::zero())],
        split(outer, conflict(not_outer), conflict(outer)),
    );
    assert!(check(&mut arena, &obligation, &certificate).is_err());
}

/// Every variable of the obligation is bound by exactly one quantifier, yet instantiating the
/// outer one copies the inner quantifier into a value. The copy must stay closed when the inner
/// quantifier is instantiated afterwards.
#[test]
fn instances_do_not_rewrite_closed_values() {
    let mut arena = Arena::new();
    let i = arena.bound(Sort::Int);
    let j = arena.bound(Sort::Int);
    // R(i, j) is (j <= 7 and i = 3) or i = 0.
    let small = arena.le(&Poly::term(j), &Poly::int(7));
    let three = arena.eq(&Poly::term(i), &Poly::int(3));
    let zero = arena.eq(&Poly::term(i), &Poly::zero());
    let left = arena.and(vec![small, three]);
    let relation = arena.or(vec![left, zero]);
    let all_j = arena.forall(vec![j], relation);
    // forall i. (i /= 0 or forall j. R(i, j)) and q(if forall j. R(i, j) then 1 else 0)
    let q = arena.predicate("q");
    let indicator = arena.ite(all_j, Poly::int(1), Poly::zero());
    let holds = arena.pred(q, vec![indicator]);
    let nonzero = arena.not(zero);
    let guarded = arena.or(vec![nonzero, all_j]);
    let body = arena.and(vec![guarded, holds]);
    let all = arena.forall(vec![i], body);
    let obligation = Obligation {
        assumptions: vec![all],
        goal: arena.falsity(),
    };

    // The instance i := 3 contains t = (if forall j. j <= 7 then 1 else 0), whose value is 0.
    let at_three = instance(all, &Poly::int(3));
    let all_small = arena.forall(vec![j], small);
    let t = arena.ite(all_small, Poly::int(1), Poly::zero());
    let definition = Lemma::Ite {
        term: t.as_term().expect("a conditional term"),
    };
    // The instance i := t contains forall j. R(t, j), which is true because t is 0.
    let at_t = instance(all, &t);
    let t_zero = arena.eq(&t, &Poly::zero());
    let t_three = arena.eq(&t, &Poly::int(3));
    let left = arena.and(vec![small, t_three]);
    let relation = arena.or(vec![left, t_zero]);
    let all_j = arena.forall(vec![j], relation);
    // Its instance j := 5 is t = 3 or t = 0. Rewriting the condition of t to 5 <= 7 makes t
    // one and the instance false.
    let at_five = instance(all_j, &Poly::int(5));
    let at_nine = instance(all_small, &Poly::int(9));
    let mut formula = |lemma: &Lemma| instantiate(&mut arena, lemma).expect("a valid instance");
    let from_t = formula(&at_t);
    let from_five = formula(&at_five);
    let from_definition = formula(&definition);
    let from_nine = formula(&at_nine);
    let kept = arena.or(vec![t_three, t_zero]);
    let expected = arena.implies(all_j, kept);
    assert_eq!(from_five, expected);
    let refutation = split(
        all,
        split(
            all_small,
            conflict(from_nine),
            split(
                t_zero,
                split(all_j, conflict(from_five), conflict(from_t)),
                conflict(from_definition),
            ),
        ),
        conflict(all),
    );
    let certificate = using(
        vec![at_three, at_t, at_five, definition, at_nine],
        refutation,
    );
    assert!(check(&mut arena, &obligation, &certificate).is_err());
}

/// Only bound variables can be quantified. Quantifying a free constant would let an instance
/// capture it.
#[test]
fn free_constants_cannot_be_quantified() {
    let mut arena = Arena::new();
    let x = arena.var("x", Sort::Int);
    let j = arena.bound(Sort::Int);
    // forall j. not (forall x. x = j) is true; the instance j := x would say not (forall x. true).
    let same = arena.eq(&Poly::term(x), &Poly::term(j));
    let inner = arena.forall(vec![x], same);
    let not_inner = arena.not(inner);
    let outer = arena.forall(vec![j], not_inner);
    let obligation = Obligation {
        assumptions: vec![outer],
        goal: arena.falsity(),
    };
    let not_outer = arena.not(outer);
    let certificate = using(
        vec![instance(outer, &Poly::term(x))],
        split(outer, conflict(not_outer), conflict(outer)),
    );
    assert!(check(&mut arena, &obligation, &certificate).is_err());
}
