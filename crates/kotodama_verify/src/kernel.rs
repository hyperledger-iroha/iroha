//! The certificate checker.
//!
//! This module and the normal forms of [`crate::term`] are the trusted part of verification. An
//! [`Obligation`] is valid when its assumptions imply its goal in every model; [`check`] accepts a
//! [`Certificate`] only if it refutes the assumptions together with the negated goal.
//!
//! A model assigns an integer or rational to every free constant and opaque application, a finitely
//! supported map to every map constant, and a truth value to every propositional constant and
//! predicate application, such that opaque symbols are functions of their arguments, integer
//! objects are integers and nonnegative maps have no negative value.

use crate::{
    rational::Rational,
    term::{Arena, FormulaId, FormulaNode, MapId, MapNode, Poly, Sort, TermId, TermNode},
};
use std::collections::{BTreeMap, BTreeSet};

/// Assumptions and the goal they must imply.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Obligation {
    /// Assumptions.
    pub assumptions: Vec<FormulaId>,
    /// Goal.
    pub goal: FormulaId,
}

/// One instance of a valid axiom schema.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Lemma {
    /// `p < 0`, `p = 0` or `-p < 0`, for the polynomial of an equality atom.
    Trichotomy {
        /// Equality atom.
        atom: FormulaId,
    },
    /// A conditional value equals the branch its condition selects.
    Ite {
        /// Conditional term.
        term: TermId,
    },
    /// Equal arguments give equal applications (or equal lookups in one map).
    Congruence {
        /// First application.
        left: TermId,
        /// Second application.
        right: TermId,
    },
    /// Equal arguments give equivalent predicate applications.
    PredicateCongruence {
        /// First application.
        left: FormulaId,
        /// Second application.
        right: FormulaId,
    },
    /// A lookup in an updated or conditional map.
    Select {
        /// Lookup term.
        term: TermId,
    },
    /// The sum of an updated or conditional map.
    Sum {
        /// Sum term.
        term: TermId,
    },
    /// Lookups at distinct keys of a nonnegative map add up to at most its sum.
    SumBound {
        /// Map constant.
        map: MapId,
        /// Lookup terms of that map.
        selects: Vec<TermId>,
    },
    /// The product of two terms with known signs has the corresponding sign.
    Product {
        /// Atom whose constraint is the first factor.
        left: FormulaId,
        /// Truth of the first atom.
        left_holds: bool,
        /// Atom whose constraint is the second factor.
        right: FormulaId,
        /// Truth of the second atom.
        right_holds: bool,
    },
    /// Multiplying an equation by a term gives an equation.
    EqualProduct {
        /// Equality atom.
        atom: FormulaId,
        /// Factor.
        factor: LemmaPoly,
    },
    /// Definition of truncated division and its remainder.
    Division {
        /// Quotient or remainder term.
        term: TermId,
    },
    /// A universal formula holds at given ground values.
    Instance {
        /// Universal formula.
        forall: FormulaId,
        /// One value per bound variable.
        with: Vec<LemmaPoly>,
    },
    /// A universal formula that fails, fails at its witness.
    Witness {
        /// Universal formula.
        forall: FormulaId,
    },
}

/// Ground polynomial carried by a [`Lemma`], as its monomials and constant.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LemmaPoly {
    /// Monomials with coefficients.
    pub monomials: Vec<(Vec<TermId>, Rational)>,
    /// Constant.
    pub constant: Rational,
}

impl From<&Poly> for LemmaPoly {
    fn from(poly: &Poly) -> Self {
        Self {
            monomials: poly
                .monomials()
                .map(|(monomial, value)| (monomial.clone(), value.clone()))
                .collect(),
            constant: poly.constant_part().clone(),
        }
    }
}

impl LemmaPoly {
    /// The polynomial.
    #[must_use]
    pub fn to_poly(&self) -> Poly {
        let mut out = Poly::constant(self.constant.clone());
        for (monomial, value) in &self.monomials {
            let mut product = Poly::constant(value.clone());
            for term in monomial {
                product = product.mul(&Poly::term(*term));
            }
            out = out.add(&product);
        }
        out
    }
}

