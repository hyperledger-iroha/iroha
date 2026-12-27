//! Terms and formulas of the obligation logic.
//!
//! Everything lives in one hash-consed [`Arena`], so structurally equal objects have equal
//! identities and the kernel compares identities. Constructors normalize, and every normalization
//! preserves the meaning of section 5 of `specs/kotodama_verification.md`:
//!
//! * numeric expressions are polynomials over base terms with exact rational coefficients;
//! * `t < 0` is stored as `not (-t <= 0)`, so the only arithmetic atoms are `p <= 0` and `p = 0`;
//! * atoms are scaled to coprime integer coefficients, and atoms over integer terms are tightened
//!   to an integer constant.

use crate::rational::{Rational, gcd};
use num_bigint::BigInt;
use num_traits::{One, Zero};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Sort of a numeric term. Opaque values with equality are integers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Sort {
    /// Integers.
    Int,
    /// Exact rationals.
    Rat,
}

macro_rules! identity {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(pub(crate) u32);

        impl $name {
            /// Position in the arena.
            #[must_use]
            pub const fn index(self) -> usize {
                self.0 as usize
            }
        }
    };
}

identity!(
    /// Identity of a base term.
    TermId
);
identity!(
    /// Identity of a finite map.
    MapId
);
identity!(
    /// Identity of a formula.
    FormulaId
);
identity!(
    /// Identity of an uninterpreted function or predicate symbol.
    SymbolId
);

/// Product of base terms, sorted, with repetition. The empty product is the constant one.
pub type Monomial = Vec<TermId>;

/// A polynomial with exact rational coefficients, in normal form: monomials are sorted and have
/// nonzero coefficients.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Poly {
    terms: BTreeMap<Monomial, Rational>,
    constant: Rational,
}

impl Poly {
    /// The constant polynomial.
    #[must_use]
    pub fn constant(value: Rational) -> Self {
        Self {
            terms: BTreeMap::new(),
            constant: value,
        }
    }

    /// The integer constant polynomial.
    #[must_use]
    pub fn int(value: i64) -> Self {
        Self::constant(Rational::from(value))
    }

    /// Zero.
    #[must_use]
    pub fn zero() -> Self {
        Self::int(0)
    }

    /// One base term.
    #[must_use]
    pub fn term(term: TermId) -> Self {
        Self {
            terms: BTreeMap::from([(vec![term], Rational::one())]),
            constant: Rational::zero(),
        }
    }

    /// Nonconstant monomials with their coefficients, in order.
    pub fn monomials(&self) -> impl Iterator<Item = (&Monomial, &Rational)> {
        self.terms.iter()
    }

    /// Constant coefficient.
    #[must_use]
    pub const fn constant_part(&self) -> &Rational {
        &self.constant
    }

    /// The value, when the polynomial is constant.
    #[must_use]
    pub fn as_constant(&self) -> Option<&Rational> {
        self.terms.is_empty().then_some(&self.constant)
    }

    /// The single base term, when the polynomial is exactly one term.
    #[must_use]
    pub fn as_term(&self) -> Option<TermId> {
        if !self.constant.is_zero() || self.terms.len() != 1 {
            return None;
        }
        let (monomial, coefficient) = self.terms.iter().next()?;
        (monomial.len() == 1 && *coefficient == Rational::one()).then(|| monomial[0])
    }

    fn add_monomial(&mut self, monomial: Monomial, coefficient: &Rational) {
        if coefficient.is_zero() {
            return;
        }
        let entry = self.terms.entry(monomial).or_insert_with(Rational::zero);
        *entry += coefficient;
        if entry.is_zero() {
            self.terms.retain(|_, value| !value.is_zero());
        }
    }

    /// Sum.
    #[must_use]
    pub fn add(&self, other: &Self) -> Self {
        let mut out = self.clone();
        out.constant += &other.constant;
        for (monomial, coefficient) in &other.terms {
            out.add_monomial(monomial.clone(), coefficient);
        }
        out
    }

    /// Difference.
    #[must_use]
    pub fn sub(&self, other: &Self) -> Self {
        self.add(&other.neg())
    }

    /// Negation.
    #[must_use]
    pub fn neg(&self) -> Self {
        self.scale(&Rational::from(-1))
    }

    /// Multiplication by a constant.
    #[must_use]
    pub fn scale(&self, factor: &Rational) -> Self {
        if factor.is_zero() {
            return Self::zero();
        }
        Self {
            terms: self
                .terms
                .iter()
                .map(|(monomial, value)| (monomial.clone(), value * factor))
                .collect(),
            constant: &self.constant * factor,
        }
    }

    /// Product.
    #[must_use]
    pub fn mul(&self, other: &Self) -> Self {
        let mut out = other.scale(&self.constant);
        for (left, left_value) in &self.terms {
            out.add_monomial(left.clone(), &(left_value * &other.constant));
            for (right, right_value) in &other.terms {
                let mut monomial = left.clone();
                monomial.extend_from_slice(right);
                monomial.sort_unstable();
                out.add_monomial(monomial, &(left_value * right_value));
            }
        }
        out
    }

