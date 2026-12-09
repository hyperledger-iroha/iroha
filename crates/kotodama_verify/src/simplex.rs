//! Incremental exact simplex over decided linear atoms, with Farkas explanations.
//!
//! Not trusted: the kernel re-checks every combination this module returns.

use crate::{
    kernel::Constraint,
    rational::Rational,
    term::{FormulaId, Monomial},
};
use core::cmp::Ordering;
use num_traits::Zero;
use std::collections::{BTreeMap, HashMap};

/// `value + delta * infinitesimal`.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Delta {
    value: Rational,
    delta: Rational,
}

impl Delta {
    fn zero() -> Self {
        Self {
            value: Rational::zero(),
            delta: Rational::zero(),
        }
    }

    fn add_scaled(&self, other: &Self, factor: &Rational) -> Self {
        Self {
            value: &self.value + &(&other.value * factor),
            delta: &self.delta + &(&other.delta * factor),
        }
    }

    fn sub(&self, other: &Self) -> Self {
        self.add_scaled(other, &Rational::from(-1))
    }

    fn scale(&self, factor: &Rational) -> Self {
        Self::zero().add_scaled(self, factor)
    }
}

impl PartialOrd for Delta {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Delta {
    fn cmp(&self, other: &Self) -> Ordering {
        self.value
            .cmp(&other.value)
            .then_with(|| self.delta.cmp(&other.delta))
    }
}

/// A bound and the decided atom it comes from. `factor` turns one unit of the bound's constraint
/// into a multiple of the atom's constraint.
#[derive(Clone, Debug)]
struct Bound {
    at: Delta,
    atom: FormulaId,
    factor: Rational,
}

type Combination = Vec<(FormulaId, Rational)>;

/// Simplex tableau with backtrackable bounds.
#[derive(Debug, Default)]
pub(crate) struct Simplex {
    columns: HashMap<Monomial, usize>,
    slacks: HashMap<Vec<(Monomial, Rational)>, usize>,
    values: Vec<Delta>,
    lower: Vec<Option<Bound>>,
    upper: Vec<Option<Bound>>,
    rows: BTreeMap<usize, BTreeMap<usize, Rational>>,
    trail: Vec<(usize, bool, Option<Bound>)>,
}

impl Simplex {
    fn new_variable(&mut self) -> usize {
        self.values.push(Delta::zero());
        self.lower.push(None);
        self.upper.push(None);
        self.values.len() - 1
    }

    fn column(&mut self, monomial: &Monomial) -> usize {
        if let Some(index) = self.columns.get(monomial) {
            return *index;
        }
        let index = self.new_variable();
        self.columns.insert(monomial.clone(), index);
        index
    }

    /// Variable for a linear form whose first coefficient is positive.
    fn slack(&mut self, form: Vec<(Monomial, Rational)>) -> usize {
        if let [(monomial, coefficient)] = form.as_slice()
            && *coefficient == Rational::one()
        {
            let monomial = monomial.clone();
            return self.column(&monomial);
        }
        if let Some(index) = self.slacks.get(&form) {
            return *index;
        }
        let mut row: BTreeMap<usize, Rational> = BTreeMap::new();
        for (monomial, coefficient) in &form {
            let column = self.column(monomial);
            match self.rows.get(&column).cloned() {
                Some(expansion) => {
                    for (variable, value) in expansion {
                        add_entry(&mut row, variable, &(&value * coefficient));
                    }
                }
                None => add_entry(&mut row, column, coefficient),
            }
        }
        let index = self.new_variable();
        let mut value = Delta::zero();
        for (variable, coefficient) in &row {
            value = value.add_scaled(&self.values[*variable], coefficient);
        }
        self.values[index] = value;
        self.rows.insert(index, row);
        self.slacks.insert(form, index);
        index
    }

    /// Current position of the bound trail.
    pub(crate) const fn mark(&self) -> usize {
        self.trail.len()
    }

    /// Undo bounds asserted after `mark`.
    pub(crate) fn reset(&mut self, mark: usize) {
        while self.trail.len() > mark {
            let Some((variable, is_upper, previous)) = self.trail.pop() else {
                return;
            };
            if is_upper {
                self.upper[variable] = previous;
            } else {
                self.lower[variable] = previous;
            }
        }
    }

