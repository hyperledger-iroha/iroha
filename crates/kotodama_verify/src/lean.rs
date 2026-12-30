//! Export of an obligation with its certificate to Lean.
//!
//! The text states the obligation as data of the library `Kotodama` (`formal/lean/Kotodama`) and
//! proves it with `Kotodama.check_sound`, so Lean's kernel evaluates an independent checker on the
//! certificate. Nothing here is trusted: a wrong export is a theorem about another obligation, which
//! the comments and the data show, or a proof that Lean rejects.
//!
//! An obligation becomes a table of nodes in which every node refers to earlier ones. The certificate
//! extends the table with the nodes that only the proof needs, lists the axiom instances it uses
//! together with the literals that state their atoms, and packs the linear atoms into natural
//! numbers. Axiom instances are valid everywhere, so they are checked once, outside the tree.

use crate::{
    kernel::{Certificate, Lemma, LemmaPoly, Obligation, constraint, instantiate},
    rational::{Rational, gcd},
    term::{Arena, FormulaId, FormulaNode, MapId, MapNode, Monomial, Poly, Sort, TermId, TermNode},
};
use num_bigint::{BigInt, Sign};
use num_traits::{One, Signed, Zero};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fmt::Write as _,
};

/// First lines of a file with exported theorems.
pub const HEADER: &str = "import Kotodama\n\nset_option maxRecDepth 100000\n";

/// Nodes of a tree that are written in one definition.
const CHUNK: usize = 16;

/// Length of a line.
const COLUMNS: usize = 100;

/// Characters of a proof that are written in one definition.
const PROOF_TEXT: usize = 1_500;

/// Lean text that defines `<name>.obligation` and proves `theorem <name> : Kotodama.Valid …` from
/// the certificate.
///
/// Any name will do; one that is not a plain Lean identifier is quoted. A certificate that the kernel
/// rejects gives a text that Lean rejects.
#[must_use]
pub fn export(
    arena: &Arena,
    name: &str,
    obligation: &Obligation,
    certificate: &Certificate,
) -> String {
    Exporter::new(arena, &identifier(name)).run(obligation, certificate)
}

/// The name as one component of a Lean name. A name that could be a keyword is quoted.
fn identifier(name: &str) -> String {
    let plain = name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && name.starts_with(|c: char| c.is_ascii_alphabetic())
        && name.contains(|c: char| c.is_ascii_uppercase() || c.is_ascii_digit());
    if plain {
        name.to_owned()
    } else {
        let quoted = name.replace(['«', '»', '\n', '\r'], "_").replace("-/", "_");
        format!("«{quoted}»")
    }
}

/// A polynomial over nodes: numerators over one positive denominator.
#[derive(Clone)]
struct Linear {
    denominator: BigInt,
    terms: Vec<(Vec<usize>, BigInt)>,
    constant: BigInt,
}

/// The image of a node under a substitution.
enum Image {
    Value(Poly),
    Term(usize),
    Map(usize),
    Formula(usize),
}

/// A linear atom of a combination.
struct Row {
    atom: usize,
    equation: bool,
    integer: bool,
    terms: Vec<(usize, BigInt)>,
    constant: BigInt,
}

impl Row {
    fn norm(&self) -> BigInt {
        self.terms
            .iter()
            .fold(self.constant.abs(), |sum, (_, value)| sum + value.abs())
    }
}

struct Exporter {
    arena: Arena,
    name: String,
    /// Definitions that the certificate refers to.
    definitions: String,
    nodes: Vec<String>,
    comments: Vec<String>,
    /// Free bound variables of every node, by their Lean numbers.
    free: Vec<BTreeSet<usize>>,
    integers: Vec<usize>,
    terms: HashMap<TermId, usize>,
    maps: HashMap<MapId, usize>,
    formulas: HashMap<FormulaId, usize>,
    depths: HashMap<FormulaId, usize>,
    bound: HashMap<TermId, usize>,
    symbols: HashMap<u32, usize>,
    constants: usize,
    lemmas: Vec<String>,
    lemma_index: HashMap<Lemma, usize>,
    lemma_of: HashMap<FormulaId, usize>,
    slots: BTreeMap<Vec<usize>, usize>,
    rows: Vec<Row>,
    row_of: HashMap<FormulaId, usize>,
    largest: BigInt,
    proofs: usize,
}

impl Exporter {
    fn new(arena: &Arena, name: &str) -> Self {
        Self {
            arena: arena.clone(),
            name: name.to_owned(),
            definitions: String::new(),
            nodes: Vec::new(),
            comments: Vec::new(),
            free: Vec::new(),
            integers: Vec::new(),
            terms: HashMap::new(),
            maps: HashMap::new(),
            formulas: HashMap::new(),
            depths: HashMap::new(),
            bound: HashMap::new(),
            symbols: HashMap::new(),
            constants: 0,
            lemmas: Vec::new(),
            lemma_index: HashMap::new(),
            lemma_of: HashMap::new(),
            slots: BTreeMap::new(),
            rows: Vec::new(),
            row_of: HashMap::new(),
            largest: BigInt::zero(),
            proofs: 0,
        }
    }