    /// The polynomial without its constant.
    #[must_use]
    pub fn linear_part(&self) -> Self {
        Self {
            terms: self.terms.clone(),
            constant: Rational::zero(),
        }
    }
}

/// A base term.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum TermNode {
    /// Free constant.
    Var {
        /// Unique name.
        name: String,
        /// Sort.
        sort: Sort,
    },
    /// Variable bound by exactly one quantifier.
    Bound {
        /// Unique number.
        unique: u32,
        /// Sort.
        sort: Sort,
    },
    /// Uninterpreted function application.
    App {
        /// Function symbol.
        function: SymbolId,
        /// Arguments.
        args: Vec<Poly>,
    },
    /// Map lookup; absent keys read as zero.
    Select {
        /// Map.
        map: MapId,
        /// Key components.
        key: Vec<Poly>,
    },
    /// Sum of all values of a finite map.
    Sum {
        /// Map.
        map: MapId,
    },
    /// Conditional.
    Ite {
        /// Condition.
        cond: FormulaId,
        /// Value when the condition holds.
        then: Poly,
        /// Value otherwise.
        els: Poly,
        /// Sort.
        sort: Sort,
    },
    /// Integer quotient truncated toward zero.
    Div {
        /// Dividend.
        left: Poly,
        /// Divisor.
        right: Poly,
    },
    /// Remainder paired with [`TermNode::Div`].
    Rem {
        /// Dividend.
        left: Poly,
        /// Divisor.
        right: Poly,
    },
    /// A value at which the universal formula fails, if there is one.
    Witness {
        /// The universal formula.
        forall: FormulaId,
        /// Position of the bound variable.
        position: u32,
        /// Sort.
        sort: Sort,
    },
}

/// A finitely supported map from key tuples to numbers.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum MapNode {
    /// Free map constant.
    Var {
        /// Unique name.
        name: String,
        /// Sort of the values.
        sort: Sort,
        /// Every value is at least zero.
        nonnegative: bool,
    },
    /// The map without entries.
    Empty {
        /// Sort of the values.
        sort: Sort,
    },
    /// Point update.
    Store {
        /// Updated map.
        map: MapId,
        /// Key components.
        key: Vec<Poly>,
        /// New value.
        value: Poly,
    },
    /// Conditional.
    Ite {
        /// Condition.
        cond: FormulaId,
        /// Map when the condition holds.
        then: MapId,
        /// Map otherwise.
        els: MapId,
    },
}

/// A formula.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum FormulaNode {
    /// Truth.
    True,
    /// Falsity.
    False,
    /// `p <= 0`.
    Le(Poly),
    /// `p = 0`.
    Eq(Poly),
    /// Propositional constant.
    Bool(String),
    /// Uninterpreted predicate application.
    Pred {
        /// Predicate symbol.
        predicate: SymbolId,
        /// Arguments.
        args: Vec<Poly>,
    },
    /// Negation.
    Not(FormulaId),
    /// Conjunction.
    And(Vec<FormulaId>),
    /// Disjunction.
    Or(Vec<FormulaId>),
    /// Equivalence.
    Iff(FormulaId, FormulaId),
    /// Universal quantification over the bound terms.
    Forall {
        /// Bound variables.
        bound: Vec<TermId>,
        /// Body.
        body: FormulaId,
    },
}

/// An uninterpreted symbol.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Symbol {
    /// Unique name.
    pub name: String,
    /// Sort of an application; `None` for a predicate.
    pub sort: Option<Sort>,
}

/// Hash-consed storage of terms, maps and formulas.
#[derive(Clone, Debug, Default)]
pub struct Arena {
    terms: Vec<TermNode>,
    term_ids: HashMap<TermNode, TermId>,
    maps: Vec<MapNode>,
    map_ids: HashMap<MapNode, MapId>,
    formulas: Vec<FormulaNode>,
    formula_ids: HashMap<FormulaNode, FormulaId>,
    symbols: Vec<Symbol>,
    symbol_ids: HashMap<Symbol, SymbolId>,
    next_bound: u32,
    // Interned nodes are immutable. IDs are meaningful only inside this arena.
    closedness: Closedness,
}

fn intern<K: Clone + Eq + std::hash::Hash, I: Copy>(
    nodes: &mut Vec<K>,
    ids: &mut HashMap<K, I>,
    node: K,
    make: impl FnOnce(u32) -> I,
) -> I {
    if let Some(id) = ids.get(&node) {
        return *id;
    }
    let id = make(u32::try_from(nodes.len()).expect("arena identities fit u32"));
    nodes.push(node.clone());
    ids.insert(node, id);
    id
}

impl Arena {
    /// An empty arena.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of base terms.
    #[must_use]
    pub const fn term_count(&self) -> usize {
        self.terms.len()
    }

    /// Number of formulas.
    #[must_use]
    pub const fn formula_count(&self) -> usize {
        self.formulas.len()
    }

    /// Definition of a base term.
    #[must_use]
    pub fn term(&self, id: TermId) -> &TermNode {
        &self.terms[id.index()]
    }