    /// Assert a decided atom's constraint. Returns a contradictory combination at once when the
    /// new bound contradicts the opposite one.
    pub(crate) fn assert(
        &mut self,
        atom: FormulaId,
        constraint: &Constraint,
    ) -> Result<(), Combination> {
        let mut form: Vec<(Monomial, Rational)> = constraint
            .poly
            .monomials()
            .map(|(monomial, value)| (monomial.clone(), value.clone()))
            .collect();
        let Some((_, first)) = form.first() else {
            return Ok(());
        };
        // Normalize the first coefficient to one so equal directions share a variable.
        let scale = first.recip().unwrap_or_else(Rational::one);
        for (_, value) in &mut form {
            *value = &*value * &scale;
        }
        let variable = self.slack(form);
        // constraint: s / scale + c <= 0, that is s <= -c * scale for scale > 0.
        let at = Delta {
            value: &-constraint.poly.constant_part() * &scale,
            delta: if constraint.strict {
                Rational::from(if scale.is_positive() { -1 } else { 1 })
            } else {
                Rational::zero()
            },
        };
        let magnitude = if scale.is_negative() {
            -&scale
        } else {
            scale.clone()
        };
        if constraint.equality {
            self.bound(
                variable,
                true,
                Bound {
                    at: at.clone(),
                    atom,
                    factor: scale.clone(),
                },
            )?;
            self.bound(
                variable,
                false,
                Bound {
                    at,
                    atom,
                    factor: -&scale,
                },
            )
        } else {
            self.bound(
                variable,
                scale.is_positive(),
                Bound {
                    at,
                    atom,
                    factor: magnitude,
                },
            )
        }
    }

    fn bound(&mut self, variable: usize, is_upper: bool, bound: Bound) -> Result<(), Combination> {
        let (same, opposite) = if is_upper {
            (&self.upper[variable], &self.lower[variable])
        } else {
            (&self.lower[variable], &self.upper[variable])
        };
        let tighter = same.as_ref().is_none_or(|old| {
            if is_upper {
                bound.at < old.at
            } else {
                bound.at > old.at
            }
        });
        if !tighter {
            return Ok(());
        }
        if let Some(other) = opposite {
            let crossed = if is_upper {
                bound.at < other.at
            } else {
                bound.at > other.at
            };
            if crossed {
                let mut combination = Vec::new();
                push(&mut combination, &bound, &Rational::one());
                push(&mut combination, other, &Rational::one());
                return Err(combination);
            }
        }
        let slot = if is_upper {
            &mut self.upper[variable]
        } else {
            &mut self.lower[variable]
        };
        let previous = slot.replace(bound);
        self.trail.push((variable, is_upper, previous));
        if !self.rows.contains_key(&variable) {
            self.repair_nonbasic(variable);
        }
        Ok(())
    }

    fn repair_nonbasic(&mut self, variable: usize) {
        let target = match (&self.lower[variable], &self.upper[variable]) {
            (Some(lower), _) if self.values[variable] < lower.at => lower.at.clone(),
            (_, Some(upper)) if self.values[variable] > upper.at => upper.at.clone(),
            _ => return,
        };
        self.update(variable, &target);
    }

    fn update(&mut self, variable: usize, target: &Delta) {
        let change = target.sub(&self.values[variable]);
        self.values[variable] = target.clone();
        for (basic, row) in &self.rows {
            if let Some(coefficient) = row.get(&variable) {
                self.values[*basic] = self.values[*basic].add_scaled(&change, coefficient);
            }
        }
    }

    fn pivot(&mut self, basic: usize, entering: usize) {
        let Some(mut row) = self.rows.remove(&basic) else {
            return;
        };
        let Some(coefficient) = row.remove(&entering) else {
            self.rows.insert(basic, row);
            return;
        };
        let inverse = coefficient.recip().unwrap_or_else(Rational::one);
        let mut solved: BTreeMap<usize, Rational> = row
            .into_iter()
            .map(|(variable, value)| (variable, -&(&value * &inverse)))
            .collect();
        solved.insert(basic, inverse);
        for other in self.rows.values_mut() {
            if let Some(factor) = other.remove(&entering) {
                for (variable, value) in &solved {
                    add_entry(other, *variable, &(value * &factor));
                }
            }
        }
        self.rows.insert(entering, solved);
    }

