//! Candidate counterexamples and their evaluation.

use crate::{
    kernel::{Decisions, Obligation},
    rational::Rational,
    term::{
        Arena, FormulaId, FormulaNode, MapId, MapNode, Monomial, Poly, Sort, SymbolId, TermId,
        TermNode,
    },
};
use num_bigint::BigInt;
use std::collections::{BTreeMap, BTreeSet};

/// Contents of one finite map: explicit entries, zero elsewhere, plus a remainder held by keys
/// that nothing mentions.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FiniteMap {
    /// Values at mentioned keys.
    pub entries: BTreeMap<Vec<Rational>, Rational>,
    /// Sum of the values at unmentioned keys.
    pub elsewhere: Rational0,
}

/// A rational that defaults to zero.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rational0(pub Rational);

impl Default for Rational0 {
    fn default() -> Self {
        Self(Rational::zero())
    }
}

/// A finite interpretation of the free symbols.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Model {
    /// Free constants.
    pub constants: BTreeMap<TermId, Rational>,
    /// Map constants.
    pub maps: BTreeMap<MapId, FiniteMap>,
    /// Function tables.
    pub functions: BTreeMap<(u32, Vec<Rational>), Rational>,
    /// Predicate tables.
    pub predicates: BTreeMap<(u32, Vec<Rational>), bool>,
    /// Propositional constants.
    pub booleans: BTreeMap<FormulaId, bool>,
}

impl Model {
    /// Read the interpretation a saturated search branch describes.
    pub(crate) fn from_search(
        arena: &Arena,
        decisions: &Decisions,
        monomials: &BTreeMap<Monomial, Rational>,
        terms: &BTreeSet<TermId>,
    ) -> Self {
        let term_value = |term: TermId| {
            monomials
                .get(&vec![term])
                .cloned()
                .unwrap_or_else(Rational::zero)
        };
        let poly_value = |poly: &Poly| {
            let mut out = poly.constant_part().clone();
            for (monomial, coefficient) in poly.monomials() {
                let mut product = Rational::one();
                for term in monomial {
                    product = &product * &term_value(*term);
                }
                out += &(&product * coefficient);
            }
            out
        };
        let mut model = Self::default();
        let mut sums = BTreeMap::new();
        for term in terms {
            let value = term_value(*term);
            match arena.term(*term) {
                TermNode::Var { .. } => {
                    model.constants.insert(*term, value);
                }
                TermNode::App { function, args } => {
                    let args = args.iter().map(poly_value).collect();
                    model.functions.insert((function.0, args), value);
                }
                TermNode::Select { map, key } if matches!(arena.map(*map), MapNode::Var { .. }) => {
                    let key = key.iter().map(poly_value).collect();
                    model
                        .maps
                        .entry(*map)
                        .or_default()
                        .entries
                        .insert(key, value);
                }
                TermNode::Sum { map } if matches!(arena.map(*map), MapNode::Var { .. }) => {
                    sums.insert(*map, value);
                }
                _ => {}
            }
        }
        for (map, sum) in sums {
            let contents = model.maps.entry(map).or_default();
            let mut total = Rational::zero();
            for value in contents.entries.values() {
                total += value;
            }
            contents.elsewhere = Rational0(&sum - &total);
        }
        for (atom, value) in decisions {
            match arena.formula(*atom) {
                FormulaNode::Bool(_) => {
                    model.booleans.insert(*atom, *value);
                }
                FormulaNode::Pred { predicate, args } => {
                    let args = args.iter().map(poly_value).collect();
                    model.predicates.insert((predicate.0, args), *value);
                }
                _ => {}
            }
        }
        model
    }

    /// Whether the interpretation makes every assumption true and the goal false. Quantified
    /// formulas cannot be evaluated over a finite interpretation and make this fail.
    #[must_use]
    pub fn refutes(&self, arena: &Arena, obligation: &Obligation) -> bool {
        let mut evaluator = Evaluator::new(self, arena);
        evaluator.admissible()
            && obligation
                .assumptions
                .iter()
                .all(|assumption| evaluator.formula(*assumption) == Some(true))
            && evaluator.formula(obligation.goal) == Some(false)
    }

    /// Uninterpreted functions the interpretation gives values at some arguments.
    pub fn applied_functions<'a>(&'a self, arena: &'a Arena) -> impl Iterator<Item = &'a str> {
        self.functions
            .keys()
            .filter(|(_, args)| !args.is_empty())
            .map(|(function, _)| arena.symbol(SymbolId(*function)).name.as_str())
    }