    /// Definition of a map.
    #[must_use]
    pub fn map(&self, id: MapId) -> &MapNode {
        &self.maps[id.index()]
    }

    /// Definition of a formula.
    #[must_use]
    pub fn formula(&self, id: FormulaId) -> &FormulaNode {
        &self.formulas[id.index()]
    }

    /// Definition of a symbol.
    #[must_use]
    pub fn symbol(&self, id: SymbolId) -> &Symbol {
        &self.symbols[id.index()]
    }

    /// Free constants, in creation order.
    pub fn free_constants(&self) -> impl Iterator<Item = TermId> + '_ {
        self.terms
            .iter()
            .enumerate()
            .filter(|(_, node)| matches!(node, TermNode::Var { .. }))
            .filter_map(|(index, _)| u32::try_from(index).ok().map(TermId))
    }

    /// Sort of a base term.
    #[must_use]
    pub fn sort(&self, id: TermId) -> Sort {
        match self.term(id) {
            TermNode::Var { sort, .. }
            | TermNode::Bound { sort, .. }
            | TermNode::Ite { sort, .. }
            | TermNode::Witness { sort, .. } => *sort,
            TermNode::App { function, .. } => self.symbol(*function).sort.unwrap_or(Sort::Rat),
            TermNode::Select { map, .. } | TermNode::Sum { map } => self.map_sort(*map),
            TermNode::Div { .. } | TermNode::Rem { .. } => Sort::Int,
        }
    }

    /// Sort of a map's values.
    #[must_use]
    pub fn map_sort(&self, id: MapId) -> Sort {
        let mut id = id;
        loop {
            match self.map(id) {
                MapNode::Var { sort, .. } | MapNode::Empty { sort } => return *sort,
                MapNode::Store { map, .. } => id = *map,
                MapNode::Ite { then, .. } => id = *then,
            }
        }
    }

    /// Whether every base term of the polynomial is an integer.
    #[must_use]
    pub fn over_integers(&self, poly: &Poly) -> bool {
        poly.monomials()
            .all(|(monomial, _)| monomial.iter().all(|term| self.sort(*term) == Sort::Int))
    }

    /// Whether the polynomial is integer valued: integer terms, coefficients and constant.
    #[must_use]
    pub fn integer_valued(&self, poly: &Poly) -> bool {
        self.over_integers(poly)
            && poly.constant.is_integer()
            && poly.monomials().all(|(_, value)| value.is_integer())
    }

    fn intern_term(&mut self, node: TermNode) -> TermId {
        intern(&mut self.terms, &mut self.term_ids, node, TermId)
    }

    fn intern_map(&mut self, node: MapNode) -> MapId {
        intern(&mut self.maps, &mut self.map_ids, node, MapId)
    }

    fn intern_formula(&mut self, node: FormulaNode) -> FormulaId {
        intern(&mut self.formulas, &mut self.formula_ids, node, FormulaId)
    }

    // ----- symbols, terms -------------------------------------------------------------------

    /// Uninterpreted function symbol.
    pub fn function(&mut self, name: &str, sort: Sort) -> SymbolId {
        let symbol = Symbol {
            name: name.to_owned(),
            sort: Some(sort),
        };
        intern(&mut self.symbols, &mut self.symbol_ids, symbol, SymbolId)
    }

    /// Uninterpreted predicate symbol.
    pub fn predicate(&mut self, name: &str) -> SymbolId {
        let symbol = Symbol {
            name: name.to_owned(),
            sort: None,
        };
        intern(&mut self.symbols, &mut self.symbol_ids, symbol, SymbolId)
    }

    /// Free constant.
    pub fn var(&mut self, name: &str, sort: Sort) -> TermId {
        self.intern_term(TermNode::Var {
            name: name.to_owned(),
            sort,
        })
    }

    /// Fresh bound variable.
    pub fn bound(&mut self, sort: Sort) -> TermId {
        let unique = self.next_bound;
        self.next_bound += 1;
        self.intern_term(TermNode::Bound { unique, sort })
    }

    /// Function application.
    pub fn app(&mut self, function: SymbolId, args: Vec<Poly>) -> Poly {
        Poly::term(self.intern_term(TermNode::App { function, args }))
    }

    /// Conditional value.
    pub fn ite(&mut self, cond: FormulaId, then: Poly, els: Poly) -> Poly {
        if then == els || cond == self.truth() {
            return then;
        }
        if cond == self.falsity() {
            return els;
        }
        if let FormulaNode::Not(inner) = *self.formula(cond) {
            return self.ite(inner, els, then);
        }
        let sort = if self.integer_valued(&then) && self.integer_valued(&els) {
            Sort::Int
        } else {
            Sort::Rat
        };
        Poly::term(self.intern_term(TermNode::Ite {
            cond,
            then,
            els,
            sort,
        }))
    }

    /// Truncated quotient.
    pub fn div(&mut self, left: Poly, right: Poly) -> TermId {
        self.intern_term(TermNode::Div { left, right })
    }

    /// Remainder of the truncated quotient.
    pub fn rem(&mut self, left: Poly, right: Poly) -> TermId {
        self.intern_term(TermNode::Rem { left, right })
    }

    /// Map lookup, simplified when the key is syntactically the stored key or the map is empty.
    pub fn select(&mut self, map: MapId, key: Vec<Poly>) -> Poly {
        match self.map(map) {
            MapNode::Empty { .. } => return Poly::zero(),
            MapNode::Store {
                key: stored, value, ..
            } if *stored == key => return value.clone(),
            _ => {}
        }
        Poly::term(self.intern_term(TermNode::Select { map, key }))
    }

    /// Sum of a map.
    pub fn sum(&mut self, map: MapId) -> Poly {
        if matches!(self.map(map), MapNode::Empty { .. }) {
            return Poly::zero();
        }
        Poly::term(self.intern_term(TermNode::Sum { map }))
    }

    /// Witness term of a universal formula.
    pub(crate) fn witness(&mut self, forall: FormulaId, position: u32, sort: Sort) -> TermId {
        self.intern_term(TermNode::Witness {
            forall,
            position,
            sort,
        })
    }

    // ----- maps -----------------------------------------------------------------------------

    /// Free map constant.
    pub fn map_var(&mut self, name: &str, sort: Sort, nonnegative: bool) -> MapId {
        self.intern_map(MapNode::Var {
            name: name.to_owned(),
            sort,
            nonnegative,
        })
    }

    /// Empty map.
    pub fn map_empty(&mut self, sort: Sort) -> MapId {
        self.intern_map(MapNode::Empty { sort })
    }

    /// Point update.
    ///
    /// # Panics
    /// Panics when a map of integers would receive a value that is not integer valued: integer
    /// atoms over lookups rely on that invariant.
    pub fn store(&mut self, map: MapId, key: Vec<Poly>, value: Poly) -> MapId {
        assert!(
            self.map_sort(map) == Sort::Rat || self.integer_valued(&value),
            "an integer map stores integer values"
        );
        self.intern_map(MapNode::Store { map, key, value })
    }

    /// Conditional map.
    ///
    /// # Panics
    /// Panics when the branches have different value sorts.
    pub fn map_ite(&mut self, cond: FormulaId, then: MapId, els: MapId) -> MapId {
        if then == els || cond == self.truth() {
            return then;
        }
        if cond == self.falsity() {
            return els;
        }
        assert_eq!(
            self.map_sort(then),
            self.map_sort(els),
            "conditional maps have one value sort"
        );
        self.intern_map(MapNode::Ite { cond, then, els })
    }

    // ----- formulas -------------------------------------------------------------------------

    /// Truth.
    pub fn truth(&mut self) -> FormulaId {
        self.intern_formula(FormulaNode::True)
    }

    /// Falsity.
    pub fn falsity(&mut self) -> FormulaId {
        self.intern_formula(FormulaNode::False)
    }

    /// Boolean constant.
    pub fn boolean(&mut self, value: bool) -> FormulaId {
        if value { self.truth() } else { self.falsity() }
    }

    /// Propositional constant.
    pub fn bool_var(&mut self, name: &str) -> FormulaId {
        self.intern_formula(FormulaNode::Bool(name.to_owned()))
    }

    /// Predicate application.
    pub fn pred(&mut self, predicate: SymbolId, args: Vec<Poly>) -> FormulaId {
        self.intern_formula(FormulaNode::Pred { predicate, args })
    }

    /// Scale to coprime integer coefficients of the nonconstant part.
    fn primitive(poly: &Poly) -> Poly {
        let mut lcm = BigInt::one();
        for (_, value) in poly.monomials() {
            let g = gcd(&lcm, value.denom());
            lcm = &lcm * (value.denom() / g);
        }
        let mut common = BigInt::zero();
        for (_, value) in poly.monomials() {
            common = gcd(&common, &(value.numer() * (&lcm / value.denom())));
        }
        if common.is_zero() {
            return poly.clone();
        }
        poly.scale(&Rational::new(lcm, common).expect("nonzero common factor"))
    }

    /// `p <= 0`.
    pub fn le_zero(&mut self, poly: &Poly) -> FormulaId {
        if let Some(value) = poly.as_constant() {
            let holds = !value.is_positive();
            return self.boolean(holds);
        }
        let mut poly = Self::primitive(poly);
        if self.over_integers(&poly) {
            poly.constant = Rational::from(poly.constant.ceil());
        }
        self.intern_formula(FormulaNode::Le(poly))
    }

    /// `p < 0`.
    pub fn lt_zero(&mut self, poly: &Poly) -> FormulaId {
        if let Some(value) = poly.as_constant() {
            let holds = value.is_negative();
            return self.boolean(holds);
        }
        let poly = Self::primitive(poly);
        if self.over_integers(&poly) {
            let mut tightened = poly;
            tightened.constant = Rational::from(tightened.constant.floor() + BigInt::one());
            return self.intern_formula(FormulaNode::Le(tightened));
        }
        let reverse = self.le_zero(&poly.neg());
        self.not(reverse)
    }

    /// `p = 0`.
    pub fn eq_zero(&mut self, poly: &Poly) -> FormulaId {
        if let Some(value) = poly.as_constant() {
            let holds = value.is_zero();
            return self.boolean(holds);
        }
        let mut poly = Self::primitive(poly);
        if self.over_integers(&poly) && !poly.constant.is_integer() {
            return self.falsity();
        }
        let leading_negative = poly
            .monomials()
            .next()
            .is_some_and(|(_, value)| value.is_negative());
        if leading_negative {
            poly = poly.neg();
        }
        self.intern_formula(FormulaNode::Eq(poly))
    }

    /// `a <= b`.
    pub fn le(&mut self, a: &Poly, b: &Poly) -> FormulaId {
        self.le_zero(&a.sub(b))
    }

    /// `a < b`.
    pub fn lt(&mut self, a: &Poly, b: &Poly) -> FormulaId {
        self.lt_zero(&a.sub(b))
    }

    /// `a = b`.
    pub fn eq(&mut self, a: &Poly, b: &Poly) -> FormulaId {
        self.eq_zero(&a.sub(b))
    }

    /// Componentwise equality of two key tuples.
    pub fn eq_tuple(&mut self, a: &[Poly], b: &[Poly]) -> FormulaId {
        if a.len() != b.len() {
            return self.falsity();
        }
        let parts = a.iter().zip(b).map(|(x, y)| self.eq(x, y)).collect();
        self.and(parts)
    }

    /// Negation.
    pub fn not(&mut self, formula: FormulaId) -> FormulaId {
        match *self.formula(formula) {
            FormulaNode::True => self.falsity(),
            FormulaNode::False => self.truth(),
            FormulaNode::Not(inner) => inner,
            _ => self.intern_formula(FormulaNode::Not(formula)),
        }
    }

    fn junction(&mut self, parts: Vec<FormulaId>, conjunction: bool) -> FormulaId {
        let mut flat = Vec::with_capacity(parts.len());
        let mut seen = BTreeSet::new();
        for part in parts {
            let inner = match (self.formula(part), conjunction) {
                (FormulaNode::And(inner), true) | (FormulaNode::Or(inner), false) => inner.clone(),
                _ => vec![part],
            };
            for formula in inner {
                match (self.formula(formula), conjunction) {
                    (FormulaNode::True, true) | (FormulaNode::False, false) => {}
                    (FormulaNode::False, true) | (FormulaNode::True, false) => {
                        return self.boolean(!conjunction);
                    }
                    _ => {
                        if seen.insert(formula) {
                            flat.push(formula);
                        }
                    }
                }
            }
        }
        match flat.len() {
            0 => self.boolean(conjunction),
            1 => flat[0],
            _ => self.intern_formula(if conjunction {
                FormulaNode::And(flat)
            } else {
                FormulaNode::Or(flat)
            }),
        }
    }

    /// Conjunction.
    pub fn and(&mut self, parts: Vec<FormulaId>) -> FormulaId {
        self.junction(parts, true)
    }

    /// Disjunction.
    pub fn or(&mut self, parts: Vec<FormulaId>) -> FormulaId {
        self.junction(parts, false)
    }

    /// Implication.
    pub fn implies(&mut self, a: FormulaId, b: FormulaId) -> FormulaId {
        let negated = self.not(a);
        self.or(vec![negated, b])
    }

    /// Equivalence.
    pub fn iff(&mut self, a: FormulaId, b: FormulaId) -> FormulaId {
        if a == b {
            return self.truth();
        }
        match (self.formula(a).clone(), self.formula(b).clone()) {
            (FormulaNode::True, _) => b,
            (_, FormulaNode::True) => a,
            (FormulaNode::False, _) => self.not(b),
            (_, FormulaNode::False) => self.not(a),
            _ => {
                let (a, b) = if a <= b { (a, b) } else { (b, a) };
                self.intern_formula(FormulaNode::Iff(a, b))
            }
        }
    }

    /// Conditional formula.
    pub fn ite_formula(&mut self, cond: FormulaId, then: FormulaId, els: FormulaId) -> FormulaId {
        let first = self.implies(cond, then);
        let second = self.or(vec![cond, els]);
        self.and(vec![first, second])
    }

    /// Universal quantification. Without bound variables this is the body.
    pub fn forall(&mut self, bound: Vec<TermId>, body: FormulaId) -> FormulaId {
        if bound.is_empty() || matches!(self.formula(body), FormulaNode::True | FormulaNode::False)
        {
            return body;
        }
        self.intern_formula(FormulaNode::Forall { bound, body })
    }

    /// Existential quantification.
    pub fn exists(&mut self, bound: Vec<TermId>, body: FormulaId) -> FormulaId {
        let negated = self.not(body);
        let all = self.forall(bound, negated);
        self.not(all)
    }

    // ----- closedness -----------------------------------------------------------------------

    /// Whether the polynomial mentions no bound variable at all.
    #[must_use]
    pub fn is_ground(&self, poly: &Poly) -> bool {
        Closedness::default().poly(self, poly, &BTreeSet::new())
    }

    /// Whether every bound variable of the formula occurs under its own quantifier.
    #[must_use]
    pub fn is_closed(&self, formula: FormulaId) -> bool {
        Closedness::default().formula(self, formula, &BTreeSet::new())
    }

    /// Reuse the empty-scope walk across certificates on this append-only DAG.
    /// No result from a nonempty binder environment enters the cache. Taking
    /// the cache out temporarily keeps the node table immutable during the walk.
    pub(crate) fn check_closed(&mut self, id: FormulaId) -> bool {
        let mut memo = std::mem::take(&mut self.closedness);
        let result = memo.formula(self, id, &BTreeSet::new());
        self.closedness = memo;
        result
    }

    // ----- substitution ---------------------------------------------------------------------

    /// Replace bound variables in a formula.
    pub fn substitute(&mut self, formula: FormulaId, with: &BTreeMap<TermId, Poly>) -> FormulaId {
        let mut memo = Substitution {
            with,
            formulas: HashMap::new(),
            terms: HashMap::new(),
            maps: HashMap::new(),
        };
        memo.formula(self, formula)
    }
}

