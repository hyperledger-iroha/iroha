//! Search for certificates and counterexamples.
//!
//! Nothing here is trusted. A certificate is re-checked by [`crate::kernel::check`], and a
//! counterexample is re-evaluated by [`crate::model`].
//!
//! The procedure is a deterministic depth-first case analysis with unit propagation, dependency
//! directed backjumping, incremental simplex, and axiom instances added only when the current
//! candidate model violates them.

use crate::{
    kernel::{
        Certificate, Decisions, Lemma, LemmaPoly, Obligation, constraint, evaluate, instantiate,
        is_atom,
    },
    model::Model,
    rational::Rational,
    simplex::Simplex,
    term::{Arena, FormulaId, FormulaNode, MapId, MapNode, Monomial, Poly, Sort, TermId, TermNode},
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// Deterministic search limits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Case distinctions and propagations.
    pub steps: usize,
    /// Axiom instances.
    pub lemmas: usize,
    /// Instances of one universal assumption.
    pub instances: usize,
    /// Nesting of case distinctions.
    pub depth: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            steps: 200_000,
            lemmas: 4_000,
            instances: 64,
            depth: 2_000,
        }
    }
}

/// Outcome of a search.
#[derive(Clone, Debug)]
pub enum Outcome {
    /// A certificate to be checked by the kernel.
    Proved(Certificate),
    /// A candidate counterexample to be evaluated.
    Candidate(Box<Model>),
    /// The search ran out of useful steps.
    Unknown(&'static str),
}

struct Proof {
    certificate: Certificate,
    atoms: BTreeSet<FormulaId>,
    formulas: BTreeSet<FormulaId>,
}

enum Stop {
    Candidate(Box<Model>),
    Unknown(&'static str),
}

enum Force {
    Satisfied,
    Conflict,
    Unit(FormulaId, bool),
    Open,
}

struct Search<'a> {
    arena: &'a mut Arena,
    limits: Limits,
    scope: Vec<FormulaId>,
    in_scope: HashSet<FormulaId>,
    used: HashSet<Lemma>,
    instances: HashMap<FormulaId, usize>,
    decisions: Decisions,
    simplex: Simplex,
    steps: usize,
    lemmas: usize,
    depth: usize,
}

/// Search for a certificate of the obligation.
pub fn search(arena: &mut Arena, obligation: &Obligation, limits: Limits) -> Outcome {
    search_with(arena, obligation, limits, Vec::new())
}

/// Retry a universally quantified goal by instantiating equal-arity universal
/// premises at the goal's own witnesses before splitting on any cases.
/// This keeps a shared map key available across branches. Only a certificate
/// checked against the original obligation is returned.
#[must_use]
pub fn prove_at_witnesses(
    arena: &mut Arena,
    obligation: &Obligation,
    limits: Limits,
) -> Option<Certificate> {
    let goal = obligation.goal;
    let FormulaNode::Forall { bound, .. } = arena.formula(goal).clone() else {
        return None;
    };
    let matching = obligation
        .assumptions
        .iter()
        .copied()
        .filter(|id| {
            matches!(arena.formula(*id), FormulaNode::Forall { bound: other, .. }
            if other.len() == bound.len() && other.iter().zip(&bound)
                .all(|(left, right)| arena.sort(*left) == arena.sort(*right)))
        })
        .take(limits.instances)
        .collect::<Vec<_>>();
    if matching.is_empty() {
        return None;
    }
    let mut values = Vec::with_capacity(bound.len());
    for (position, term) in bound.into_iter().enumerate() {
        let witness = arena.witness(goal, u32::try_from(position).ok()?, arena.sort(term));
        values.push(LemmaPoly::from(&Poly::term(witness)));
    }
    let mut lemmas = vec![Lemma::Witness { forall: goal }];
    lemmas.extend(matching.into_iter().map(|forall| Lemma::Instance {
        forall,
        with: values.clone(),
    }));
    let Outcome::Proved(proof) = search_with(arena, obligation, limits, lemmas) else {
        return None;
    };
    crate::kernel::check(arena, obligation, &proof).ok()?;
    Some(proof)
}

fn search_with(
    arena: &mut Arena,
    obligation: &Obligation,
    limits: Limits,
    lemmas: Vec<Lemma>,
) -> Outcome {
    let mut scope = Vec::new();
    let mut in_scope = HashSet::new();
    let negated = arena.not(obligation.goal);
    for formula in obligation
        .assumptions
        .iter()
        .copied()
        .chain(core::iter::once(negated))
    {
        if in_scope.insert(formula) {
            scope.push(formula);
        }
    }
    let mut search = Search {
        arena,
        limits,
        scope,
        in_scope,
        used: HashSet::new(),
        instances: HashMap::new(),
        decisions: Decisions::new(),
        simplex: Simplex::default(),
        steps: 0,
        lemmas: 0,
        depth: 0,
    };
    let result = match search.with_lemmas(lemmas) {
        Ok(None) => search.refute(),
        Ok(Some(proof)) => Ok(proof),
        Err(reason) => Err(reason),
    };
    match result {
        Ok(proof) => Outcome::Proved(proof.certificate),
        Err(Stop::Candidate(model)) => Outcome::Candidate(model),
        Err(Stop::Unknown(reason)) => Outcome::Unknown(reason),
    }
}

impl Search<'_> {
    // ----- propositional reasoning ----------------------------------------------------------