/// A refutation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Certificate {
    /// Case distinction on an atom.
    Split {
        /// Atom.
        atom: FormulaId,
        /// Refutation when it holds.
        yes: Box<Certificate>,
        /// Refutation when it does not.
        no: Box<Certificate>,
    },
    /// Use one axiom instance.
    Use {
        /// Instance.
        lemma: Lemma,
        /// Refutation that may use it.
        then: Box<Certificate>,
    },
    /// A formula in scope is false under the decided atoms.
    Conflict {
        /// The formula: an assumption, the negated goal or a used instance.
        formula: FormulaId,
    },
    /// Decided linear atoms are contradictory.
    Farkas {
        /// Atoms with their multipliers.
        combination: Vec<(FormulaId, Rational)>,
    },
}

impl Certificate {
    /// Number of nodes.
    #[must_use]
    pub fn nodes(&self) -> usize {
        match self {
            Self::Split { yes, no, .. } => 1 + yes.nodes() + no.nodes(),
            Self::Use { then, .. } => 1 + then.nodes(),
            Self::Conflict { .. } | Self::Farkas { .. } => 1,
        }
    }
}

/// Why a certificate was rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rejection {
    /// An assumption or the goal has an unbound variable.
    NotClosed,
    /// A lemma's parameters do not fit its schema.
    BadLemma(&'static str),
    /// A split on something that is not an atom.
    NotAnAtom,
    /// A conflict names a formula that is not in scope.
    OutOfScope,
    /// A conflict formula is not false under the decided atoms.
    NotFalse,
    /// A combination uses an undecided or nonlinear-sign atom.
    BadMultiplier,
    /// A combination is not contradictory.
    NotContradictory,
}

impl core::fmt::Display for Rejection {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::NotClosed => f.write_str("the obligation has an unbound variable"),
            Self::BadLemma(reason) => write!(f, "invalid axiom instance: {reason}"),
            Self::NotAnAtom => f.write_str("a case distinction needs an atom"),
            Self::OutOfScope => f.write_str("a conflict names a formula that is not in scope"),
            Self::NotFalse => f.write_str("a conflict formula is not false"),
            Self::BadMultiplier => f.write_str("a linear combination has an invalid multiplier"),
            Self::NotContradictory => f.write_str("a linear combination is not contradictory"),
        }
    }
}

impl std::error::Error for Rejection {}

/// Decided atoms.
pub type Decisions = BTreeMap<FormulaId, bool>;

/// Whether the formula is an atom.
#[must_use]
pub fn is_atom(arena: &Arena, formula: FormulaId) -> bool {
    matches!(
        arena.formula(formula),
        FormulaNode::Le(_)
            | FormulaNode::Eq(_)
            | FormulaNode::Bool(_)
            | FormulaNode::Pred { .. }
            | FormulaNode::Forall { .. }
    )
}

/// Truth of a formula under the decided atoms, if they determine it.
#[must_use]
pub fn evaluate(arena: &Arena, decisions: &Decisions, formula: FormulaId) -> Option<bool> {
    match arena.formula(formula) {
        FormulaNode::True => Some(true),
        FormulaNode::False => Some(false),
        FormulaNode::Not(inner) => evaluate(arena, decisions, *inner).map(|value| !value),
        FormulaNode::And(parts) => junction(arena, decisions, parts, false),
        FormulaNode::Or(parts) => junction(arena, decisions, parts, true),
        FormulaNode::Iff(a, b) => {
            let a = evaluate(arena, decisions, *a)?;
            let b = evaluate(arena, decisions, *b)?;
            Some(a == b)
        }
        FormulaNode::Le(_)
        | FormulaNode::Eq(_)
        | FormulaNode::Bool(_)
        | FormulaNode::Pred { .. }
        | FormulaNode::Forall { .. } => decisions.get(&formula).copied(),
    }
}