/// Scope check. Results are cached only for the empty scope, which is where sharing matters.
#[derive(Clone, Debug, Default)]
struct Closedness {
    terms: HashMap<TermId, bool>,
    maps: HashMap<MapId, bool>,
    formulas: HashMap<FormulaId, bool>,
}

impl Closedness {
    fn poly(&mut self, arena: &Arena, poly: &Poly, scope: &BTreeSet<TermId>) -> bool {
        poly.monomials()
            .all(|(monomial, _)| monomial.iter().all(|term| self.term(arena, *term, scope)))
    }

    fn polys(&mut self, arena: &Arena, polys: &[Poly], scope: &BTreeSet<TermId>) -> bool {
        polys.iter().all(|poly| self.poly(arena, poly, scope))
    }

    fn term(&mut self, arena: &Arena, id: TermId, scope: &BTreeSet<TermId>) -> bool {
        if scope.is_empty()
            && let Some(known) = self.terms.get(&id)
        {
            return *known;
        }
        let closed = match arena.term(id) {
            TermNode::Var { .. } => true,
            TermNode::Bound { .. } => scope.contains(&id),
            TermNode::App { args, .. } => self.polys(arena, args, scope),
            TermNode::Select { map, key } => {
                self.map(arena, *map, scope) && self.polys(arena, key, scope)
            }
            TermNode::Sum { map } => self.map(arena, *map, scope),
            TermNode::Ite {
                cond, then, els, ..
            } => {
                self.formula(arena, *cond, scope)
                    && self.poly(arena, then, scope)
                    && self.poly(arena, els, scope)
            }
            TermNode::Div { left, right } | TermNode::Rem { left, right } => {
                self.poly(arena, left, scope) && self.poly(arena, right, scope)
            }
            TermNode::Witness { forall, .. } => self.formula(arena, *forall, scope),
        };
        if scope.is_empty() {
            self.terms.insert(id, closed);
        }
        closed
    }