    fn value(&self, formula: FormulaId) -> Option<bool> {
        evaluate(self.arena, &self.decisions, formula)
    }

    fn force(&self, formula: FormulaId, want: bool) -> Force {
        match self.value(formula) {
            Some(value) if value == want => return Force::Satisfied,
            Some(_) => return Force::Conflict,
            None => {}
        }
        match self.arena.formula(formula) {
            FormulaNode::Not(inner) => self.force(*inner, !want),
            FormulaNode::And(parts) | FormulaNode::Or(parts) => {
                let all = matches!(self.arena.formula(formula), FormulaNode::And(_)) == want;
                let open: Vec<FormulaId> = parts
                    .iter()
                    .copied()
                    .filter(|part| self.value(*part).is_none())
                    .collect();
                if all {
                    for part in open {
                        if let Force::Unit(atom, value) = self.force(part, want) {
                            return Force::Unit(atom, value);
                        }
                    }
                    Force::Open
                } else if let [only] = open.as_slice() {
                    self.force(*only, want)
                } else {
                    Force::Open
                }
            }
            FormulaNode::Iff(a, b) => match (self.value(*a), self.value(*b)) {
                (Some(value), None) => self.force(*b, value == want),
                (None, Some(value)) => self.force(*a, value == want),
                _ => Force::Open,
            },
            _ => Force::Unit(formula, want),
        }
    }

    /// Decided atoms that determine the formula's value.
    fn explain(&self, formula: FormulaId, out: &mut BTreeSet<FormulaId>) {
        match self.arena.formula(formula) {
            FormulaNode::True | FormulaNode::False => {}
            FormulaNode::Not(inner) => self.explain(*inner, out),
            FormulaNode::And(parts) | FormulaNode::Or(parts) => {
                let dominant = matches!(self.arena.formula(formula), FormulaNode::Or(_));
                let decisive = parts
                    .iter()
                    .filter(|part| self.value(**part) == Some(dominant))
                    .map(|part| {
                        let mut reason = BTreeSet::new();
                        self.explain(*part, &mut reason);
                        reason
                    })
                    .min_by_key(BTreeSet::len);
                match decisive {
                    Some(reason) => out.extend(reason),
                    None => {
                        for part in parts {
                            self.explain(*part, out);
                        }
                    }
                }
            }
            FormulaNode::Iff(a, b) => {
                self.explain(*a, out);
                self.explain(*b, out);
            }
            _ => {
                out.insert(formula);
            }
        }
    }

    fn conflict(&self, formula: FormulaId) -> Proof {
        let mut atoms = BTreeSet::new();
        self.explain(formula, &mut atoms);
        Proof {
            certificate: Certificate::Conflict { formula },
            atoms,
            formulas: BTreeSet::from([formula]),
        }
    }

    fn farkas(combination: Vec<(FormulaId, Rational)>) -> Proof {
        Proof {
            atoms: combination.iter().map(|(atom, _)| *atom).collect(),
            certificate: Certificate::Farkas { combination },
            formulas: BTreeSet::new(),
        }
    }