    /// Uninterpreted predicates the interpretation gives a truth value at some arguments.
    pub fn applied_predicates<'a>(
        &'a self,
        arena: &'a Arena,
    ) -> impl Iterator<Item = (&'a str, &'a [Rational], bool)> {
        self.predicates.iter().map(|((predicate, args), holds)| {
            let name = arena.symbol(SymbolId(*predicate)).name.as_str();
            (name, args.as_slice(), *holds)
        })
    }

    /// Value of a polynomial, if the interpretation determines it.
    #[must_use]
    pub fn value(&self, arena: &Arena, poly: &Poly) -> Option<Rational> {
        Evaluator::new(self, arena).poly(poly)
    }
}

struct Evaluator<'a> {
    model: &'a Model,
    arena: &'a Arena,
    // Return paths share guards across branches. Visiting every occurrence
    // recursively can take exponential time in the number of distinct guards.
    formulas: BTreeMap<FormulaId, Option<bool>>,
}

impl<'a> Evaluator<'a> {
    /// A formula's interpretation is local to this immutable model and arena.
    fn new(model: &'a Model, arena: &'a Arena) -> Self {
        Self {
            model,
            arena,
            formulas: BTreeMap::new(),
        }
    }

    /// Sorts and nonnegativity.
    fn admissible(&self) -> bool {
        let constants = self
            .model
            .constants
            .iter()
            .all(|(term, value)| self.arena.sort(*term) == Sort::Rat || value.is_integer());
        let maps = self.model.maps.iter().all(|(map, contents)| {
            let integral = self.arena.map_sort(*map) == Sort::Rat
                || (contents.entries.values().all(Rational::is_integer)
                    && contents.elsewhere.0.is_integer());
            let nonnegative = !matches!(
                self.arena.map(*map),
                MapNode::Var {
                    nonnegative: true,
                    ..
                }
            ) || (contents.entries.values().all(|value| !value.is_negative())
                && !contents.elsewhere.0.is_negative());
            integral && nonnegative
        });
        let functions = self.model.functions.iter().all(|((symbol, _), value)| {
            self.arena.symbol(SymbolId(*symbol)).sort == Some(Sort::Rat) || value.is_integer()
        });
        constants && maps && functions
    }

    fn poly(&mut self, poly: &Poly) -> Option<Rational> {
        let mut out = poly.constant_part().clone();
        for (monomial, coefficient) in poly.monomials() {
            let mut product = coefficient.clone();
            for term in monomial {
                product = &product * &self.term(*term)?;
            }
            out += &product;
        }
        Some(out)
    }

    fn polys(&mut self, polys: &[Poly]) -> Option<Vec<Rational>> {
        polys.iter().map(|poly| self.poly(poly)).collect()
    }

    fn term(&mut self, term: TermId) -> Option<Rational> {
        match self.arena.term(term) {
            TermNode::Var { .. } => Some(
                self.model
                    .constants
                    .get(&term)
                    .cloned()
                    .unwrap_or_else(Rational::zero),
            ),
            TermNode::Bound { .. } | TermNode::Witness { .. } => None,
            TermNode::App { function, args } => {
                let args = self.polys(args)?;
                Some(
                    self.model
                        .functions
                        .get(&(function.0, args))
                        .cloned()
                        .unwrap_or_else(Rational::zero),
                )
            }
            TermNode::Select { map, key } => {
                let key = self.polys(key)?;
                let contents = self.map(*map)?;
                Some(
                    contents
                        .entries
                        .get(&key)
                        .cloned()
                        .unwrap_or_else(Rational::zero),
                )
            }
            TermNode::Sum { map } => {
                let contents = self.map(*map)?;
                let mut total = contents.elsewhere.0;
                for value in contents.entries.values() {
                    total += value;
                }
                Some(total)
            }
            TermNode::Ite {
                cond, then, els, ..
            } => {
                if self.formula(*cond)? {
                    self.poly(then)
                } else {
                    self.poly(els)
                }
            }
            TermNode::Div { left, right } => {
                let (left, right) = (self.integer(left)?, self.integer(right)?);
                (right != BigInt::ZERO).then(|| Rational::from(left / right))
            }
            TermNode::Rem { left, right } => {
                let (left, right) = (self.integer(left)?, self.integer(right)?);
                (right != BigInt::ZERO).then(|| Rational::from(left % right))
            }
        }
    }