    fn map(&mut self, arena: &Arena, id: MapId, scope: &BTreeSet<TermId>) -> bool {
        if scope.is_empty()
            && let Some(known) = self.maps.get(&id)
        {
            return *known;
        }
        let closed = match arena.map(id) {
            MapNode::Var { .. } | MapNode::Empty { .. } => true,
            MapNode::Store { map, key, value } => {
                self.map(arena, *map, scope)
                    && self.polys(arena, key, scope)
                    && self.poly(arena, value, scope)
            }
            MapNode::Ite { cond, then, els } => {
                self.formula(arena, *cond, scope)
                    && self.map(arena, *then, scope)
                    && self.map(arena, *els, scope)
            }
        };
        if scope.is_empty() {
            self.maps.insert(id, closed);
        }
        closed
    }

    fn formula(&mut self, arena: &Arena, id: FormulaId, scope: &BTreeSet<TermId>) -> bool {
        if scope.is_empty()
            && let Some(known) = self.formulas.get(&id)
        {
            return *known;
        }
        let closed = match arena.formula(id) {
            FormulaNode::True | FormulaNode::False | FormulaNode::Bool(_) => true,
            FormulaNode::Le(poly) | FormulaNode::Eq(poly) => self.poly(arena, poly, scope),
            FormulaNode::Pred { args, .. } => self.polys(arena, args, scope),
            FormulaNode::Not(inner) => self.formula(arena, *inner, scope),
            FormulaNode::And(parts) | FormulaNode::Or(parts) => {
                parts.iter().all(|part| self.formula(arena, *part, scope))
            }
            FormulaNode::Iff(a, b) => {
                self.formula(arena, *a, scope) && self.formula(arena, *b, scope)
            }
            FormulaNode::Forall { bound, body } => {
                // Quantifying a free constant would let a substituted value capture it.
                let binds = bound
                    .iter()
                    .all(|variable| matches!(arena.term(*variable), TermNode::Bound { .. }));
                let mut inner = scope.clone();
                inner.extend(bound.iter().copied());
                binds && self.formula(arena, *body, &inner)
            }
        };
        if scope.is_empty() {
            self.formulas.insert(id, closed);
        }
        closed
    }
}