    /// Refute with `atom` decided as `value`.
    fn under(&mut self, atom: FormulaId, value: bool) -> Result<Proof, Stop> {
        self.steps += 1;
        if self.steps > self.limits.steps {
            return Err(Stop::Unknown("case limit reached"));
        }
        if self.depth >= self.limits.depth {
            return Err(Stop::Unknown("case nesting limit reached"));
        }
        self.depth += 1;
        self.decisions.insert(atom, value);
        let mark = self.simplex.mark();
        let direct = match constraint(self.arena, atom, value) {
            Some(constraint) => self.simplex.assert(atom, &constraint),
            None => Ok(()),
        };
        let result = match direct {
            Err(combination) => Ok(Self::farkas(combination)),
            Ok(()) => self.refute(),
        };
        self.simplex.reset(mark);
        self.decisions.remove(&atom);
        self.depth -= 1;
        result
    }

    fn join(atom: FormulaId, yes: Proof, no: Proof) -> Proof {
        let mut atoms: BTreeSet<FormulaId> = yes.atoms.union(&no.atoms).copied().collect();
        atoms.remove(&atom);
        Proof {
            certificate: Certificate::Split {
                atom,
                yes: Box::new(yes.certificate),
                no: Box::new(no.certificate),
            },
            atoms,
            formulas: yes.formulas.union(&no.formulas).copied().collect(),
        }
    }

    fn propagate(
        &mut self,
        formula: FormulaId,
        atom: FormulaId,
        value: bool,
    ) -> Result<Proof, Stop> {
        let rest = self.under(atom, value)?;
        if !rest.atoms.contains(&atom) {
            return Ok(rest);
        }
        self.decisions.insert(atom, !value);
        let refuted = self.conflict(formula);
        self.decisions.remove(&atom);
        Ok(if value {
            Self::join(atom, rest, refuted)
        } else {
            Self::join(atom, refuted, rest)
        })
    }

    fn split(&mut self, atom: FormulaId, first: bool) -> Result<Proof, Stop> {
        let one = self.under(atom, first)?;
        if !one.atoms.contains(&atom) {
            return Ok(one);
        }
        let two = self.under(atom, !first)?;
        if !two.atoms.contains(&atom) {
            return Ok(two);
        }
        Ok(if first {
            Self::join(atom, one, two)
        } else {
            Self::join(atom, two, one)
        })
    }

    /// An undecided atom of the formula and the value that helps make it `want`.
    fn choose(&self, formula: FormulaId, want: bool) -> Option<(FormulaId, bool)> {
        if self.value(formula).is_some() {
            return None;
        }
        match self.arena.formula(formula) {
            FormulaNode::Not(inner) => self.choose(*inner, !want),
            FormulaNode::And(parts) | FormulaNode::Or(parts) => {
                parts.iter().find_map(|part| self.choose(*part, want))
            }
            FormulaNode::Iff(a, b) => {
                let target = self.value(*b).is_none_or(|value| value == want);
                self.choose(*a, target).or_else(|| {
                    let target = self.value(*a).is_none_or(|value| value == want);
                    self.choose(*b, target)
                })
            }
            _ => Some((formula, want)),
        }
    }

    fn refute(&mut self) -> Result<Proof, Stop> {
        for index in 0..self.scope.len() {
            let formula = self.scope[index];
            match self.force(formula, true) {
                Force::Conflict => return Ok(self.conflict(formula)),
                Force::Unit(atom, value) => return self.propagate(formula, atom, value),
                Force::Satisfied | Force::Open => {}
            }
        }
        if let Err(combination) = self.simplex.check() {
            return Ok(Self::farkas(combination));
        }
        // The shortest open disjunction first: fewer cases, earlier conflicts.
        let open = self
            .scope
            .iter()
            .copied()
            .filter(|formula| self.value(*formula).is_none())
            .min_by_key(|formula| self.width(*formula));
        if let Some(formula) = open
            && let Some((atom, value)) = self.choose(formula, true)
        {
            return self.split(atom, value);
        }
        self.refine()
    }

    fn width(&self, formula: FormulaId) -> usize {
        match self.arena.formula(formula) {
            FormulaNode::Or(parts) => parts
                .iter()
                .filter(|part| self.value(**part).is_none())
                .count(),
            FormulaNode::And(parts) => parts.len(),
            FormulaNode::Not(inner) => self.width(*inner),
            _ => 1,
        }
    }