    fn run(mut self, obligation: &Obligation, certificate: &Certificate) -> String {
        let assumptions: Vec<usize> = obligation
            .assumptions
            .iter()
            .map(|formula| self.formula(*formula))
            .collect();
        let goal = self.formula(obligation.goal);
        let size = self.nodes.len();
        let negated = self.arena.not(obligation.goal);
        let hypotheses: HashMap<FormulaId, usize> = obligation
            .assumptions
            .iter()
            .copied()
            .zip(assumptions.iter().copied())
            .collect();

        self.collect(certificate);
        let (proof, _) = self.proof(certificate, &hypotheses, negated);
        let width = (BigInt::from(2) * &self.largest).bits().max(7) + 1;

        let mut out = String::new();
        let name = self.name.clone();
        self.statement(&mut out, &assumptions, goal, size);
        let nodes = std::mem::take(&mut self.nodes);
        let mut body = String::new();
        let base = tree(
            &mut body,
            &format!("{name}.nodes"),
            "Node",
            &nodes[..size],
            0,
        );
        let extension = if nodes.len() == size {
            "(.leaf .tt)".to_owned()
        } else {
            tree(
                &mut body,
                &format!("{name}.ext"),
                "Node",
                &nodes[size..],
                size,
            )
        };
        let _ = writeln!(
            body,
            "def {name}.obligation : Kotodama.Obligation :=\n  ⟨{base}, {size}, {}, {goal}⟩\n",
            list(&assumptions)
        );
        let lemmas = if self.lemmas.is_empty() {
            "(.leaf .trivial)".to_owned()
        } else {
            let lemmas = std::mem::take(&mut self.lemmas);
            tree(&mut body, &format!("{name}.lemmas"), "Lemma", &lemmas, 0)
        };
        let rows = if self.rows.is_empty() {
            "(.leaf .none)".to_owned()
        } else {
            let rows: Vec<String> = self.rows.iter().map(|row| row_text(row, width)).collect();
            tree(&mut body, &format!("{name}.rows"), "Row", &rows, 0)
        };
        let mut slots = vec!["[]".to_owned(); self.slots.len() + 1];
        for (monomial, slot) in &self.slots {
            slots[*slot] = list(monomial);
        }
        let slots = tree(&mut body, &format!("{name}.slots"), "(List Nat)", &slots, 0);
        let free = self.free_tree(size);
        let depth = self.depths.values().copied().max().unwrap_or(0) + 1;
        out.push_str(&body);
        out.push_str(&self.definitions);
        let _ = writeln!(
            out,
            "noncomputable def {name}.certificate : Kotodama.Certificate :=\n  \
             ⟨{extension}, {}, {free}, {lemmas}, {width}, {slots}, {rows}, {depth}, {proof}⟩\n",
            list(&self.integers)
        );
        // Lean's tactic parser treats a newline before +kernel as the end
        // of decide. Keep the entire tactic on its own short line.
        let _ = writeln!(
            out,
            "theorem {name} : Kotodama.Valid {name}.obligation :=\n  \
             Kotodama.check_sound _ {name}.certificate\n    (by decide +kernel)"
        );
        // Definitions are data for the kernel; nothing runs them.
        wrap(&out.replace("\ndef ", "\nnoncomputable def "))
    }

    /// A comment that says what the nodes are.
    fn statement(&self, out: &mut String, assumptions: &[usize], goal: usize, size: usize) {
        let _ = writeln!(out, "\n/-! `{}`\n", self.name);
        for (index, comment) in self.comments.iter().take(size).enumerate() {
            let _ = writeln!(out, "{index}: {comment}");
        }
        let _ = writeln!(out, "\nassumptions {}, goal {goal} -/\n", list(assumptions));
    }

    // ----- nodes ----------------------------------------------------------------------------

    fn push(&mut self, text: String, comment: &str, free: BTreeSet<usize>) -> usize {
        self.nodes.push(text);
        self.comments.push(
            comment
                .replace("-/", "- /")
                .replace("/-", "/ -")
                .replace(['\n', '\r'], " "),
        );
        self.free.push(free);
        self.nodes.len() - 1
    }

    fn bound_code(&mut self, term: TermId) -> usize {
        let next = self.bound.len();
        let odd = usize::from(self.arena.sort(term) == Sort::Rat);
        *self.bound.entry(term).or_insert(2 * next + odd)
    }

    fn symbol(&mut self, symbol: u32) -> usize {
        let next = self.symbols.len();
        *self.symbols.entry(symbol).or_insert(next)
    }

    fn fresh(&mut self) -> usize {
        self.constants += 1;
        self.constants - 1
    }

    fn free_of_linear(&self, poly: &Linear, out: &mut BTreeSet<usize>) {
        for (monomial, _) in &poly.terms {
            for term in monomial {
                out.extend(&self.free[*term]);
            }
        }
    }

    fn linear(&mut self, poly: &Poly) -> Linear {
        let mut denominator = BigInt::one();
        for value in poly
            .monomials()
            .map(|(_, value)| value)
            .chain(core::iter::once(poly.constant_part()))
        {
            let common = gcd(&denominator, value.denom());
            denominator = &denominator * (value.denom() / common);
        }
        let mut terms = Vec::new();
        for (monomial, value) in poly.monomials() {
            let mut nodes: Vec<usize> = monomial.iter().map(|term| self.term(*term)).collect();
            nodes.sort_unstable();
            terms.push((nodes, value.numer() * (&denominator / value.denom())));
        }
        terms.sort();
        let constant = poly.constant_part();
        let constant = constant.numer() * (&denominator / constant.denom());
        Linear {
            denominator,
            terms,
            constant,
        }
    }

    fn linears(&mut self, polys: &[Poly]) -> Vec<Linear> {
        polys.iter().map(|poly| self.linear(poly)).collect()
    }

    fn term(&mut self, id: TermId) -> usize {
        if let Some(index) = self.terms.get(&id) {
            return *index;
        }
        let sort = self.arena.sort(id);
        let mut free = BTreeSet::new();
        let (text, comment) = match self.arena.term(id).clone() {
            TermNode::Var { name, sort } => {
                let number = self.fresh();
                (
                    format!(".var {} {number}", sort_text(sort)),
                    format!("{name} : {}", sort_name(sort)),
                )
            }
            TermNode::Bound { .. } => {
                let code = self.bound_code(id);
                free.insert(code);
                (
                    format!(".bound {code}"),
                    format!("bound variable {code} : {}", sort_name(sort)),
                )
            }
            TermNode::App { function, args } => {
                let args = self.linears(&args);
                for arg in &args {
                    self.free_of_linear(arg, &mut free);
                }
                let number = self.symbol(function.0);
                (
                    format!(".app {} {number} {}", sort_text(sort), polys_text(&args)),
                    format!("{}({})", self.arena.symbol(function).name, shows(&args)),
                )
            }
            TermNode::Select { map, key } => {
                let map = self.map(map);
                let key = self.linears(&key);
                free.extend(&self.free[map]);
                for part in &key {
                    self.free_of_linear(part, &mut free);
                }
                (
                    format!(".select {map} {}", polys_text(&key)),
                    format!("#{map}[{}]", shows(&key)),
                )
            }
            TermNode::Sum { map } => {
                let map = self.map(map);
                free.extend(&self.free[map]);
                (format!(".sum {map}"), format!("sum(#{map})"))
            }
            TermNode::Ite {
                cond, then, els, ..
            } => {
                let cond = self.formula(cond);
                let then = self.linear(&then);
                let els = self.linear(&els);
                free.extend(&self.free[cond]);
                self.free_of_linear(&then, &mut free);
                self.free_of_linear(&els, &mut free);
                (
                    format!(".ite {cond} {} {}", poly_text(&then), poly_text(&els)),
                    format!("if #{cond} then {} else {}", show(&then), show(&els)),
                )
            }
            TermNode::Div { left, right } => {
                let left = self.linear(&left);
                let right = self.linear(&right);
                self.free_of_linear(&left, &mut free);
                self.free_of_linear(&right, &mut free);
                (
                    format!(".div {} {}", poly_text(&left), poly_text(&right)),
                    format!("({}) div ({})", show(&left), show(&right)),
                )
            }
            TermNode::Rem { left, right } => {
                let left = self.linear(&left);
                let right = self.linear(&right);
                self.free_of_linear(&left, &mut free);
                self.free_of_linear(&right, &mut free);
                (
                    format!(".rem {} {}", poly_text(&left), poly_text(&right)),
                    format!("({}) rem ({})", show(&left), show(&right)),
                )
            }
            TermNode::Witness {
                forall, position, ..
            } => {
                let variable = self.witness_variable(forall, position);
                let forall = self.formula(forall);
                free.extend(&self.free[forall]);
                (
                    format!(".witness {forall} {variable}"),
                    format!("component {variable} of a point where #{forall} fails"),
                )
            }
        };
        let index = self.push(text, &comment, free);
        if sort == Sort::Int {
            self.integers.push(index);
        }
        self.terms.insert(id, index);
        index
    }