struct Substitution<'a> {
    with: &'a BTreeMap<TermId, Poly>,
    formulas: HashMap<FormulaId, FormulaId>,
    terms: HashMap<TermId, Poly>,
    maps: HashMap<MapId, MapId>,
}

impl Substitution<'_> {
    fn polys(&mut self, arena: &mut Arena, polys: &[Poly]) -> Vec<Poly> {
        polys.iter().map(|poly| self.poly(arena, poly)).collect()
    }

    fn poly(&mut self, arena: &mut Arena, poly: &Poly) -> Poly {
        let mut out = Poly::constant(poly.constant.clone());
        for (monomial, coefficient) in poly.monomials() {
            let mut product = Poly::constant(coefficient.clone());
            for term in monomial {
                let replaced = self.term(arena, *term);
                product = product.mul(&replaced);
            }
            out = out.add(&product);
        }
        out
    }

    fn term(&mut self, arena: &mut Arena, id: TermId) -> Poly {
        if let Some(poly) = self.with.get(&id) {
            return poly.clone();
        }
        if let Some(poly) = self.terms.get(&id) {
            return poly.clone();
        }
        let result = match arena.term(id).clone() {
            TermNode::Var { .. } | TermNode::Bound { .. } => Poly::term(id),
            TermNode::App { function, args } => {
                let args = self.polys(arena, &args);
                arena.app(function, args)
            }
            TermNode::Select { map, key } => {
                let map = self.map(arena, map);
                let key = self.polys(arena, &key);
                arena.select(map, key)
            }
            TermNode::Sum { map } => {
                let map = self.map(arena, map);
                arena.sum(map)
            }
            TermNode::Ite {
                cond, then, els, ..
            } => {
                let cond = self.formula(arena, cond);
                let then = self.poly(arena, &then);
                let els = self.poly(arena, &els);
                arena.ite(cond, then, els)
            }
            TermNode::Div { left, right } => {
                let left = self.poly(arena, &left);
                let right = self.poly(arena, &right);
                Poly::term(arena.div(left, right))
            }
            TermNode::Rem { left, right } => {
                let left = self.poly(arena, &left);
                let right = self.poly(arena, &right);
                Poly::term(arena.rem(left, right))
            }
            TermNode::Witness {
                forall,
                position,
                sort,
            } => {
                let forall = self.formula(arena, forall);
                Poly::term(arena.witness(forall, position, sort))
            }
        };
        self.terms.insert(id, result.clone());
        result
    }

    fn map(&mut self, arena: &mut Arena, id: MapId) -> MapId {
        if let Some(map) = self.maps.get(&id) {
            return *map;
        }
        let result = match arena.map(id).clone() {
            MapNode::Var { .. } | MapNode::Empty { .. } => id,
            MapNode::Store { map, key, value } => {
                let map = self.map(arena, map);
                let key = self.polys(arena, &key);
                let value = self.poly(arena, &value);
                arena.store(map, key, value)
            }
            MapNode::Ite { cond, then, els } => {
                let cond = self.formula(arena, cond);
                let then = self.map(arena, then);
                let els = self.map(arena, els);
                arena.map_ite(cond, then, els)
            }
        };
        self.maps.insert(id, result);
        result
    }

    fn formula(&mut self, arena: &mut Arena, id: FormulaId) -> FormulaId {
        if let Some(formula) = self.formulas.get(&id) {
            return *formula;
        }
        let result = match arena.formula(id).clone() {
            FormulaNode::True | FormulaNode::False | FormulaNode::Bool(_) => id,
            FormulaNode::Le(poly) => {
                let poly = self.poly(arena, &poly);
                arena.le_zero(&poly)
            }
            FormulaNode::Eq(poly) => {
                let poly = self.poly(arena, &poly);
                arena.eq_zero(&poly)
            }
            FormulaNode::Pred { predicate, args } => {
                let args = self.polys(arena, &args);
                arena.pred(predicate, args)
            }
            FormulaNode::Not(inner) => {
                let inner = self.formula(arena, inner);
                arena.not(inner)
            }
            FormulaNode::And(parts) => {
                let parts = parts
                    .iter()
                    .map(|part| self.formula(arena, *part))
                    .collect();
                arena.and(parts)
            }
            FormulaNode::Or(parts) => {
                let parts = parts
                    .iter()
                    .map(|part| self.formula(arena, *part))
                    .collect();
                arena.or(parts)
            }
            FormulaNode::Iff(a, b) => {
                let a = self.formula(arena, a);
                let b = self.formula(arena, b);
                arena.iff(a, b)
            }
            FormulaNode::Forall { bound, body } => {
                // The values are closed, so nothing is captured; a quantifier over the same
                // variable (nested, or copied into a value) keeps its own occurrences.
                let body = if bound
                    .iter()
                    .any(|variable| self.with.contains_key(variable))
                {
                    let mut with = self.with.clone();
                    with.retain(|variable, _| !bound.contains(variable));
                    arena.substitute(body, &with)
                } else {
                    self.formula(arena, body)
                };
                arena.forall(bound, body)
            }
        };
        self.formulas.insert(id, result);
        result
    }
}