    // ----- axiom instances on demand --------------------------------------------------------

    fn with_lemmas(&mut self, lemmas: Vec<Lemma>) -> Result<Option<Proof>, Stop> {
        let mut added: Vec<(Lemma, FormulaId)> = Vec::new();
        for lemma in lemmas {
            if self.used.contains(&lemma) {
                continue;
            }
            let Ok(formula) = instantiate(self.arena, &lemma) else {
                continue;
            };
            self.used.insert(lemma.clone());
            if !self.in_scope.insert(formula) {
                continue;
            }
            self.scope.push(formula);
            added.push((lemma, formula));
        }
        if added.is_empty() {
            return Ok(None);
        }
        self.lemmas += added.len();
        if self.lemmas > self.limits.lemmas {
            return Err(Stop::Unknown("axiom instance limit reached"));
        }
        let result = self.refute();
        for (lemma, formula) in added.iter().rev() {
            self.scope.pop();
            self.in_scope.remove(formula);
            self.used.remove(lemma);
        }
        let mut proof = result?;
        for (lemma, formula) in added.into_iter().rev() {
            if proof.formulas.remove(&formula) {
                proof.certificate = Certificate::Use {
                    lemma,
                    then: Box::new(proof.certificate),
                };
            }
        }
        Ok(Some(proof))
    }

    /// Base terms that matter for the decided atoms.
    fn relevant(&self) -> BTreeSet<TermId> {
        let mut seen = BTreeSet::new();
        let mut maps = BTreeSet::new();
        let mut queue: Vec<&Poly> = Vec::new();
        for atom in self.decisions.keys() {
            match self.arena.formula(*atom) {
                FormulaNode::Le(poly) | FormulaNode::Eq(poly) => queue.push(poly),
                FormulaNode::Pred { args, .. } => queue.extend(args.iter()),
                _ => {}
            }
        }
        while let Some(poly) = queue.pop() {
            for (monomial, _) in poly.monomials() {
                for term in monomial {
                    if !seen.insert(*term) {
                        continue;
                    }
                    match self.arena.term(*term) {
                        TermNode::App { args, .. } => queue.extend(args.iter()),
                        TermNode::Select { map, key } => {
                            queue.extend(key.iter());
                            map_keys(self.arena, *map, &mut maps, &mut queue);
                        }
                        TermNode::Sum { map } => map_keys(self.arena, *map, &mut maps, &mut queue),
                        TermNode::Div { left, right } | TermNode::Rem { left, right } => {
                            queue.push(left);
                            queue.push(right);
                        }
                        TermNode::Var { .. }
                        | TermNode::Bound { .. }
                        | TermNode::Ite { .. }
                        | TermNode::Witness { .. } => {}
                    }
                }
            }
        }
        seen
    }