fn junction(
    arena: &Arena,
    decisions: &Decisions,
    parts: &[FormulaId],
    dominant: bool,
) -> Option<bool> {
    let mut complete = true;
    for part in parts {
        match evaluate(arena, decisions, *part) {
            Some(value) if value == dominant => return Some(dominant),
            Some(_) => {}
            None => complete = false,
        }
    }
    complete.then_some(!dominant)
}

/// A linear constraint: `poly <= 0`, `poly < 0` or `poly = 0`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Constraint {
    /// Left-hand side.
    pub poly: Poly,
    /// Strict inequality.
    pub strict: bool,
    /// Equality.
    pub equality: bool,
}

/// The constraint a decided atom states, if it states one.
#[must_use]
pub fn constraint(arena: &Arena, atom: FormulaId, holds: bool) -> Option<Constraint> {
    match (arena.formula(atom), holds) {
        (FormulaNode::Le(poly), true) => Some(Constraint {
            poly: poly.clone(),
            strict: false,
            equality: false,
        }),
        (FormulaNode::Le(poly), false) => {
            // not (p <= 0) is -p < 0, and over the integers -p + 1 <= 0.
            let reverse = poly.neg();
            if arena.integer_valued(poly) {
                Some(Constraint {
                    poly: reverse.add(&Poly::int(1)),
                    strict: false,
                    equality: false,
                })
            } else {
                Some(Constraint {
                    poly: reverse,
                    strict: true,
                    equality: false,
                })
            }
        }
        (FormulaNode::Eq(poly), true) => Some(Constraint {
            poly: poly.clone(),
            strict: false,
            equality: true,
        }),
        _ => None,
    }
}