    /// The variable that a component of a witness belongs to.
    fn witness_variable(&mut self, forall: FormulaId, position: u32) -> usize {
        let variable = match self.arena.formula(forall) {
            FormulaNode::Forall { bound, .. } => usize::try_from(position)
                .ok()
                .and_then(|position| bound.get(position))
                .copied(),
            _ => None,
        };
        variable.map_or(0, |variable| self.bound_code(variable))
    }

    fn map(&mut self, id: MapId) -> usize {
        if let Some(index) = self.maps.get(&id) {
            return *index;
        }
        let sort = self.arena.map_sort(id);
        let mut free = BTreeSet::new();
        let (text, comment) = match self.arena.map(id).clone() {
            MapNode::Var {
                name,
                sort,
                nonnegative,
            } => {
                let number = self.fresh();
                (
                    format!(".mapVar {} {nonnegative} {number}", sort_text(sort)),
                    format!(
                        "{name} : map of {}{}",
                        if nonnegative { "nonnegative " } else { "" },
                        sort_name(sort)
                    ),
                )
            }
            MapNode::Empty { .. } => (".mapEmpty".to_owned(), "empty map".to_owned()),
            MapNode::Store { map, key, value } => {
                let map = self.map(map);
                let key = self.linears(&key);
                let value = self.linear(&value);
                free.extend(&self.free[map]);
                for part in &key {
                    self.free_of_linear(part, &mut free);
                }
                self.free_of_linear(&value, &mut free);
                (
                    format!(".store {map} {} {}", polys_text(&key), poly_text(&value)),
                    format!("#{map}[{} := {}]", shows(&key), show(&value)),
                )
            }
            MapNode::Ite { cond, then, els } => {
                let cond = self.formula(cond);
                let then = self.map(then);
                let els = self.map(els);
                free.extend(&self.free[cond]);
                free.extend(&self.free[then]);
                free.extend(&self.free[els]);
                (
                    format!(".mapIte {cond} {then} {els}"),
                    format!("if #{cond} then #{then} else #{els}"),
                )
            }
        };
        let index = self.push(text, &comment, free);
        if sort == Sort::Int {
            self.integers.push(index);
        }
        self.maps.insert(id, index);
        index
    }

    fn formula(&mut self, id: FormulaId) -> usize {
        if let Some(index) = self.formulas.get(&id) {
            return *index;
        }
        let mut free = BTreeSet::new();
        let mut integer = false;
        let mut depth = 0;
        let (text, comment) = match self.arena.formula(id).clone() {
            FormulaNode::True => (".tt".to_owned(), "true".to_owned()),
            FormulaNode::False => (".ff".to_owned(), "false".to_owned()),
            FormulaNode::Le(poly) => {
                integer = self.arena.integer_valued(&poly);
                let linear = self.linear(&poly);
                self.free_of_linear(&linear, &mut free);
                (
                    format!(".le {}", ipoly_text(&linear)),
                    format!("{} <= 0", show(&linear)),
                )
            }
            FormulaNode::Eq(poly) => {
                let linear = self.linear(&poly);
                self.free_of_linear(&linear, &mut free);
                (
                    format!(".eq {}", ipoly_text(&linear)),
                    format!("{} = 0", show(&linear)),
                )
            }
            FormulaNode::Bool(name) => {
                let number = self.fresh();
                (format!(".bool {number}"), format!("{name} : Bool"))
            }
            FormulaNode::Pred { predicate, args } => {
                let args = self.linears(&args);
                for arg in &args {
                    self.free_of_linear(arg, &mut free);
                }
                let number = self.symbol(predicate.0);
                (
                    format!(".pred {number} {}", polys_text(&args)),
                    format!("{}({})", self.arena.symbol(predicate).name, shows(&args)),
                )
            }
            FormulaNode::Not(inner) => {
                let index = self.formula(inner);
                free.extend(&self.free[index]);
                depth = self.depths[&inner] + 1;
                (format!(".not {index}"), format!("not #{index}"))
            }
            FormulaNode::And(parts) => {
                let nodes = self.parts(&parts, &mut free, &mut depth);
                (format!(".and {}", list(&nodes)), joined(&nodes, " and "))
            }
            FormulaNode::Or(parts) => {
                let nodes = self.parts(&parts, &mut free, &mut depth);
                (format!(".or {}", list(&nodes)), joined(&nodes, " or "))
            }
            FormulaNode::Iff(a, b) => {
                let nodes = self.parts(&[a, b], &mut free, &mut depth);
                (
                    format!(".iff {} {}", nodes[0], nodes[1]),
                    joined(&nodes, " iff "),
                )
            }
            FormulaNode::Forall { bound, body } => {
                let codes: Vec<usize> = bound
                    .iter()
                    .map(|variable| self.bound_code(*variable))
                    .collect();
                let body = self.formula(body);
                free.extend(&self.free[body]);
                for code in &codes {
                    free.remove(code);
                }
                (
                    format!(".all {} {body}", list(&codes)),
                    format!("for all {}: #{body}", list(&codes)),
                )
            }
        };
        let index = self.push(text, &comment, free);
        if integer {
            self.integers.push(index);
        }
        self.formulas.insert(id, index);
        self.depths.insert(id, depth);
        index
    }

    fn parts(
        &mut self,
        parts: &[FormulaId],
        free: &mut BTreeSet<usize>,
        depth: &mut usize,
    ) -> Vec<usize> {
        let nodes: Vec<usize> = parts.iter().map(|part| self.formula(*part)).collect();
        for (part, node) in parts.iter().zip(&nodes) {
            free.extend(&self.free[*node]);
            *depth = (*depth).max(self.depths[part] + 1);
        }
        nodes
    }