    fn refine(&mut self) -> Result<Proof, Stop> {
        let terms = self.relevant();
        let values = Values::new(self.simplex.model());

        // Definitions.
        let mut lemmas = Vec::new();
        for term in &terms {
            match self.arena.term(*term) {
                TermNode::Ite { .. } => lemmas.push(Lemma::Ite { term: *term }),
                TermNode::Select { .. } => lemmas.push(Lemma::Select { term: *term }),
                TermNode::Sum { .. } => lemmas.push(Lemma::Sum { term: *term }),
                TermNode::Div { .. } | TermNode::Rem { .. } => {
                    lemmas.push(Lemma::Division { term: *term });
                }
                _ => {}
            }
        }
        if let Some(proof) = self.with_lemmas(lemmas)? {
            return Ok(proof);
        }

        // Disequalities that the model violates.
        let lemmas: Vec<Lemma> = self
            .decisions
            .iter()
            .filter(|(_, value)| !**value)
            .filter_map(|(atom, _)| match self.arena.formula(*atom) {
                FormulaNode::Eq(poly) if values.poly(poly).is_zero() => {
                    Some(Lemma::Trichotomy { atom: *atom })
                }
                _ => None,
            })
            .collect();
        if let Some(proof) = self.with_lemmas(lemmas)? {
            return Ok(proof);
        }

        // Integers.
        let fractional = values
            .monomials
            .iter()
            .filter(|(monomial, value)| {
                !value.is_integer()
                    && monomial
                        .iter()
                        .all(|term| self.arena.sort(*term) == Sort::Int)
            })
            .map(|(monomial, value)| (monomial.clone(), value.clone()))
            .min_by(|left, right| left.0.cmp(&right.0));
        if let Some((monomial, value)) = fractional {
            let mut poly = Poly::int(1);
            for term in &monomial {
                poly = poly.mul(&Poly::term(*term));
            }
            let floor = Poly::constant(Rational::from(value.floor()));
            let atom = self.arena.le(&poly, &floor);
            if is_atom(self.arena, atom) && !self.decisions.contains_key(&atom) {
                return self.split(atom, true);
            }
            return Err(Stop::Unknown("integer branching made no progress"));
        }

        let lemmas = self.congruences(&terms, &values);
        if let Some(proof) = self.with_lemmas(lemmas)? {
            return Ok(proof);
        }
        let lemmas = self.sum_bounds(&terms, &values);
        if let Some(proof) = self.with_lemmas(lemmas)? {
            return Ok(proof);
        }
        let lemmas = self.witnesses();
        if let Some(proof) = self.with_lemmas(lemmas)? {
            return Ok(proof);
        }
        let lemmas = self.universal_instances(&terms);
        if let Some(proof) = self.with_lemmas(lemmas)? {
            return Ok(proof);
        }
        let wrong = Self::wrong_products(&values);
        for term in &wrong {
            // Products need sign information about their factors.
            let sign = self.arena.le_zero(&Poly::term(*term));
            if is_atom(self.arena, sign) && !self.decisions.contains_key(&sign) {
                return self.split(sign, true);
            }
        }
        let lemmas = self.products(&wrong);
        if let Some(proof) = self.with_lemmas(lemmas)? {
            return Ok(proof);
        }
        let model = Model::from_search(self.arena, &self.decisions, &values.monomials, &terms);
        Err(Stop::Candidate(Box::new(model)))
    }

    fn congruences(&self, terms: &BTreeSet<TermId>, values: &Values) -> Vec<Lemma> {
        // Group by symbol or map, then by argument values.
        let mut groups: BTreeMap<(bool, u32, Vec<Rational>), Vec<TermId>> = BTreeMap::new();
        for term in terms {
            let (kind, owner, args) = match self.arena.term(*term) {
                TermNode::App { function, args } => (false, function.0, args),
                TermNode::Select { map, key }
                    if matches!(self.arena.map(*map), MapNode::Var { .. }) =>
                {
                    (true, map.0, key)
                }
                _ => continue,
            };
            let args = args.iter().map(|arg| values.poly(arg)).collect();
            groups.entry((kind, owner, args)).or_default().push(*term);
        }
        let mut lemmas = Vec::new();
        for group in groups.values() {
            for (index, left) in group.iter().enumerate() {
                for right in &group[index + 1..] {
                    if values.term(*left) != values.term(*right) {
                        lemmas.push(Lemma::Congruence {
                            left: *left,
                            right: *right,
                        });
                    }
                }
            }
        }
        let mut predicates: BTreeMap<(u32, Vec<Rational>), Vec<(FormulaId, bool)>> =
            BTreeMap::new();
        for (atom, value) in &self.decisions {
            if let FormulaNode::Pred { predicate, args } = self.arena.formula(*atom) {
                let args = args.iter().map(|arg| values.poly(arg)).collect();
                predicates
                    .entry((predicate.0, args))
                    .or_default()
                    .push((*atom, *value));
            }
        }
        for group in predicates.values() {
            for (index, (left, left_value)) in group.iter().enumerate() {
                for (right, right_value) in &group[index + 1..] {
                    if left_value != right_value {
                        lemmas.push(Lemma::PredicateCongruence {
                            left: *left,
                            right: *right,
                        });
                    }
                }
            }
        }
        lemmas
    }