    fn integer(&mut self, poly: &Poly) -> Option<BigInt> {
        let value = self.poly(poly)?;
        value.is_integer().then(|| value.numer().clone())
    }

    fn map(&mut self, map: MapId) -> Option<FiniteMap> {
        match self.arena.map(map) {
            MapNode::Var { .. } => Some(self.model.maps.get(&map).cloned().unwrap_or_default()),
            MapNode::Empty { .. } => Some(FiniteMap::default()),
            MapNode::Store { map, key, value } => {
                let mut contents = self.map(*map)?;
                let key = self.polys(key)?;
                let value = self.poly(value)?;
                contents.entries.insert(key, value);
                Some(contents)
            }
            MapNode::Ite { cond, then, els } => {
                if self.formula(*cond)? {
                    self.map(*then)
                } else {
                    self.map(*els)
                }
            }
        }
    }

    fn formula(&mut self, formula: FormulaId) -> Option<bool> {
        if let Some(result) = self.formulas.get(&formula) {
            return *result;
        }
        let result = self.evaluate_formula(formula);
        self.formulas.insert(formula, result);
        result
    }

    fn evaluate_formula(&mut self, formula: FormulaId) -> Option<bool> {
        match self.arena.formula(formula) {
            FormulaNode::True => Some(true),
            FormulaNode::False => Some(false),
            FormulaNode::Le(poly) => Some(!self.poly(poly)?.is_positive()),
            FormulaNode::Eq(poly) => Some(self.poly(poly)?.is_zero()),
            FormulaNode::Bool(_) => {
                Some(self.model.booleans.get(&formula).copied().unwrap_or(false))
            }
            FormulaNode::Pred { predicate, args } => {
                let args = self.polys(args)?;
                Some(
                    self.model
                        .predicates
                        .get(&(predicate.0, args))
                        .copied()
                        .unwrap_or(false),
                )
            }
            FormulaNode::Not(inner) => Some(!self.formula(*inner)?),
            FormulaNode::And(parts) => {
                let mut all = true;
                for part in parts {
                    all &= self.formula(*part)?;
                }
                Some(all)
            }
            FormulaNode::Or(parts) => {
                let mut any = false;
                for part in parts {
                    any |= self.formula(*part)?;
                }
                Some(any)
            }
            FormulaNode::Iff(a, b) => Some(self.formula(*a)? == self.formula(*b)?),
            FormulaNode::Forall { .. } => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_guards_are_evaluated_once_per_interpretation() {
        let mut arena = Arena::new();
        let flag = arena.bool_var("flag");
        let mut condition = flag;
        for i in 0..16 {
            let branch = arena.bool_var(&format!("branch{i}"));
            let both = arena.and(vec![branch, condition]);
            let other = arena.not(branch);
            let either = arena.and(vec![other, condition]);
            condition = arena.or(vec![both, either]);
        }
        let value = arena.ite(condition, Poly::constant(Rational::one()), Poly::zero());
        let claim = Obligation {
            assumptions: Vec::new(),
            goal: condition,
        };
        let mut model = Model::default();
        let mut evaluator = Evaluator::new(&model, &arena);
        assert_eq!(evaluator.formula(condition), Some(false));
        assert_eq!(evaluator.formulas.get(&flag), Some(&Some(false)));
        assert_eq!(evaluator.formulas.len(), 1 + 5 * 16);
        assert!(model.refutes(&arena, &claim));
        assert_eq!(model.value(&arena, &value), Some(Rational::zero()));
        model.booleans.insert(flag, true);
        assert!(!model.refutes(&arena, &claim));
        assert_eq!(model.value(&arena, &value), Some(Rational::one()));
    }

    #[test]
    fn unknown_guards_stay_unknown() {
        let mut arena = Arena::new();
        let bound = arena.bound(Sort::Int);
        let body = arena.eq_zero(&Poly::term(bound));
        let quantified = arena.forall(vec![bound], body);
        let negated = arena.not(quantified);
        let model = Model::default();
        let mut evaluator = Evaluator::new(&model, &arena);
        assert_eq!(evaluator.formula(negated), None);
        assert_eq!(evaluator.formulas.get(&quantified), Some(&None));
        assert_eq!(evaluator.formula(quantified), None);
    }
}