    /// Free variables of all nodes, in the shape of the table. Equal subtrees are one leaf.
    fn free_tree(&self, size: usize) -> String {
        fn part(free: &[BTreeSet<usize>], lo: usize) -> String {
            if free.iter().all(|set| *set == free[0]) {
                return format!("(.leaf {})", bits(&free[0]));
            }
            let half = free.len() / 2;
            format!(
                "(.node {} {} {})",
                lo + half,
                part(&free[..half], lo),
                part(&free[half..], lo + half)
            )
        }
        if self.free.iter().all(BTreeSet::is_empty) {
            return "(.leaf 0)".to_owned();
        }
        let extension = if self.free.len() == size {
            "(.leaf 0)".to_owned()
        } else {
            part(&self.free[size..], size)
        };
        format!("(.node {size} {} {extension})", part(&self.free[..size], 0))
    }

    // ----- literals -------------------------------------------------------------------------

    fn literal(&mut self, formula: FormulaId) -> String {
        match *self.arena.formula(formula) {
            FormulaNode::True => ".top".to_owned(),
            FormulaNode::False => ".bot".to_owned(),
            FormulaNode::Not(inner) => format!("(.neg {})", self.formula(inner)),
            _ => format!("(.pos {})", self.formula(formula)),
        }
    }

    fn equal(&mut self, a: &Poly, b: &Poly) -> String {
        let formula = self.arena.eq(a, b);
        self.literal(formula)
    }

    fn equals(&mut self, a: &[Poly], b: &[Poly]) -> String {
        let parts: Vec<String> = a.iter().zip(b).map(|(x, y)| self.equal(x, y)).collect();
        format!("[{}]", parts.join(", "))
    }

    fn below(&mut self, a: &Poly, b: &Poly) -> String {
        let formula = self.arena.lt(a, b);
        self.literal(formula)
    }

    fn at_most(&mut self, a: &Poly, b: &Poly) -> String {
        let formula = self.arena.le(a, b);
        self.literal(formula)
    }

    // ----- axiom instances ------------------------------------------------------------------

    /// Collect the axiom instances and the linear atoms of a certificate.
    fn collect(&mut self, certificate: &Certificate) {
        match certificate {
            Certificate::Split { atom, yes, no } => {
                self.formula(*atom);
                self.collect(yes);
                self.collect(no);
            }
            Certificate::Use { lemma, then } => {
                if !self.lemma_index.contains_key(lemma) {
                    let formula = instantiate(&mut self.arena, lemma).ok();
                    let text = formula.and_then(|_| self.lemma(lemma));
                    let index = self.lemmas.len();
                    self.lemmas
                        .push(text.unwrap_or_else(|| ".trivial".to_owned()));
                    self.lemma_index.insert(lemma.clone(), index);
                    if let Some(formula) = formula {
                        self.lemma_of.entry(formula).or_insert(index);
                    }
                }
                self.collect(then);
            }
            Certificate::Conflict { .. } => {}
            Certificate::Farkas { combination } => {
                for (atom, _) in combination {
                    self.row(*atom);
                }
                let mut total = BigInt::zero();
                for (row, multiplier) in self.scaled(combination) {
                    total += multiplier.abs() * (self.rows[row].norm() + 1);
                }
                if total > self.largest {
                    self.largest = total;
                }
            }
        }
    }

    fn found_select(&mut self, map: MapId, key: &[Poly]) -> String {
        match self.arena.map(map).clone() {
            MapNode::Empty { .. } => ".empty".to_owned(),
            MapNode::Store { key: stored, .. } if stored == key => ".stored".to_owned(),
            _ => {
                let value = self.arena.select(map, key.to_vec());
                let node = value.as_term().map_or(0, |term| self.term(term));
                format!("(.node {node})")
            }
        }
    }

    fn found_sum(&mut self, map: MapId) -> String {
        if matches!(self.arena.map(map), MapNode::Empty { .. }) {
            return ".empty".to_owned();
        }
        let value = self.arena.sum(map);
        let node = value.as_term().map_or(0, |term| self.term(term));
        format!("(.node {node})")
    }

    fn lemma(&mut self, lemma: &Lemma) -> Option<String> {
        Some(match lemma {
            Lemma::Trichotomy { atom } => {
                let FormulaNode::Eq(poly) = self.arena.formula(*atom).clone() else {
                    return None;
                };
                let node = self.formula(*atom);
                let zero = Poly::zero();
                let below = self.below(&poly, &zero);
                let above = self.below(&zero, &poly);
                format!(".trichotomy {node} {below} {above}")
            }
            Lemma::Ite { term } => {
                let TermNode::Ite { then, els, .. } = self.arena.term(*term).clone() else {
                    return None;
                };
                let node = self.term(*term);
                let value = Poly::term(*term);
                let first = self.equal(&value, &then);
                let second = self.equal(&value, &els);
                format!(".ite {node} {first} {second}")
            }
            Lemma::Congruence { left, right } => {
                let ((TermNode::App { args: a, .. }, TermNode::App { args: b, .. })
                | (TermNode::Select { key: a, .. }, TermNode::Select { key: b, .. })) = (
                    self.arena.term(*left).clone(),
                    self.arena.term(*right).clone(),
                )
                else {
                    return None;
                };
                let first = self.term(*left);
                let second = self.term(*right);
                let same = self.equals(&a, &b);
                let value = self.equal(&Poly::term(*left), &Poly::term(*right));
                format!(".congr {first} {second} {same} {value}")
            }
            Lemma::PredicateCongruence { left, right } => {
                let (FormulaNode::Pred { args: a, .. }, FormulaNode::Pred { args: b, .. }) = (
                    self.arena.formula(*left).clone(),
                    self.arena.formula(*right).clone(),
                ) else {
                    return None;
                };
                let first = self.formula(*left);
                let second = self.formula(*right);
                let same = self.equals(&a, &b);
                format!(".congrPred {first} {second} {same}")
            }
            Lemma::Select { term } => return self.select_lemma(*term),
            Lemma::Sum { term } => return self.sum_lemma(*term),
            Lemma::SumBound { map, selects } => {
                let mut keys = Vec::new();
                let mut total = Poly::zero();
                for select in selects {
                    let TermNode::Select { key, .. } = self.arena.term(*select).clone() else {
                        return None;
                    };
                    keys.push(key);
                    total = total.add(&Poly::term(*select));
                }
                let nodes: Vec<usize> = selects.iter().map(|select| self.term(*select)).collect();
                let mut same = Vec::new();
                for (index, left) in keys.iter().enumerate() {
                    for right in &keys[index + 1..] {
                        same.push(self.equals(left, right));
                    }
                }
                let sum = self.arena.sum(*map);
                let value = self.at_most(&total, &sum);
                let map = self.map(*map);
                let sum = self.term(sum.as_term()?);
                format!(
                    ".sumBound {map} {} [{}] {sum} {value}",
                    list(&nodes),
                    same.join(", ")
                )
            }
            Lemma::Product {
                left,
                left_holds,
                right,
                right_holds,
            } => {
                let a = constraint(&self.arena, *left, *left_holds)?.poly;
                let b = constraint(&self.arena, *right, *right_holds)?.poly;
                let zero = Poly::zero();
                let product = a.mul(&b).neg();
                let value = self.at_most(&product, &zero);
                let first = self.at_most(&a, &zero);
                let second = self.at_most(&b, &zero);
                let a = self.linear(&a);
                let b = self.linear(&b);
                format!(
                    ".product {} {} {first} {second} {value}",
                    ipoly_text(&a),
                    ipoly_text(&b)
                )
            }
            Lemma::EqualProduct { atom, factor } => {
                let FormulaNode::Eq(poly) = self.arena.formula(*atom).clone() else {
                    return None;
                };
                let factor = factor.to_poly();
                let node = self.formula(*atom);
                let value = self.equal(&poly.mul(&factor), &Poly::zero());
                let factor = self.linear(&factor);
                format!(".eqProduct {node} {} {value}", ipoly_text(&factor))
            }
            Lemma::Division { term } => return self.division_lemma(*term),
            Lemma::Instance { forall, with } => return self.instance_lemma(*forall, with),
            Lemma::Witness { forall } => return self.witness_lemma(*forall),
        })
    }