    fn sum_bounds(&self, terms: &BTreeSet<TermId>, values: &Values) -> Vec<Lemma> {
        let mut lemmas = Vec::new();
        for term in terms {
            let TermNode::Sum { map } = self.arena.term(*term) else {
                continue;
            };
            if !matches!(
                self.arena.map(*map),
                MapNode::Var {
                    nonnegative: true,
                    ..
                }
            ) {
                continue;
            }
            let mut representatives: BTreeMap<Vec<Rational>, TermId> = BTreeMap::new();
            for candidate in terms {
                if let TermNode::Select { map: of, key } = self.arena.term(*candidate)
                    && of == map
                {
                    let key = key.iter().map(|part| values.poly(part)).collect();
                    representatives.entry(key).or_insert(*candidate);
                }
            }
            let mut total = Rational::zero();
            for select in representatives.values() {
                total += &values.term(*select);
            }
            if total > values.term(*term) {
                lemmas.push(Lemma::SumBound {
                    map: *map,
                    selects: representatives.into_values().collect(),
                });
            }
        }
        lemmas
    }

    fn witnesses(&self) -> Vec<Lemma> {
        self.decisions
            .iter()
            .filter(|(atom, value)| {
                !**value && matches!(self.arena.formula(**atom), FormulaNode::Forall { .. })
            })
            .map(|(atom, _)| Lemma::Witness { forall: *atom })
            .collect()
    }

    /// Instances at ground terms that occur where the bound variable occurs.
    fn universal_instances(&mut self, terms: &BTreeSet<TermId>) -> Vec<Lemma> {
        let foralls: Vec<FormulaId> = self
            .decisions
            .iter()
            .filter(|(atom, value)| {
                **value && matches!(self.arena.formula(**atom), FormulaNode::Forall { .. })
            })
            .map(|(atom, _)| *atom)
            .collect();
        let mut lemmas = Vec::new();
        for forall in foralls {
            let FormulaNode::Forall { bound, body } = self.arena.formula(forall).clone() else {
                continue;
            };
            let mut occurrences = Occurrences::default();
            occurrences.formula(self.arena, body);
            let mut candidates: Vec<Vec<Poly>> = Vec::new();
            for variable in &bound {
                let mut found: Vec<Poly> = Vec::new();
                for place in occurrences.places.get(variable).into_iter().flatten() {
                    for term in terms {
                        if let Some(argument) = self.argument(*term, place)
                            && self.arena.is_ground(&argument)
                            && (self.arena.sort(*variable) == Sort::Rat
                                || self.arena.integer_valued(&argument))
                            && !found.contains(&argument)
                        {
                            found.push(argument);
                        }
                    }
                }
                if found.is_empty() {
                    let sort = self.arena.sort(*variable);
                    found.extend(
                        terms
                            .iter()
                            .copied()
                            .chain(self.arena.free_constants())
                            .filter(|term| self.arena.sort(*term) == sort)
                            .map(Poly::term)
                            .filter(|poly| self.arena.is_ground(poly))
                            .take(8),
                    );
                    found.push(Poly::zero());
                    found.dedup();
                }
                candidates.push(found);
            }
            let mut tuples: Vec<Vec<Poly>> = vec![Vec::new()];
            for found in &candidates {
                let mut next = Vec::new();
                for tuple in &tuples {
                    for value in found {
                        if next.len() < self.limits.instances {
                            let mut tuple = tuple.clone();
                            tuple.push(value.clone());
                            next.push(tuple);
                        }
                    }
                }
                tuples = next;
            }
            let count = self.instances.entry(forall).or_default();
            for tuple in tuples {
                let lemma = Lemma::Instance {
                    forall,
                    with: tuple.iter().map(LemmaPoly::from).collect(),
                };
                if !self.used.contains(&lemma) && *count < self.limits.instances * 8 {
                    *count += 1;
                    lemmas.push(lemma);
                }
            }
        }
        lemmas
    }

    fn argument(&self, term: TermId, place: &Place) -> Option<Poly> {
        match (self.arena.term(term), place) {
            (TermNode::App { function, args }, Place::Function(symbol, position))
                if function.0 == *symbol =>
            {
                args.get(*position).cloned()
            }
            (TermNode::Select { map, key }, Place::Map(root, position))
                if self.roots(*map).contains(root) =>
            {
                key.get(*position).cloned()
            }
            _ => None,
        }
    }

    fn roots(&self, map: MapId) -> BTreeSet<MapId> {
        let mut out = BTreeSet::new();
        map_roots(self.arena, map, &mut out);
        out
    }