/// Build the formula of an axiom instance, or explain why the parameters do not fit.
///
/// # Errors
/// Returns the reason when the parameters do not fit the schema.
pub fn instantiate(arena: &mut Arena, lemma: &Lemma) -> Result<FormulaId, &'static str> {
    match lemma {
        Lemma::Trichotomy { atom } => {
            let FormulaNode::Eq(poly) = arena.formula(*atom).clone() else {
                return Err("trichotomy needs an equality atom");
            };
            let below = arena.lt_zero(&poly);
            let above = arena.lt_zero(&poly.neg());
            Ok(arena.or(vec![below, *atom, above]))
        }
        Lemma::Ite { term } => {
            let TermNode::Ite {
                cond, then, els, ..
            } = arena.term(*term).clone()
            else {
                return Err("not a conditional term");
            };
            let value = Poly::term(*term);
            let first = arena.eq(&value, &then);
            let second = arena.eq(&value, &els);
            Ok(arena.ite_formula(cond, first, second))
        }
        Lemma::Congruence { left, right } => congruence(arena, *left, *right),
        Lemma::PredicateCongruence { left, right } => {
            let (
                FormulaNode::Pred { predicate, args },
                FormulaNode::Pred {
                    predicate: other,
                    args: other_args,
                },
            ) = (arena.formula(*left).clone(), arena.formula(*right).clone())
            else {
                return Err("not predicate applications");
            };
            if predicate != other || args.len() != other_args.len() {
                return Err("different predicates");
            }
            let same = arena.eq_tuple(&args, &other_args);
            let equivalent = arena.iff(*left, *right);
            Ok(arena.implies(same, equivalent))
        }
        Lemma::Select { term } => select(arena, *term),
        Lemma::Sum { term } => sum(arena, *term),
        Lemma::SumBound { map, selects } => sum_bound(arena, *map, selects),
        Lemma::Product {
            left,
            left_holds,
            right,
            right_holds,
        } => {
            let (Some(a), Some(b)) = (
                constraint(arena, *left, *left_holds),
                constraint(arena, *right, *right_holds),
            ) else {
                return Err("a factor is not a linear constraint");
            };
            // a <= 0 and b <= 0 imply a * b >= 0 (equalities included).
            let product = a.poly.mul(&b.poly);
            let nonnegative = arena.le_zero(&product.neg());
            let a = arena.le_zero(&a.poly);
            let b = arena.le_zero(&b.poly);
            let both = arena.and(vec![a, b]);
            Ok(arena.implies(both, nonnegative))
        }
        Lemma::EqualProduct { atom, factor } => {
            let FormulaNode::Eq(poly) = arena.formula(*atom).clone() else {
                return Err("not an equality atom");
            };
            let factor = factor.to_poly();
            if !arena.is_ground(&factor) {
                return Err("the factor mentions a bound variable");
            }
            let product = arena.eq_zero(&poly.mul(&factor));
            Ok(arena.implies(*atom, product))
        }
        Lemma::Division { term } => division(arena, *term),
        Lemma::Instance { forall, with } => {
            let FormulaNode::Forall { bound, body } = arena.formula(*forall).clone() else {
                return Err("not a universal formula");
            };
            if bound.len() != with.len() {
                return Err("wrong number of values");
            }
            let mut map = BTreeMap::new();
            for (variable, value) in bound.iter().zip(with) {
                let value = value.to_poly();
                if !arena.is_ground(&value) {
                    return Err("a value mentions a bound variable");
                }
                if arena.sort(*variable) == Sort::Int && !arena.integer_valued(&value) {
                    return Err("an integer variable needs an integer value");
                }
                map.insert(*variable, value);
            }
            let instance = arena.substitute(body, &map);
            Ok(arena.implies(*forall, instance))
        }
        Lemma::Witness { forall } => {
            let FormulaNode::Forall { bound, body } = arena.formula(*forall).clone() else {
                return Err("not a universal formula");
            };
            if !arena.check_closed(*forall) {
                return Err("the universal formula is not closed");
            }
            let mut map = BTreeMap::new();
            for (position, variable) in bound.iter().enumerate() {
                let position = u32::try_from(position).map_err(|_| "too many variables")?;
                let sort = arena.sort(*variable);
                let witness = arena.witness(*forall, position, sort);
                map.insert(*variable, Poly::term(witness));
            }
            let instance = arena.substitute(body, &map);
            // If the body holds at its witness, it holds everywhere.
            Ok(arena.implies(instance, *forall))
        }
    }
}

fn congruence(arena: &mut Arena, left: TermId, right: TermId) -> Result<FormulaId, &'static str> {
    let same = match (arena.term(left).clone(), arena.term(right).clone()) {
        (
            TermNode::App { function, args },
            TermNode::App {
                function: other,
                args: other_args,
            },
        ) if function == other && args.len() == other_args.len() => {
            arena.eq_tuple(&args, &other_args)
        }
        (
            TermNode::Select { map, key },
            TermNode::Select {
                map: other,
                key: other_key,
            },
        ) if map == other && key.len() == other_key.len() => arena.eq_tuple(&key, &other_key),
        _ => return Err("not two applications of one symbol"),
    };
    let equal = arena.eq(&Poly::term(left), &Poly::term(right));
    Ok(arena.implies(same, equal))
}

fn select(arena: &mut Arena, term: TermId) -> Result<FormulaId, &'static str> {
    let TermNode::Select { map, key } = arena.term(term).clone() else {
        return Err("not a lookup");
    };
    let value = Poly::term(term);
    match arena.map(map).clone() {
        MapNode::Store {
            map: base,
            key: stored,
            value: new,
        } => {
            if stored.len() != key.len() {
                return Err("key arity differs");
            }
            let same = arena.eq_tuple(&stored, &key);
            let here = arena.eq(&value, &new);
            let old = arena.select(base, key);
            let there = arena.eq(&value, &old);
            Ok(arena.ite_formula(same, here, there))
        }
        MapNode::Ite { cond, then, els } => {
            let first = arena.select(then, key.clone());
            let second = arena.select(els, key);
            let first = arena.eq(&value, &first);
            let second = arena.eq(&value, &second);
            Ok(arena.ite_formula(cond, first, second))
        }
        MapNode::Empty { .. } => Ok(arena.eq_zero(&value)),
        MapNode::Var {
            nonnegative: true, ..
        } => Ok(arena.le_zero(&value.neg())),
        MapNode::Var { .. } => Err("nothing is known about a map constant"),
    }
}