    fn select_lemma(&mut self, term: TermId) -> Option<String> {
        let TermNode::Select { map, key } = self.arena.term(term).clone() else {
            return None;
        };
        let node = self.term(term);
        let value = Poly::term(term);
        Some(match self.arena.map(map).clone() {
            MapNode::Store {
                map: base,
                key: stored,
                value: new,
            } => {
                let same = self.equals(&stored, &key);
                let here = self.equal(&value, &new);
                let found = self.found_select(base, &key);
                let old = self.arena.select(base, key);
                let there = self.equal(&value, &old);
                format!(".selectStore {node} {same} {here} {found} {there}")
            }
            MapNode::Ite { then, els, .. } => {
                let found_first = self.found_select(then, &key);
                let found_second = self.found_select(els, &key);
                let first = self.arena.select(then, key.clone());
                let second = self.arena.select(els, key);
                let first = self.equal(&value, &first);
                let second = self.equal(&value, &second);
                format!(".selectIte {node} {found_first} {first} {found_second} {second}")
            }
            MapNode::Empty { .. } => {
                let literal = self.equal(&value, &Poly::zero());
                format!(".selectEmpty {node} {literal}")
            }
            MapNode::Var { .. } => {
                let literal = self.at_most(&Poly::zero(), &value);
                format!(".selectNonneg {node} {literal}")
            }
        })
    }

    fn sum_lemma(&mut self, term: TermId) -> Option<String> {
        let TermNode::Sum { map } = self.arena.term(term).clone() else {
            return None;
        };
        let node = self.term(term);
        let value = Poly::term(term);
        Some(match self.arena.map(map).clone() {
            MapNode::Store {
                map: base,
                key,
                value: new,
            } => {
                let found_old = self.found_select(base, &key);
                let found_total = self.found_sum(base);
                let old = self.arena.select(base, key);
                let total = self.arena.sum(base);
                let literal = self.equal(&value, &total.sub(&old).add(&new));
                format!(".sumStore {node} {found_old} {found_total} {literal}")
            }
            MapNode::Ite { then, els, .. } => {
                let found_first = self.found_sum(then);
                let found_second = self.found_sum(els);
                let first = self.arena.sum(then);
                let second = self.arena.sum(els);
                let first = self.equal(&value, &first);
                let second = self.equal(&value, &second);
                format!(".sumIte {node} {found_first} {first} {found_second} {second}")
            }
            MapNode::Empty { .. } => {
                let literal = self.equal(&value, &Poly::zero());
                format!(".sumEmpty {node} {literal}")
            }
            MapNode::Var { .. } => {
                let literal = self.at_most(&Poly::zero(), &value);
                format!(".sumNonneg {node} {literal}")
            }
        })
    }

    fn division_lemma(&mut self, term: TermId) -> Option<String> {
        let (TermNode::Div { left, right } | TermNode::Rem { left, right }) =
            self.arena.term(term).clone()
        else {
            return None;
        };
        let quotient = self.arena.div(left.clone(), right.clone());
        let remainder = self.arena.rem(left.clone(), right.clone());
        let quotient_node = self.term(quotient);
        let remainder_node = self.term(remainder);
        let quotient = Poly::term(quotient);
        let remainder = Poly::term(remainder);
        let zero = Poly::zero();
        let literals = [
            self.equal(&right, &zero),
            self.equal(&left, &quotient.mul(&right).add(&remainder)),
            self.at_most(&zero, &left),
            self.at_most(&zero, &remainder),
            self.at_most(&left, &zero),
            self.at_most(&remainder, &zero),
            self.below(&zero, &right),
            self.below(&remainder, &right),
            self.below(&remainder.neg(), &right),
            self.below(&right, &zero),
            self.below(&remainder, &right.neg()),
            self.below(&remainder.neg(), &right.neg()),
        ];
        Some(format!(
            ".division {quotient_node} {remainder_node} {}",
            literals.join(" ")
        ))
    }

    fn instance_lemma(&mut self, forall: FormulaId, with: &[LemmaPoly]) -> Option<String> {
        let FormulaNode::Forall { bound, body } = self.arena.formula(forall).clone() else {
            return None;
        };
        let node = self.formula(forall);
        let values: BTreeMap<TermId, Poly> = bound
            .iter()
            .copied()
            .zip(with.iter().map(LemmaPoly::to_poly))
            .collect();
        let mut texts = Vec::new();
        for (variable, value) in &values {
            let code = self.bound_code(*variable);
            let value = self.linear(value);
            texts.push(format!("({code}, {})", poly_text(&value)));
        }
        let (steps, result) = self.substitution(values, body);
        Some(format!(
            ".inst {node} [{}] {steps} {result}",
            texts.join(", ")
        ))
    }

    fn witness_lemma(&mut self, forall: FormulaId) -> Option<String> {
        let FormulaNode::Forall { bound, body } = self.arena.formula(forall).clone() else {
            return None;
        };
        let node = self.formula(forall);
        let mut values = BTreeMap::new();
        let mut witnesses = BTreeMap::new();
        for (position, variable) in bound.iter().enumerate() {
            let sort = self.arena.sort(*variable);
            let position = u32::try_from(position).ok()?;
            let witness = self.arena.witness(forall, position, sort);
            values.insert(*variable, Poly::term(witness));
            witnesses.insert(*variable, witness);
        }
        let mut texts = Vec::new();
        for (variable, witness) in witnesses {
            let code = self.bound_code(variable);
            let witness = self.term(witness);
            texts.push(format!("({code}, {witness})"));
        }
        let (steps, result) = self.substitution(values, body);
        Some(format!(
            ".witness {node} [{}] {steps} {result}",
            texts.join(", ")
        ))
    }