    /// Factors of the monomials whose value in the model is not the product of the factors.
    fn wrong_products(values: &Values) -> BTreeSet<TermId> {
        values
            .monomials
            .iter()
            .filter(|(monomial, value)| monomial.len() > 1 && **value != values.product(monomial))
            .flat_map(|(monomial, _)| monomial.iter().copied())
            .collect()
    }

    /// Products of decided constraints that involve a monomial the model gets wrong.
    fn products(&self, involved: &BTreeSet<TermId>) -> Vec<Lemma> {
        if involved.is_empty() {
            return Vec::new();
        }
        let mut factors: Vec<(FormulaId, bool)> = Vec::new();
        let mut equalities: Vec<FormulaId> = Vec::new();
        for (atom, value) in &self.decisions {
            let Some(found) = constraint(self.arena, *atom, *value) else {
                continue;
            };
            let touches = found
                .poly
                .monomials()
                .any(|(monomial, _)| monomial.iter().any(|term| involved.contains(term)));
            if !touches {
                continue;
            }
            if found.equality {
                equalities.push(*atom);
            } else {
                factors.push((*atom, *value));
            }
        }
        let mut lemmas = Vec::new();
        for atom in equalities.into_iter().take(16) {
            for term in involved {
                lemmas.push(Lemma::EqualProduct {
                    atom,
                    factor: LemmaPoly::from(&Poly::term(*term)),
                });
            }
        }
        for (index, (left, left_holds)) in factors.iter().enumerate().take(24) {
            for (right, right_holds) in factors[index..].iter().take(24) {
                lemmas.push(Lemma::Product {
                    left: *left,
                    left_holds: *left_holds,
                    right: *right,
                    right_holds: *right_holds,
                });
            }
        }
        lemmas
    }
}

struct Values {
    monomials: BTreeMap<Monomial, Rational>,
}

impl Values {
    fn new(model: HashMap<Monomial, Rational>) -> Self {
        Self {
            monomials: model.into_iter().collect(),
        }
    }

    fn term(&self, term: TermId) -> Rational {
        self.monomials
            .get(&vec![term])
            .cloned()
            .unwrap_or_else(Rational::zero)
    }

    fn product(&self, monomial: &Monomial) -> Rational {
        let mut out = Rational::one();
        for term in monomial {
            out = &out * &self.term(*term);
        }
        out
    }

    fn poly(&self, poly: &Poly) -> Rational {
        let mut out = poly.constant_part().clone();
        for (monomial, coefficient) in poly.monomials() {
            let value = self
                .monomials
                .get(monomial)
                .cloned()
                .unwrap_or_else(|| self.product(monomial));
            out += &(&value * coefficient);
        }
        out
    }
}