    /// Find values satisfying every bound, or a contradictory combination.
    pub(crate) fn check(&mut self) -> Result<(), Combination> {
        // Bounds released by backtracking leave nonbasic values valid; newly shared variables may
        // still violate theirs.
        let nonbasic: Vec<usize> = (0..self.values.len())
            .filter(|variable| !self.rows.contains_key(variable))
            .collect();
        for variable in nonbasic {
            self.repair_nonbasic(variable);
        }
        loop {
            let violated = self.rows.keys().copied().find_map(|basic| {
                if let Some(lower) = &self.lower[basic]
                    && self.values[basic] < lower.at
                {
                    return Some((basic, false));
                }
                if let Some(upper) = &self.upper[basic]
                    && self.values[basic] > upper.at
                {
                    return Some((basic, true));
                }
                None
            });
            let Some((basic, above)) = violated else {
                return Ok(());
            };
            let row = self.rows[&basic].clone();
            let entering = row.iter().find(|(variable, coefficient)| {
                // The basic value must move down when it is above its upper bound.
                let increase = coefficient.is_negative() == above;
                if increase {
                    self.upper[**variable]
                        .as_ref()
                        .is_none_or(|bound| self.values[**variable] < bound.at)
                } else {
                    self.lower[**variable]
                        .as_ref()
                        .is_none_or(|bound| self.values[**variable] > bound.at)
                }
            });
            let Some((entering, coefficient)) = entering else {
                return Err(self.explain(basic, above, &row));
            };
            let target = if above {
                self.upper[basic].as_ref().map(|bound| bound.at.clone())
            } else {
                self.lower[basic].as_ref().map(|bound| bound.at.clone())
            }
            .unwrap_or_else(Delta::zero);
            let inverse = coefficient.recip().unwrap_or_else(Rational::one);
            let change = target.sub(&self.values[basic]).scale(&inverse);
            let entering = *entering;
            let moved = self.values[entering].add_scaled(&change, &Rational::one());
            self.values[basic] = target;
            self.values[entering] = moved;
            for (other, other_row) in &self.rows {
                if *other != basic
                    && let Some(value) = other_row.get(&entering)
                {
                    self.values[*other] = self.values[*other].add_scaled(&change, value);
                }
            }
            self.pivot(basic, entering);
        }
    }

    fn explain(&self, basic: usize, above: bool, row: &BTreeMap<usize, Rational>) -> Combination {
        let mut combination = Vec::new();
        let own = if above {
            &self.upper[basic]
        } else {
            &self.lower[basic]
        };
        if let Some(bound) = own {
            push(&mut combination, bound, &Rational::one());
        }
        for (variable, coefficient) in row {
            // Above the upper bound: every positive coefficient is at its lower bound.
            let use_upper = coefficient.is_negative() == above;
            let bound = if use_upper {
                &self.upper[*variable]
            } else {
                &self.lower[*variable]
            };
            let magnitude = if coefficient.is_negative() {
                -coefficient
            } else {
                coefficient.clone()
            };
            if let Some(bound) = bound {
                push(&mut combination, bound, &magnitude);
            }
        }
        combination
    }

    /// Concrete values of every monomial with a column.
    pub(crate) fn model(&self) -> HashMap<Monomial, Rational> {
        let mut epsilon = Rational::one();
        for variable in 0..self.values.len() {
            let value = &self.values[variable];
            if let Some(lower) = &self.lower[variable] {
                shrink(&mut epsilon, &lower.at, value);
            }
            if let Some(upper) = &self.upper[variable] {
                shrink(&mut epsilon, value, &upper.at);
            }
        }
        self.columns
            .iter()
            .map(|(monomial, index)| {
                let value = &self.values[*index];
                (monomial.clone(), &value.value + &(&value.delta * &epsilon))
            })
            .collect()
    }
}

/// Keep `low <= high` valid when the infinitesimal becomes `epsilon`.
fn shrink(epsilon: &mut Rational, low: &Delta, high: &Delta) {
    let gap = &high.value - &low.value;
    let slope = &low.delta - &high.delta;
    if slope.is_positive()
        && gap.is_positive()
        && let Some(inverse) = slope.recip()
    {
        let limit = &gap * &inverse;
        if limit < *epsilon {
            *epsilon = limit;
        }
    }
}

fn add_entry(row: &mut BTreeMap<usize, Rational>, variable: usize, value: &Rational) {
    let entry = row.entry(variable).or_insert_with(Rational::zero);
    *entry += value;
    if entry.is_zero() {
        row.remove(&variable);
    }
}

fn push(combination: &mut Combination, bound: &Bound, weight: &Rational) {
    let value = &bound.factor * weight;
    if let Some((_, existing)) = combination.iter_mut().find(|(atom, _)| *atom == bound.atom) {
        *existing += &value;
    } else {
        combination.push((bound.atom, value));
    }
    combination.retain(|(_, value)| !value.numer().is_zero());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        kernel::constraint,
        term::{Arena, Poly, Sort},
    };