    /// The images of all nodes of a formula under a substitution, and the image of the formula.
    fn substitution(&mut self, values: BTreeMap<TermId, Poly>, body: FormulaId) -> (String, usize) {
        let vars = values
            .keys()
            .map(|variable| self.bound_code(*variable))
            .collect();
        let mut substitution = Substitution {
            exporter: self,
            values,
            vars,
            terms: HashMap::new(),
            maps: HashMap::new(),
            formulas: HashMap::new(),
            steps: Vec::new(),
        };
        let result = substitution.formula(body);
        let steps = std::mem::take(&mut substitution.steps);
        let result = self.formula(result);
        let texts: Vec<String> = steps
            .into_iter()
            .map(|(node, image)| {
                let image = match image {
                    Image::Value(poly) => {
                        let poly = self.linear(&poly);
                        format!(".val {}", poly_text(&poly))
                    }
                    Image::Term(node) => format!(".term {node}"),
                    Image::Map(node) => format!(".map {node}"),
                    Image::Formula(node) => format!(".prop {node}"),
                };
                format!("⟨{node}, {image}⟩")
            })
            .collect();
        (format!("[{}]", texts.join(", ")), result)
    }

    // ----- linear combinations --------------------------------------------------------------

    fn row(&mut self, atom: FormulaId) {
        if self.row_of.contains_key(&atom) {
            return;
        }
        let (poly, equation) = match self.arena.formula(atom).clone() {
            FormulaNode::Le(poly) => (poly, false),
            FormulaNode::Eq(poly) => (poly, true),
            _ => return,
        };
        let integer = !equation && self.arena.integer_valued(&poly);
        let node = self.formula(atom);
        let linear = self.linear(&poly);
        let mut terms = Vec::new();
        for (monomial, value) in linear.terms {
            let next = self.slots.len() + 1;
            let slot = *self.slots.entry(monomial).or_insert(next);
            terms.push((slot, value));
        }
        self.row_of.insert(atom, self.rows.len());
        self.rows.push(Row {
            atom: node,
            equation,
            integer,
            terms,
            constant: linear.constant,
        });
    }

    /// The combination with integer multipliers, for the rows.
    fn scaled(&mut self, combination: &[(FormulaId, Rational)]) -> Vec<(usize, BigInt)> {
        let mut parts: Vec<(usize, Rational)> = Vec::new();
        let mut scale = BigInt::one();
        for (atom, multiplier) in combination {
            let Some(row) = self.row_of.get(atom).copied() else {
                continue;
            };
            if multiplier.is_zero() {
                continue;
            }
            let (FormulaNode::Le(poly) | FormulaNode::Eq(poly)) = self.arena.formula(*atom).clone()
            else {
                continue;
            };
            // The row is the atom times its denominator.
            let denominator = self.linear(&poly).denominator;
            let Some(inverse) = Rational::from(denominator).recip() else {
                continue;
            };
            let value = multiplier * &inverse;
            let common = gcd(&scale, value.denom());
            scale = &scale * (value.denom() / common);
            parts.push((row, value));
        }
        parts
            .into_iter()
            .map(|(row, value)| (row, value.numer() * (&scale / value.denom())))
            .collect()
    }

    // ----- proofs ---------------------------------------------------------------------------

    /// Text and nesting of a proof.
    fn proof(
        &mut self,
        certificate: &Certificate,
        hypotheses: &HashMap<FormulaId, usize>,
        negated: FormulaId,
    ) -> (String, usize) {
        let (text, depth) = match certificate {
            Certificate::Split { atom, yes, no } => {
                let node = self.formula(*atom);
                let (yes, yes_depth) = self.proof(yes, hypotheses, negated);
                let (no, no_depth) = self.proof(no, hypotheses, negated);
                let depth = 1 + yes_depth.max(no_depth);
                // The second case is a tail call of the checker.
                if yes_depth <= no_depth {
                    (format!("(.split {node} {yes} {no})"), depth)
                } else {
                    (format!("(.split' {node} {no} {yes})"), depth)
                }
            }
            Certificate::Use { then, .. } => return self.proof(then, hypotheses, negated),
            Certificate::Conflict { formula } => {
                let text = if let Some(node) = hypotheses.get(formula) {
                    format!("(.hyp {node})")
                } else if *formula == negated {
                    ".goal".to_owned()
                } else if let Some(lemma) = self.lemma_of.get(formula) {
                    format!("(.lem {lemma})")
                } else {
                    ".goal".to_owned()
                };
                (text, 1)
            }
            Certificate::Farkas { combination } => {
                let mut text = ".nil".to_owned();
                for (row, multiplier) in self.scaled(combination).into_iter().rev() {
                    let sign = if multiplier.is_negative() {
                        "neg"
                    } else {
                        "pos"
                    };
                    text = format!("(.{sign} {row} {} {text})", multiplier.abs());
                }
                (format!("(.farkas {text})"), 1)
            }
        };
        if text.len() < PROOF_TEXT {
            return (text, depth);
        }
        let name = format!("{}.proof{}", self.name, self.proofs);
        self.proofs += 1;
        let _ = writeln!(
            self.definitions,
            "noncomputable def {name} : Kotodama.Proof :=\n  {text}\n"
        );
        (name, depth)
    }
}

/// A substitution that records the image of every node.
struct Substitution<'a> {
    exporter: &'a mut Exporter,
    values: BTreeMap<TermId, Poly>,
    vars: BTreeSet<usize>,
    terms: HashMap<TermId, Poly>,
    maps: HashMap<MapId, MapId>,
    formulas: HashMap<FormulaId, FormulaId>,
    steps: Vec<(usize, Image)>,
}