fn map_roots(arena: &Arena, map: MapId, out: &mut BTreeSet<MapId>) {
    match arena.map(map) {
        MapNode::Var { .. } | MapNode::Empty { .. } => {
            out.insert(map);
        }
        MapNode::Store { map, .. } => map_roots(arena, *map, out),
        MapNode::Ite { then, els, .. } => {
            map_roots(arena, *then, out);
            map_roots(arena, *els, out);
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Place {
    Function(u32, usize),
    Map(MapId, usize),
}

/// Argument positions at which bound variables occur directly.
#[derive(Default)]
struct Occurrences {
    places: BTreeMap<TermId, BTreeSet<Place>>,
}

impl Occurrences {
    fn args(&mut self, arena: &Arena, args: &[Poly], place: impl Fn(usize) -> Vec<Place>) {
        for (position, arg) in args.iter().enumerate() {
            if let Some(term) = arg.as_term()
                && matches!(arena.term(term), TermNode::Bound { .. })
            {
                self.places.entry(term).or_default().extend(place(position));
            }
            self.poly(arena, arg);
        }
    }

    fn poly(&mut self, arena: &Arena, poly: &Poly) {
        for (monomial, _) in poly.monomials() {
            for term in monomial {
                match arena.term(*term) {
                    TermNode::App { function, args } => {
                        let symbol = function.0;
                        self.args(arena, args, |position| {
                            vec![Place::Function(symbol, position)]
                        });
                    }
                    TermNode::Select { map, key } => {
                        let mut roots = BTreeSet::new();
                        map_roots(arena, *map, &mut roots);
                        self.args(arena, key, |position| {
                            roots
                                .iter()
                                .map(|root| Place::Map(*root, position))
                                .collect()
                        });
                        self.map(arena, *map);
                    }
                    TermNode::Sum { map } => self.map(arena, *map),
                    TermNode::Ite {
                        cond, then, els, ..
                    } => {
                        self.formula(arena, *cond);
                        self.poly(arena, then);
                        self.poly(arena, els);
                    }
                    TermNode::Div { left, right } | TermNode::Rem { left, right } => {
                        self.poly(arena, left);
                        self.poly(arena, right);
                    }
                    TermNode::Var { .. } | TermNode::Bound { .. } | TermNode::Witness { .. } => {}
                }
            }
        }
    }

    fn map(&mut self, arena: &Arena, map: MapId) {
        match arena.map(map) {
            MapNode::Store { map, key, value } => {
                self.map(arena, *map);
                for part in key {
                    self.poly(arena, part);
                }
                self.poly(arena, value);
            }
            MapNode::Ite { cond, then, els } => {
                self.formula(arena, *cond);
                self.map(arena, *then);
                self.map(arena, *els);
            }
            MapNode::Var { .. } | MapNode::Empty { .. } => {}
        }
    }

    fn formula(&mut self, arena: &Arena, formula: FormulaId) {
        match arena.formula(formula) {
            FormulaNode::True | FormulaNode::False | FormulaNode::Bool(_) => {}
            FormulaNode::Le(poly) | FormulaNode::Eq(poly) => self.poly(arena, poly),
            FormulaNode::Pred { predicate, args } => {
                let symbol = predicate.0;
                self.args(arena, args, |position| {
                    vec![Place::Function(symbol, position)]
                });
            }
            FormulaNode::Not(inner) => self.formula(arena, *inner),
            FormulaNode::And(parts) | FormulaNode::Or(parts) => {
                for part in parts {
                    self.formula(arena, *part);
                }
            }
            FormulaNode::Iff(a, b) => {
                self.formula(arena, *a);
                self.formula(arena, *b);
            }
            FormulaNode::Forall { body, .. } => self.formula(arena, *body),
        }
    }
}

/// A guarded store shares the preceding map with the unchanged branch.
/// Queue each store's keys once across all relevant lookups and sums.
/// Only the set of reachable terms matters, not their multiplicities.
fn map_keys<'a>(
    arena: &'a Arena,
    root: MapId,
    visited: &mut BTreeSet<MapId>,
    queue: &mut Vec<&'a Poly>,
) {
    let mut pending = vec![root];
    while let Some(id) = pending.pop() {
        if !visited.insert(id) {
            continue;
        }
        match arena.map(id) {
            MapNode::Store { map, key, .. } => {
                queue.extend(key);
                pending.push(*map);
            }
            MapNode::Ite { then, els, .. } => pending.extend([*els, *then]),
            MapNode::Var { .. } | MapNode::Empty { .. } => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_maps_contribute_every_store_key_only_once() {
        let mut arena = Arena::new();
        let cond = arena.predicate("enabled");
        let mut map = arena.map_empty(Sort::Int);
        let mut keys = Vec::new();
        for i in 0..18 {
            let enabled = arena.pred(cond, vec![Poly::int(i)]);
            let key = Poly::term(arena.var(&format!("key{i}"), Sort::Int));
            let stored = arena.store(map, vec![key.clone()], Poly::int(i));
            map = arena.map_ite(enabled, stored, map);
            keys.push(key);
        }
        // A different store on each arm, both sharing the complete prefix.
        let left = arena.store(map, vec![Poly::int(42)], Poly::int(1));
        let right = arena.store(map, vec![Poly::int(43)], Poly::int(2));
        let condition = arena.pred(cond, vec![Poly::int(18)]);
        let root = arena.map_ite(condition, left, right);
        let mut visited = BTreeSet::new();
        let mut queued = Vec::new();
        map_keys(&arena, root, &mut visited, &mut queued);
        map_keys(&arena, map, &mut visited, &mut queued);
        keys.reverse();
        keys.insert(0, Poly::int(42));
        keys.push(Poly::int(43));
        assert_eq!(queued, keys.iter().collect::<Vec<_>>());
        assert_eq!(visited.len(), 1 + 18 * 2 + 3);
    }
}