fn sum(arena: &mut Arena, term: TermId) -> Result<FormulaId, &'static str> {
    let TermNode::Sum { map } = arena.term(term).clone() else {
        return Err("not a sum");
    };
    let value = Poly::term(term);
    match arena.map(map).clone() {
        MapNode::Store {
            map: base,
            key,
            value: new,
        } => {
            let old = arena.select(base, key);
            let total = arena.sum(base);
            Ok(arena.eq(&value, &total.sub(&old).add(&new)))
        }
        MapNode::Ite { cond, then, els } => {
            let first = arena.sum(then);
            let second = arena.sum(els);
            let first = arena.eq(&value, &first);
            let second = arena.eq(&value, &second);
            Ok(arena.ite_formula(cond, first, second))
        }
        MapNode::Empty { .. } => Ok(arena.eq_zero(&value)),
        MapNode::Var {
            nonnegative: true, ..
        } => Ok(arena.le_zero(&value.neg())),
        MapNode::Var { .. } => Err("nothing is known about a map constant"),
    }
}

fn sum_bound(arena: &mut Arena, map: MapId, selects: &[TermId]) -> Result<FormulaId, &'static str> {
    if !matches!(
        arena.map(map),
        MapNode::Var {
            nonnegative: true,
            ..
        }
    ) {
        return Err("the map is not known to be nonnegative");
    }
    let mut keys = Vec::with_capacity(selects.len());
    let mut total = Poly::zero();
    for select in selects {
        match arena.term(*select).clone() {
            TermNode::Select { map: of, key } if of == map => keys.push(key),
            _ => return Err("not a lookup in the map"),
        }
        total = total.add(&Poly::term(*select));
    }
    let mut cases = Vec::new();
    for (index, left) in keys.iter().enumerate() {
        for right in &keys[index + 1..] {
            if left.len() != right.len() {
                return Err("key arity differs");
            }
            cases.push(arena.eq_tuple(left, right));
        }
    }
    let sum = arena.sum(map);
    cases.push(arena.le(&total, &sum));
    Ok(arena.or(cases))
}

fn division(arena: &mut Arena, term: TermId) -> Result<FormulaId, &'static str> {
    let (TermNode::Div { left, right } | TermNode::Rem { left, right }) = arena.term(term).clone()
    else {
        return Err("not a quotient or remainder");
    };
    if !arena.integer_valued(&left) || !arena.integer_valued(&right) {
        return Err("truncated division is over integers");
    }
    let quotient = Poly::term(arena.div(left.clone(), right.clone()));
    let remainder = Poly::term(arena.rem(left.clone(), right.clone()));
    let zero = Poly::zero();
    let by_zero = arena.eq_zero(&right);
    let identity = arena.eq(&left, &quotient.mul(&right).add(&remainder));
    let dividend_nonneg = arena.le(&zero, &left);
    let remainder_nonneg = arena.le(&zero, &remainder);
    let up = arena.and(vec![dividend_nonneg, remainder_nonneg]);
    let dividend_nonpos = arena.le_zero(&left);
    let remainder_nonpos = arena.le_zero(&remainder);
    let down = arena.and(vec![dividend_nonpos, remainder_nonpos]);
    let sign = arena.or(vec![up, down]);
    let positive = arena.lt(&zero, &right);
    let a = arena.lt(&remainder, &right);
    let b = arena.lt(&remainder.neg(), &right);
    let inside = arena.and(vec![a, b]);
    let for_positive = arena.implies(positive, inside);
    let negative = arena.lt_zero(&right);
    let a = arena.lt(&remainder, &right.neg());
    let b = arena.lt(&remainder.neg(), &right.neg());
    let inside = arena.and(vec![a, b]);
    let for_negative = arena.implies(negative, inside);
    let defined = arena.and(vec![identity, sign, for_positive, for_negative]);
    Ok(arena.or(vec![by_zero, defined]))
}