#[cfg(test)]
#[expect(
    clippy::many_single_char_names,
    reason = "short names mirror the formulas"
)]
mod tests {
    use super::*;

    #[test]
    fn integer_atoms_are_tightened_and_shared() {
        let mut a = Arena::new();
        let x = Poly::term(a.var("x", Sort::Int));
        // 2x <= 1 is x <= 0, and x < 1 is the same atom.
        let left = a.le(&x.scale(&Rational::from(2)), &Poly::int(1));
        let right = a.lt(&x, &Poly::int(1));
        let plain = a.le(&x, &Poly::int(0));
        assert_eq!(left, plain);
        assert_eq!(right, plain);
        // 2x = 1 has no integer solution.
        let odd = a.eq(&x.scale(&Rational::from(2)), &Poly::int(1));
        assert_eq!(odd, a.falsity());
    }

    #[test]
    fn rational_strict_atoms_negate_the_reverse() {
        let mut a = Arena::new();
        let x = Poly::term(a.var("x", Sort::Rat));
        let strict = a.lt(&x, &Poly::int(1));
        let weak = a.le(&Poly::int(1), &x);
        assert_eq!(strict, a.not(weak));
        let half = a.eq(&x.scale(&Rational::from(2)), &Poly::int(1));
        assert_ne!(half, a.falsity());
    }