impl Substitution<'_> {
    fn untouched(&self, node: usize) -> bool {
        self.exporter.free[node].is_disjoint(&self.vars)
    }

    fn polys(&mut self, polys: &[Poly]) -> Vec<Poly> {
        polys.iter().map(|poly| self.poly(poly)).collect()
    }

    fn poly(&mut self, poly: &Poly) -> Poly {
        let mut out = Poly::constant(poly.constant_part().clone());
        let monomials: Vec<(Monomial, Rational)> = poly
            .monomials()
            .map(|(monomial, value)| (monomial.clone(), value.clone()))
            .collect();
        for (monomial, value) in monomials {
            let mut product = Poly::constant(value);
            for term in monomial {
                product = product.mul(&self.term(term));
            }
            out = out.add(&product);
        }
        out
    }

    /// The result as a node of the same kind as the original, if it is one.
    fn node_or_value(&mut self, result: &Poly, same: impl Fn(&TermNode) -> bool) -> Image {
        match result.as_term() {
            Some(term) if same(self.exporter.arena.term(term)) => {
                Image::Term(self.exporter.term(term))
            }
            _ => Image::Value(result.clone()),
        }
    }

    fn term(&mut self, id: TermId) -> Poly {
        let node = self.exporter.term(id);
        if self.untouched(node) {
            return Poly::term(id);
        }
        if let Some(poly) = self.terms.get(&id) {
            return poly.clone();
        }
        let (result, image) = match self.exporter.arena.term(id).clone() {
            TermNode::Var { .. } | TermNode::Witness { .. } => return Poly::term(id),
            TermNode::Bound { .. } => {
                let value = self
                    .values
                    .get(&id)
                    .cloned()
                    .unwrap_or_else(|| Poly::term(id));
                (value.clone(), Image::Value(value))
            }
            TermNode::App { function, args } => {
                let args = self.polys(&args);
                let result = self.exporter.arena.app(function, args);
                let image = self.node_or_value(&result, |_| true);
                (result, image)
            }
            TermNode::Select { map, key } => {
                let map = self.map(map);
                let key = self.polys(&key);
                let simplified = match self.exporter.arena.map(map) {
                    MapNode::Empty { .. } => true,
                    MapNode::Store { key: stored, .. } => *stored == key,
                    _ => false,
                };
                let result = self.exporter.arena.select(map, key);
                let image = self.node_or_value(&result, |_| !simplified);
                (result, image)
            }
            TermNode::Sum { map } => {
                let map = self.map(map);
                let simplified = matches!(self.exporter.arena.map(map), MapNode::Empty { .. });
                let result = self.exporter.arena.sum(map);
                let image = self.node_or_value(&result, |_| !simplified);
                (result, image)
            }
            TermNode::Ite {
                cond, then, els, ..
            } => {
                let cond = self.formula(cond);
                let then = self.poly(&then);
                let els = self.poly(&els);
                let positive = match *self.exporter.arena.formula(cond) {
                    FormulaNode::Not(inner) => (inner, els.clone(), then.clone()),
                    _ => (cond, then.clone(), els.clone()),
                };
                let result = self.exporter.arena.ite(cond, then, els);
                let image = self.node_or_value(&result, |node| {
                    matches!(node, TermNode::Ite { cond, then, els, .. }
                        if *cond == positive.0 && *then == positive.1 && *els == positive.2)
                });
                (result, image)
            }
            TermNode::Div { left, right } => {
                let left = self.poly(&left);
                let right = self.poly(&right);
                let result = Poly::term(self.exporter.arena.div(left, right));
                let image = self.node_or_value(&result, |_| true);
                (result, image)
            }
            TermNode::Rem { left, right } => {
                let left = self.poly(&left);
                let right = self.poly(&right);
                let result = Poly::term(self.exporter.arena.rem(left, right));
                let image = self.node_or_value(&result, |_| true);
                (result, image)
            }
        };
        self.steps.push((node, image));
        self.terms.insert(id, result.clone());
        result
    }

    fn map(&mut self, id: MapId) -> MapId {
        let node = self.exporter.map(id);
        if self.untouched(node) {
            return id;
        }
        if let Some(map) = self.maps.get(&id) {
            return *map;
        }
        let result = match self.exporter.arena.map(id).clone() {
            MapNode::Var { .. } | MapNode::Empty { .. } => return id,
            MapNode::Store { map, key, value } => {
                let map = self.map(map);
                let key = self.polys(&key);
                let value = self.poly(&value);
                self.exporter.arena.store(map, key, value)
            }
            MapNode::Ite { cond, then, els } => {
                let cond = self.formula(cond);
                let then = self.map(then);
                let els = self.map(els);
                self.exporter.arena.map_ite(cond, then, els)
            }
        };
        let image = Image::Map(self.exporter.map(result));
        self.steps.push((node, image));
        self.maps.insert(id, result);
        result
    }

    fn formula(&mut self, id: FormulaId) -> FormulaId {
        let node = self.exporter.formula(id);
        if self.untouched(node) {
            return id;
        }
        if let Some(formula) = self.formulas.get(&id) {
            return *formula;
        }
        let result = match self.exporter.arena.formula(id).clone() {
            FormulaNode::True | FormulaNode::False | FormulaNode::Bool(_) => return id,
            FormulaNode::Le(poly) => {
                let poly = self.poly(&poly);
                self.exporter.arena.le_zero(&poly)
            }
            FormulaNode::Eq(poly) => {
                let poly = self.poly(&poly);
                self.exporter.arena.eq_zero(&poly)
            }
            FormulaNode::Pred { predicate, args } => {
                let args = self.polys(&args);
                self.exporter.arena.pred(predicate, args)
            }
            FormulaNode::Not(inner) => {
                let inner = self.formula(inner);
                self.exporter.arena.not(inner)
            }
            FormulaNode::And(parts) => {
                let parts = parts.iter().map(|part| self.formula(*part)).collect();
                self.exporter.arena.and(parts)
            }
            FormulaNode::Or(parts) => {
                let parts = parts.iter().map(|part| self.formula(*part)).collect();
                self.exporter.arena.or(parts)
            }
            FormulaNode::Iff(a, b) => {
                let a = self.formula(a);
                let b = self.formula(b);
                self.exporter.arena.iff(a, b)
            }
            FormulaNode::Forall { bound, body } => {
                let body = self.formula(body);
                self.exporter.arena.forall(bound, body)
            }
        };
        let image = Image::Formula(self.exporter.formula(result));
        self.steps.push((node, image));
        self.formulas.insert(id, result);
        result
    }
}

// ----- text ---------------------------------------------------------------------------------

/// Break long lines at spaces, which Lean ignores.
fn wrap(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + text.len() / 32);
    for line in text.lines() {
        let mut column = 0;
        for (index, word) in line.split(' ').enumerate() {
            let width = word.chars().count();
            if index > 0 {
                if column > 4 && column + 1 + width > COLUMNS {
                    out.push_str("\n    ");
                    column = 4;
                } else {
                    out.push(' ');
                    column += 1;
                }
            }
            out.push_str(word);
            column += width;
        }
        out.push('\n');
    }
    out
}

fn sort_text(sort: Sort) -> &'static str {
    match sort {
        Sort::Int => ".int",
        Sort::Rat => ".rat",
    }
}

fn sort_name(sort: Sort) -> &'static str {
    match sort {
        Sort::Int => "Int",
        Sort::Rat => "Rat",
    }
}