/// Check that a certificate proves an obligation.
///
/// # Errors
/// Returns the first defect found.
pub fn check(
    arena: &mut Arena,
    obligation: &Obligation,
    certificate: &Certificate,
) -> Result<(), Rejection> {
    let mut scope = BTreeSet::new();
    for formula in obligation
        .assumptions
        .iter()
        .chain(core::iter::once(&obligation.goal))
    {
        if !arena.check_closed(*formula) {
            return Err(Rejection::NotClosed);
        }
    }
    scope.extend(obligation.assumptions.iter().copied());
    scope.insert(arena.not(obligation.goal));
    let mut decisions = Decisions::new();
    check_node(arena, &mut scope, &mut decisions, certificate)
}

fn check_node(
    arena: &mut Arena,
    scope: &mut BTreeSet<FormulaId>,
    decisions: &mut Decisions,
    certificate: &Certificate,
) -> Result<(), Rejection> {
    match certificate {
        Certificate::Split { atom, yes, no } => {
            if !is_atom(arena, *atom) || !arena.check_closed(*atom) {
                return Err(Rejection::NotAnAtom);
            }
            let previous = decisions.insert(*atom, true);
            if previous.is_some() {
                // Deciding an atom twice could contradict the first decision.
                return Err(Rejection::NotAnAtom);
            }
            check_node(arena, scope, decisions, yes)?;
            decisions.insert(*atom, false);
            check_node(arena, scope, decisions, no)?;
            decisions.remove(atom);
            Ok(())
        }
        Certificate::Use { lemma, then } => {
            let formula = instantiate(arena, lemma).map_err(Rejection::BadLemma)?;
            if !arena.check_closed(formula) {
                return Err(Rejection::NotClosed);
            }
            let added = scope.insert(formula);
            check_node(arena, scope, decisions, then)?;
            if added {
                scope.remove(&formula);
            }
            Ok(())
        }
        Certificate::Conflict { formula } => {
            if !scope.contains(formula) {
                return Err(Rejection::OutOfScope);
            }
            if evaluate(arena, decisions, *formula) == Some(false) {
                Ok(())
            } else {
                Err(Rejection::NotFalse)
            }
        }
        Certificate::Farkas { combination } => {
            let mut total = Poly::zero();
            let mut strict = false;
            for (atom, multiplier) in combination {
                let holds = *decisions.get(atom).ok_or(Rejection::BadMultiplier)?;
                let constraint = constraint(arena, *atom, holds).ok_or(Rejection::BadMultiplier)?;
                if !constraint.equality {
                    if multiplier.is_negative() {
                        return Err(Rejection::BadMultiplier);
                    }
                    strict |= constraint.strict && multiplier.is_positive();
                }
                total = total.add(&constraint.poly.scale(multiplier));
            }
            match total.as_constant() {
                Some(value) if value.is_positive() || (value.is_zero() && strict) => Ok(()),
                _ => Err(Rejection::NotContradictory),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[expect(
        clippy::unnecessary_box_returns,
        reason = "certificate children are boxed"
    )]
    fn conflict(formula: FormulaId) -> Box<Certificate> {
        Box::new(Certificate::Conflict { formula })
    }

    #[test]
    fn farkas_refutes_contradictory_bounds() {
        let mut a = Arena::new();
        let x = Poly::term(a.var("x", Sort::Rat));
        // x < 1 implies x <= 1
        let assumption = a.lt(&x, &Poly::int(1));
        let goal = a.le(&x, &Poly::int(1));
        let obligation = Obligation {
            assumptions: vec![assumption],
            goal,
        };
        let one_le_x = a.le(&Poly::int(1), &x);
        let negated = a.not(goal);
        let certificate = Certificate::Split {
            atom: one_le_x,
            yes: conflict(assumption),
            no: Box::new(Certificate::Split {
                atom: goal,
                yes: conflict(negated),
                no: Box::new(Certificate::Farkas {
                    combination: vec![(one_le_x, Rational::one()), (goal, Rational::one())],
                }),
            }),
        };
        assert_eq!(check(&mut a, &obligation, &certificate), Ok(()));
        // The same certificate does not prove the strict converse.
        let wrong = Obligation {
            assumptions: vec![goal],
            goal: assumption,
        };
        assert!(check(&mut a, &wrong, &certificate).is_err());
    }

    #[test]
    fn rejects_negative_multipliers_and_undecided_atoms() {
        let mut a = Arena::new();
        let x = Poly::term(a.var("x", Sort::Rat));
        let atom = a.le(&x, &Poly::int(0));
        let obligation = Obligation {
            assumptions: vec![atom],
            goal: a.falsity(),
        };
        let undecided = Certificate::Farkas {
            combination: vec![(atom, Rational::one())],
        };
        assert_eq!(
            check(&mut a, &obligation, &undecided),
            Err(Rejection::BadMultiplier)
        );
        let negative = Certificate::Split {
            atom,
            yes: Box::new(Certificate::Farkas {
                combination: vec![(atom, Rational::from(-1))],
            }),
            no: conflict(atom),
        };
        assert_eq!(
            check(&mut a, &obligation, &negative),
            Err(Rejection::BadMultiplier)
        );
    }

    #[test]
    fn rejects_repeated_splits_and_foreign_formulas() {
        let mut a = Arena::new();
        let p = a.bool_var("p");
        let q = a.bool_var("q");
        let obligation = Obligation {
            assumptions: vec![p],
            goal: q,
        };
        let twice = Certificate::Split {
            atom: p,
            yes: Box::new(Certificate::Split {
                atom: p,
                yes: conflict(q),
                no: conflict(p),
            }),
            no: conflict(p),
        };
        assert!(check(&mut a, &obligation, &twice).is_err());
        assert_eq!(
            check(&mut a, &obligation, &conflict(q)),
            Err(Rejection::OutOfScope)
        );
    }

    #[test]
    fn instances_must_be_ground_and_sorted() {
        let mut a = Arena::new();
        let k = a.bound(Sort::Int);
        let f = a.predicate("f");
        let body = a.pred(f, vec![Poly::term(k)]);
        let all = a.forall(vec![k], body);
        let half = LemmaPoly::from(&Poly::constant(
            Rational::parse("1/2").expect("rational literal"),
        ));
        assert!(
            instantiate(
                &mut a,
                &Lemma::Instance {
                    forall: all,
                    with: vec![half],
                },
            )
            .is_err()
        );
        let other = a.bound(Sort::Int);
        assert!(
            instantiate(
                &mut a,
                &Lemma::Instance {
                    forall: all,
                    with: vec![LemmaPoly::from(&Poly::term(other))],
                },
            )
            .is_err()
        );
        assert!(
            instantiate(
                &mut a,
                &Lemma::Instance {
                    forall: all,
                    with: vec![LemmaPoly::from(&Poly::int(3))],
                },
            )
            .is_ok()
        );
    }

    #[test]
    fn sum_bound_requires_a_nonnegative_map() {
        let mut a = Arena::new();
        let signed = a.map_var("m", Sort::Rat, false);
        assert!(
            instantiate(
                &mut a,
                &Lemma::SumBound {
                    map: signed,
                    selects: vec![],
                },
            )
            .is_err()
        );
        let nonneg = a.map_var("n", Sort::Rat, true);
        let formula = instantiate(
            &mut a,
            &Lemma::SumBound {
                map: nonneg,
                selects: vec![],
            },
        )
        .expect("valid instance");
        let sum = a.sum(nonneg);
        let expected = a.le(&Poly::zero(), &sum);
        assert_eq!(formula, expected);
    }
}