    #[test]
    fn products_expand_to_shared_monomials() {
        let mut a = Arena::new();
        let x = Poly::term(a.var("x", Sort::Int));
        let y = Poly::term(a.var("y", Sort::Int));
        let left = x.add(&y).mul(&x.sub(&y));
        let right = x.mul(&x).sub(&y.mul(&y));
        assert_eq!(left, right);
    }

    #[test]
    fn junctions_flatten_and_short_circuit() {
        let mut a = Arena::new();
        let p = a.bool_var("p");
        let q = a.bool_var("q");
        let t = a.truth();
        let f = a.falsity();
        let inner = a.and(vec![p, q]);
        assert_eq!(a.and(vec![t, inner, p]), inner);
        assert_eq!(a.and(vec![p, f]), f);
        assert_eq!(a.or(vec![p, t]), t);
        assert_eq!(a.or(vec![]), f);
        let np = a.not(p);
        assert_eq!(a.not(np), p);
        assert_eq!(a.iff(p, f), np);
    }

    #[test]
    fn closedness_is_scoped_to_immutable_nodes_and_empty_environments() {
        let mut a = Arena::new();
        let k = a.bound(Sort::Int);
        let map = a.map_var("balances", Sort::Int, true);
        let entries = a.store(map, vec![Poly::term(k)], Poly::int(10));
        let value = a.select(entries, vec![Poly::int(42)]);
        let body = a.le(&value, &Poly::int(5));
        let bound = a.forall(vec![k], body);
        // A closed quantifier does not close its bare body. Conversely,
        // checking the bare body first cannot invalidate the quantifier.
        let mut reverse = a.clone();
        assert!(a.check_closed(bound));
        assert!(!a.check_closed(body));
        assert!(!reverse.check_closed(body));
        assert!(reverse.check_closed(bound));
        let other = a.bound(Sort::Int);
        let unrelated = a.forall(vec![other], body);
        assert!(!a.check_closed(unrelated));
        let closed = a.substitute(body, &BTreeMap::from([(k, Poly::int(4))]));
        assert!(a.check_closed(closed));
        for id in [bound, body, unrelated, closed] {
            assert_eq!(a.check_closed(id), a.is_closed(id));
        }
    }

    #[test]
    fn cloned_arenas_do_not_share_new_closedness_results() {
        let mut a = Arena::new();
        let x = a.var("x", Sort::Int);
        let first = a.le(&Poly::term(x), &Poly::int(7));
        assert!(a.check_closed(first));
        let mut b = a.clone();
        let k = b.bound(Sort::Int);
        let closed = a.lt(&Poly::term(x), &Poly::int(4));
        let open = b.lt(&Poly::term(k), &Poly::int(4));
        assert_eq!(closed, open);
        assert!(a.check_closed(closed));
        assert!(!b.check_closed(open));
        assert!(a.check_closed(closed));
    }

    #[test]
    fn substitution_rebuilds_normal_forms() {
        let mut a = Arena::new();
        let map = a.map_var("m", Sort::Rat, true);
        let k = a.bound(Sort::Int);
        let read = a.select(map, vec![Poly::term(k)]);
        let body = a.le(&Poly::zero(), &read);
        let all = a.forall(vec![k], body);
        assert!(matches!(a.formula(all), FormulaNode::Forall { .. }));
        let owner = Poly::term(a.var("owner", Sort::Int));
        let instance = a.substitute(body, &BTreeMap::from([(k, owner.clone())]));
        let direct = a.select(map, vec![owner]);
        let expected = a.le(&Poly::zero(), &direct);
        assert_eq!(instance, expected);
    }
}