/// Readable rendering of a polynomial.
fn show(poly: &Linear) -> String {
    let mut out = String::new();
    for (monomial, value) in &poly.terms {
        if !out.is_empty() {
            out.push_str(" + ");
        }
        if !value.is_one() {
            let _ = write!(out, "{value}*");
        }
        let factors: Vec<String> = monomial.iter().map(|term| format!("#{term}")).collect();
        out.push_str(&factors.join("*"));
    }
    if !poly.constant.is_zero() || out.is_empty() {
        if !out.is_empty() {
            out.push_str(" + ");
        }
        let _ = write!(out, "{}", poly.constant);
    }
    if poly.denominator.is_one() {
        out
    } else {
        format!("({out})/{}", poly.denominator)
    }
}

fn shows(polys: &[Linear]) -> String {
    let parts: Vec<String> = polys.iter().map(show).collect();
    parts.join(", ")
}

fn list(values: &[usize]) -> String {
    let parts: Vec<String> = values.iter().map(usize::to_string).collect();
    format!("[{}]", parts.join(", "))
}

fn joined(nodes: &[usize], separator: &str) -> String {
    let parts: Vec<String> = nodes.iter().map(|node| format!("#{node}")).collect();
    parts.join(separator)
}

fn bits(set: &BTreeSet<usize>) -> BigInt {
    set.iter()
        .fold(BigInt::zero(), |sum, bit| sum | (BigInt::one() << *bit))
}

fn integer_text(value: &BigInt) -> String {
    if value.sign() == Sign::Minus {
        format!("(.negSucc {})", -value - 1)
    } else {
        format!("(.ofNat {value})")
    }
}

fn ipoly_text(poly: &Linear) -> String {
    let mut out = format!("(.const {})", integer_text(&poly.constant));
    for (monomial, value) in poly.terms.iter().rev() {
        out = format!("(.cons {} {} {out})", integer_text(value), list(monomial));
    }
    out
}

fn poly_text(poly: &Linear) -> String {
    format!("⟨{}, {}⟩", ipoly_text(poly), &poly.denominator - 1)
}

fn polys_text(polys: &[Linear]) -> String {
    let parts: Vec<String> = polys.iter().map(poly_text).collect();
    format!("[{}]", parts.join(", "))
}

fn row_text(row: &Row, width: u64) -> String {
    let mut positive = BigInt::zero();
    let mut negative = BigInt::zero();
    let mut add = |value: &BigInt, slot: usize| {
        let packed = value.abs() << (u128::from(width) * slot as u128);
        if value.is_negative() {
            negative += packed;
        } else {
            positive += packed;
        }
    };
    add(&row.constant, 0);
    for (slot, value) in &row.terms {
        add(value, *slot);
    }
    let slots: Vec<usize> = row.terms.iter().map(|(slot, _)| *slot).collect();
    let numbers = format!(
        "{} {} {positive} {negative} {}",
        row.atom,
        list(&slots),
        row.norm()
    );
    if row.equation {
        format!(".eq {numbers}")
    } else {
        format!(".le {} {numbers}", row.integer)
    }
}

/// A lookup tree. Large subtrees become definitions of their own; the result refers to them.
fn tree(out: &mut String, name: &str, element: &str, items: &[String], lo: usize) -> String {
    let text = if let [only] = items {
        format!("(.leaf ({only}))")
    } else {
        let half = items.len() / 2;
        let left = tree(out, name, element, &items[..half], lo);
        let right = tree(out, name, element, &items[half..], lo + half);
        format!("(.node {} {left} {right})", lo + half)
    };
    if items.len() <= CHUNK / 2 {
        return text;
    }
    let name = format!("{name}{lo}_{}", lo + items.len());
    let element = if element.starts_with('(') {
        element.to_owned()
    } else {
        format!("Kotodama.{element}")
    };
    let _ = writeln!(out, "def {name} : Kotodama.Tree {element} :=\n  {text}\n");
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_become_identifiers() {
        assert_eq!(identifier("moveBetween"), "moveBetween");
        assert_eq!(identifier("theorem"), "«theorem»");
        assert_eq!(identifier("Savings::deposit/0"), "«Savings::deposit/0»");
        assert_eq!(identifier("0"), "«0»");
        assert_eq!(identifier("a»b -/"), "«a_b _»");
    }

    #[test]
    fn text_is_deterministic_and_states_the_obligation() {
        let build = || {
            let mut arena = Arena::new();
            let x = Poly::term(arena.var("x", Sort::Rat));
            let assumption = arena.lt(&x, &Poly::int(1));
            let goal = arena.le(&x, &Poly::int(1));
            let obligation = Obligation {
                assumptions: vec![assumption],
                goal,
            };
            let certificate = Certificate::Split {
                atom: goal,
                yes: Box::new(Certificate::Conflict {
                    formula: arena.not(goal),
                }),
                no: Box::new(Certificate::Conflict {
                    formula: assumption,
                }),
            };
            export(&arena, "Bound", &obligation, &certificate)
        };
        let text = build();
        assert_eq!(text, build());
        assert!(text.contains("theorem Bound : Kotodama.Valid Bound.obligation"));
        assert!(text.contains("x : Rat"));
        // An invalid certificate is exported as it is; Lean rejects it.
        assert!(text.contains(".goal"));
    }

    #[test]
    fn long_theorem_names_keep_kernel_decision_together() {
        let mut arena = Arena::new();
        let goal = arena.le(&Poly::int(0), &Poly::int(1));
        let obligation = Obligation {
            assumptions: vec![goal],
            goal,
        };
        let certificate = Certificate::Conflict { formula: goal };
        for width in 32..=120 {
            let name = "A".repeat(width);
            let text = export(&arena, &name, &obligation, &certificate);
            assert!(text.ends_with("(by decide +kernel)\n"), "{name}");
        }
    }

    #[test]
    fn long_lines_are_broken_at_spaces() {
        let text = format!("{}\n\n  short\n", "abcdefghi ".repeat(30).trim_end());
        let wrapped = wrap(&text);
        assert!(wrapped.lines().all(|line| line.len() <= COLUMNS));
        let words =
            |text: &str| -> Vec<String> { text.split_whitespace().map(str::to_owned).collect() };
        assert_eq!(words(&wrapped), words(&text));
        assert!(wrapped.ends_with("\n\n  short\n"));
    }

    #[test]
    fn packed_rows_separate_signs_and_slots() {
        let row = Row {
            atom: 3,
            equation: false,
            integer: true,
            terms: vec![(1, BigInt::from(-2)), (2, BigInt::from(5))],
            constant: BigInt::from(-1),
        };
        assert_eq!(row_text(&row, 8), ".le true 3 [1, 2] 327680 513 8");
    }
}