    fn contradictory(arena: &Arena, decided: &[(FormulaId, bool)], combination: &Combination) {
        let mut total = Poly::zero();
        let mut strict = false;
        for (atom, multiplier) in combination {
            let holds = decided
                .iter()
                .find(|(decided, _)| decided == atom)
                .expect("explained atom was decided")
                .1;
            let constraint = constraint(arena, *atom, holds).expect("linear atom");
            assert!(constraint.equality || !multiplier.is_negative());
            strict |= constraint.strict && multiplier.is_positive();
            total = total.add(&constraint.poly.scale(multiplier));
        }
        let value = total.as_constant().expect("constant combination");
        assert!(value.is_positive() || (value.is_zero() && strict));
    }

    #[test]
    fn explains_a_cycle_of_strict_inequalities() {
        let mut a = Arena::new();
        let x = Poly::term(a.var("x", Sort::Rat));
        let y = Poly::term(a.var("y", Sort::Rat));
        let z = Poly::term(a.var("z", Sort::Rat));
        // x <= y, y <= z, z < x  (the last as the negation of x <= z)
        let decided = vec![
            (a.le(&x, &y), true),
            (a.le(&y, &z), true),
            (a.le(&x, &z), false),
        ];
        let mut simplex = Simplex::default();
        for (atom, holds) in &decided {
            let constraint = constraint(&a, *atom, *holds).expect("linear atom");
            simplex.assert(*atom, &constraint).expect("no direct clash");
        }
        let combination = simplex.check().expect_err("infeasible");
        contradictory(&a, &decided, &combination);
    }

    #[test]
    fn uses_equalities_in_both_directions() {
        let mut a = Arena::new();
        let x = Poly::term(a.var("x", Sort::Rat));
        let y = Poly::term(a.var("y", Sort::Rat));
        let decided = vec![
            (a.eq(&x, &y.add(&Poly::int(3))), true),
            (a.le(&x, &y), true),
        ];
        let mut simplex = Simplex::default();
        let mut outcome = Ok(());
        for (atom, holds) in &decided {
            let constraint = constraint(&a, *atom, *holds).expect("linear atom");
            outcome = outcome.and_then(|()| simplex.assert(*atom, &constraint));
        }
        let combination = outcome
            .and_then(|()| simplex.check())
            .expect_err("infeasible");
        contradictory(&a, &decided, &combination);
    }

    #[test]
    fn strict_bounds_have_concrete_models_and_backtrack() {
        let mut a = Arena::new();
        let term = a.var("x", Sort::Rat);
        let x = Poly::term(term);
        let low = a.le(&x, &Poly::int(0));
        let mut simplex = Simplex::default();
        simplex
            .assert(low, &constraint(&a, low, false).expect("linear"))
            .expect("x > 0");
        let one_le = a.le(&Poly::int(1), &x);
        simplex
            .assert(one_le, &constraint(&a, one_le, false).expect("linear"))
            .expect("x < 1");
        simplex.check().expect("feasible");
        let value = simplex.model()[&vec![term]].clone();
        assert!(value.is_positive() && value < Rational::one());
        let mark = simplex.mark();
        let three = a.eq(&x, &Poly::int(3));
        assert!(
            simplex
                .assert(three, &constraint(&a, three, true).expect("linear"))
                .is_err()
        );
        simplex.reset(mark);
        simplex.check().expect("feasible again");
    }
}
