//! Reuse a propositional proof by substituting the original closed atoms
//! for fresh Boolean variables. Both obligations undergo kernel checking.

use std::collections::BTreeMap;

use kotodama_verify::{
    kernel::{Certificate, Obligation, check},
    term::{Arena, FormulaId, FormulaNode},
};

/// Bound the recursive walk of a single formula. A proof may use many
/// shallow formulas. Its tree is copied iteratively below.
const MAX_DEPTH: usize = 128;

#[derive(Clone, Copy)]
struct Image {
    id: FormulaId,
    depth: usize,
}

#[derive(Default)]
struct Boolean {
    arena: Arena,
    images: BTreeMap<FormulaId, Image>,
    atoms: Vec<FormulaId>,
}

impl Boolean {
    /// Share each source formula across all premises, the goal and the proof.
    /// Cache the subtree depth too, so a previously seen subformula cannot
    /// bypass the limit when embedded in another assumption.
    fn read(&mut self, from: &Arena, id: FormulaId, remaining: usize) -> Option<Image> {
        if let Some(&image) = self.images.get(&id) {
            return (image.depth <= remaining).then_some(image);
        }
        let next = remaining.checked_sub(1)?;
        if id.index() >= from.formula_count() {
            return None;
        }
        let node = from.formula(id);
        let (renamed, depth) = match node {
            FormulaNode::True => (self.arena.truth(), 1),
            FormulaNode::False => (self.arena.falsity(), 1),
            FormulaNode::Not(inner) => {
                let inner = self.read(from, *inner, next)?;
                (self.arena.not(inner.id), inner.depth + 1)
            }
            FormulaNode::And(parts) | FormulaNode::Or(parts) => {
                let mut children = Vec::with_capacity(parts.len());
                let mut depth = 1;
                for &part in parts {
                    let child = self.read(from, part, next)?;
                    children.push(child.id);
                    depth = depth.max(child.depth + 1);
                }
                let result = if matches!(node, FormulaNode::And(_)) {
                    self.arena.and(children)
                } else {
                    self.arena.or(children)
                };
                (result, depth)
            }
            FormulaNode::Iff(left, right) => {
                let left = self.read(from, *left, next)?;
                let right = self.read(from, *right, next)?;
                (
                    self.arena.iff(left.id, right.id),
                    1 + left.depth.max(right.depth),
                )
            }
            // Exactly the atoms recognized by the native decision rule.
            // A quantified formula is one atom, including all its binders.
            FormulaNode::Bool(_)
            | FormulaNode::Le(_)
            | FormulaNode::Eq(_)
            | FormulaNode::Pred { .. }
            | FormulaNode::Forall { .. } => {
                self.atoms.push(id);
                (self.arena.bool_var(&format!("p{}", self.atoms.len())), 1)
            }
        };
        let image = Image { id: renamed, depth };
        self.images.insert(id, image);
        Some(image)
    }

    /// Retain the full decision tree and require every referenced formula
    /// to have an image in this implication or its negated goal.
    fn remap(&self, proof: &Certificate) -> Option<Certificate> {
        enum Work<'a> {
            Read(&'a Certificate),
            Join(FormulaId),
        }
        let mut todo = vec![Work::Read(proof)];
        let mut done = Vec::new();
        while let Some(work) = todo.pop() {
            match work {
                Work::Read(Certificate::Split { atom, yes, no }) => {
                    todo.push(Work::Join(self.images.get(atom)?.id));
                    todo.push(Work::Read(no));
                    todo.push(Work::Read(yes));
                }
                Work::Read(Certificate::Conflict { formula }) => {
                    done.push(Certificate::Conflict {
                        formula: self.images.get(formula)?.id,
                    });
                }
                Work::Read(Certificate::Use { .. } | Certificate::Farkas { .. }) => return None,
                Work::Join(atom) => {
                    let no = Box::new(done.pop()?);
                    let yes = Box::new(done.pop()?);
                    done.push(Certificate::Split { atom, yes, no });
                }
            }
        }
        if done.len() != 1 {
            return None;
        }
        done.pop()
    }
}

/// A long joined path often gives one clause and exclusions for each
/// alternative except the goal. Treat each disjunct as one proposition,
/// even if it is itself a large conjunction. Retain the original order
/// of every disjunction and take only literal premises of this implication.
/// No assumption about independence of the disjuncts is needed.
fn clause(
    from: &Arena,
    original: &Obligation,
) -> Option<(Arena, Obligation, Certificate, Vec<FormulaId>)> {
    let mut major = None;
    let mut exclusions = BTreeMap::new();
    for &id in &original.assumptions {
        match from.formula(id) {
            FormulaNode::Or(parts) if major.is_none() => major = Some(parts),
            FormulaNode::Not(inner) => {
                let group = match from.formula(*inner) {
                    FormulaNode::Or(parts) => parts.as_slice(),
                    _ => std::slice::from_ref(inner),
                };
                if let Some(other) = exclusions.insert(*group.first()?, group)
                    && other != group
                {
                    return None;
                }
            }
            // A positive premise can exclude a negated disjunct below.
            _ => {}
        }
    }
    let parts = major?;
    // Keep the synthesized decision tree bounded independently of the
    // size of the source clause. Other shapes use the original proof.
    if !(32..=512).contains(&parts.len()) {
        return None;
    }
    let mut arena = Arena::new();
    let vars: Vec<_> = (1..=parts.len())
        .map(|i| arena.bool_var(&format!("p{i}")))
        .collect();
    let mut atoms = parts.clone();
    let mut literals = vars.clone();
    let mut assumptions = Vec::new();
    let mut conflicts = Vec::new();
    let mut start = 0;
    let goal = if matches!(from.formula(original.goal), FormulaNode::False) {
        arena.falsity()
    } else if parts.last() == Some(&original.goal) {
        *vars.last()?
    } else {
        return None;
    };
    while let Some(&part) = parts.get(start) {
        if part == original.goal {
            conflicts.push(arena.not(goal));
            start += 1;
        } else if let Some(group) = exclusions.get(&part) {
            let end = start + group.len();
            if parts.get(start..end)? != *group {
                return None;
            }
            let disjunction = arena.or(vars[start..end].to_vec());
            let excluded = arena.not(disjunction);
            assumptions.push(excluded);
            conflicts.resize(end, excluded);
            start = end;
        } else if let FormulaNode::Not(inner) = from.formula(part)
            && original.assumptions.contains(inner)
        {
            // Keep the negation on the disjunct so both concrete nodes
            // still match the template without any logical rewriting.
            atoms[start] = *inner;
            literals[start] = arena.not(vars[start]);
            assumptions.push(vars[start]);
            conflicts.push(vars[start]);
            start += 1;
        } else {
            return None;
        }
    }
    let head = arena.or(literals.clone());
    assumptions.insert(0, head);
    let mut proof = Certificate::Conflict { formula: head };
    for ((atom, literal), formula) in vars.into_iter().zip(literals).zip(conflicts).rev() {
        let conflict = Certificate::Conflict { formula };
        let (yes, no) = if atom == literal {
            (conflict, proof)
        } else {
            (proof, conflict)
        };
        proof = Certificate::Split {
            atom,
            yes: Box::new(yes),
            no: Box::new(no),
        };
    }
    let claim = Obligation { assumptions, goal };
    check(&mut arena, &claim, &proof).ok()?;
    Some((arena, claim, proof, atoms))
}

/// Return a checked propositional implication, its checked proof and the
/// original formula IDs for p1, p2, ... in first-encounter order. On failure
/// the caller can still export the original proof without generalization.
pub(super) fn generalize(
    from: &mut Arena,
    original: &Obligation,
    proof: &Certificate,
) -> Option<(Arena, Obligation, Certificate, Vec<FormulaId>)> {
    let mut schema = Boolean::default();
    let mut assumptions = Vec::with_capacity(original.assumptions.len());
    for &id in &original.assumptions {
        assumptions.push(schema.read(from, id, MAX_DEPTH)?.id);
    }
    let goal = schema.read(from, original.goal, MAX_DEPTH)?.id;
    let obligation = Obligation { assumptions, goal };
    // The kernel adds this fact to the scope of every refutation.
    let negated = from.not(original.goal);
    schema.read(from, negated, MAX_DEPTH)?;
    let certificate = schema.remap(proof)?;
    check(from, original, proof).ok()?;
    if original.assumptions.len() >= 8
        && let Some(result) = clause(from, original)
    {
        return Some(result);
    }
    check(&mut schema.arena, &obligation, &certificate).ok()?;
    Some((schema.arena, obligation, certificate, schema.atoms))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kotodama_verify::{
        kernel::Lemma,
        rational::Rational,
        term::{Poly, Sort},
    };

    fn split(atom: FormulaId, yes: Certificate, no: Certificate) -> Certificate {
        Certificate::Split {
            atom,
            yes: Box::new(yes),
            no: Box::new(no),
        }
    }

    fn conflict(formula: FormulaId) -> Certificate {
        Certificate::Conflict { formula }
    }

    #[test]
    fn compound_shared_by_assumption_and_goal() {
        let mut from = Arena::new();
        let a = from.bool_var("a");
        let b = from.bool_var("b");
        let c = from.bool_var("c");
        let shared = from.or(vec![b, a]);
        let premise = from.and(vec![shared, c]);
        let goal = from.iff(shared, c);
        let original = Obligation {
            assumptions: vec![premise],
            goal,
        };
        let final_split = split(c, conflict(from.not(goal)), conflict(premise));
        let proof = split(
            b,
            final_split.clone(),
            split(a, final_split, conflict(premise)),
        );
        let (mut arena, result, mapped, atoms) = generalize(&mut from, &original, &proof).unwrap();
        assert_eq!(atoms, [b, a, c]);
        let p = arena.bool_var("p1");
        let q = arena.bool_var("p2");
        let r = arena.bool_var("p3");
        let shared = arena.or(vec![p, q]);
        assert_eq!(result.assumptions, [arena.and(vec![shared, r])]);
        assert_eq!(result.goal, arena.iff(shared, r));
        assert_eq!(mapped.nodes(), proof.nodes());
        assert!(check(&mut arena, &result, &mapped).is_ok());
    }

    #[test]
    fn opaque_atoms_remain_distinct_and_repeated_ids_are_shared() {
        let mut from = Arena::new();
        let x = Poly::term(from.var("x", Sort::Int));
        let zero = from.eq_zero(&x);
        let sign = from.le_zero(&x);
        let named = from.bool_var("p1");
        let bound = from.bound(Sort::Int);
        let body = from.le_zero(&Poly::term(bound));
        let all = from.forall(vec![bound], body);
        let original = Obligation {
            assumptions: vec![sign, named, zero, sign, all],
            goal: zero,
        };
        let proof = split(zero, conflict(from.not(zero)), conflict(zero));
        let (mut arena, result, _, atoms) = generalize(&mut from, &original, &proof).unwrap();
        assert_eq!(atoms, [sign, named, zero, all]);
        assert_eq!(arena.term_count(), 0);
        let ids = ["p1", "p2", "p3", "p4"].map(|s| arena.bool_var(s));
        assert_eq!(result.assumptions, [ids[0], ids[1], ids[2], ids[0], ids[3]]);
        assert_eq!(result.goal, ids[2]);
    }

    #[test]
    fn negated_goal_uses_the_kernel_scope() {
        let mut from = Arena::new();
        let a = from.bool_var("a");
        let negative = from.not(a);
        let original = Obligation {
            assumptions: vec![negative],
            goal: negative,
        };
        let proof = split(a, conflict(negative), conflict(a));
        let (mut arena, result, mapped, atoms) = generalize(&mut from, &original, &proof).unwrap();
        let p = arena.bool_var("p1");
        assert_eq!(atoms, [a]);
        assert_eq!(mapped, split(p, conflict(arena.not(p)), conflict(p)));
        assert!(check(&mut arena, &result, &mapped).is_ok());
    }

    #[test]
    fn invalid_conflict_is_rejected() {
        let mut from = Arena::new();
        let a = from.bool_var("a");
        let original = Obligation {
            assumptions: vec![a],
            goal: a,
        };
        let reversed = split(a, conflict(a), conflict(from.not(a)));
        assert!(generalize(&mut from, &original, &reversed).is_none());
    }

    #[test]
    fn valid_lemma_and_arithmetic_proofs_stay_concrete() {
        let mut from = Arena::new();
        let x = Poly::term(from.var("x", Sort::Int));
        let atom = from.eq_zero(&x);
        let trivial = Obligation {
            assumptions: vec![],
            goal: from.truth(),
        };
        let proof = Certificate::Use {
            lemma: Lemma::Trichotomy { atom },
            then: Box::new(conflict(from.falsity())),
        };
        assert!(check(&mut from, &trivial, &proof).is_ok());
        assert!(generalize(&mut from, &trivial, &proof).is_none());

        let nonpositive = from.le_zero(&x);
        let positive = from.le(&Poly::int(1), &x);
        let bounds = Obligation {
            assumptions: vec![nonpositive, positive],
            goal: from.falsity(),
        };
        let arithmetic = Certificate::Farkas {
            combination: vec![(nonpositive, Rational::one()), (positive, Rational::one())],
        };
        let proof = split(
            nonpositive,
            split(positive, arithmetic, conflict(positive)),
            conflict(nonpositive),
        );
        assert!(check(&mut from, &bounds, &proof).is_ok());
        assert!(generalize(&mut from, &bounds, &proof).is_none());
    }

    #[test]
    fn grouped_exclusions_preserve_each_disjunct_and_the_last_goal() {
        let mut from = Arena::new();
        let mut parts: Vec<_> = (0..36).map(|i| from.bool_var(&format!("a{i}"))).collect();
        let shared = from.bool_var("shared");
        parts[2] = from.and(vec![shared, parts[2]]);
        parts[5] = from.and(vec![shared, parts[5]]);
        let mut facts = Vec::new();
        for chunk in parts.chunks(3) {
            let disjunction = from.or(chunk.to_vec());
            facts.push(from.not(disjunction));
        }
        // A positive assumption refutes a negative disjunct. The
        // generalized atom denotes the inner predicate in this case.
        let positive = from.and(vec![parts[7], shared]);
        parts.insert(0, from.not(positive));
        facts.insert(0, positive);
        let failed = from.falsity();
        let last = from.bool_var("last");
        for goal in [failed, last] {
            let mut all = parts.clone();
            if goal == last {
                all.push(goal);
            }
            let mut assumptions = facts.clone();
            assumptions.reverse();
            assumptions.push(facts[0]);
            assumptions.push(from.or(all.clone()));
            let original = Obligation { assumptions, goal };
            let kotodama_verify::Verdict::Proved(proof) =
                kotodama_verify::prove(&mut from, &original, Default::default())
            else {
                panic!("guarded clause should hold");
            };
            let (mut schema, claim, mapped, atoms) =
                generalize(&mut from, &original, &proof).expect("a checked guarded clause");
            assert_eq!(atoms[0], positive);
            assert_eq!(atoms[1..], all[1..]);
            assert_eq!(claim.assumptions.len(), 1 + facts.len());
            assert_eq!(mapped.nodes(), 2 * atoms.len() + 1);
            assert!(check(&mut schema, &claim, &mapped).is_ok());
            // An applicable shortcut must never hide a bad native certificate.
            assert!(generalize(&mut from, &original, &conflict(goal)).is_none());

            let mut wrong_sign = original.clone();
            wrong_sign.assumptions.retain(|&id| id != positive);
            wrong_sign.assumptions.push(from.not(positive));
            assert!(clause(&from, &wrong_sign).is_none());

            let mut missing = original;
            missing.assumptions.remove(0);
            assert!(clause(&from, &missing).is_none());
            let different = from.bool_var("other");
            let changed = from.or(vec![parts[34], parts[35], different]);
            missing.assumptions.push(from.not(changed));
            assert!(clause(&from, &missing).is_none());
        }
    }

    #[test]
    fn many_shallow_guards_retain_every_split_and_conflict() {
        let mut from = Arena::new();
        let assumptions: Vec<_> = (0..192).map(|i| from.bool_var(&format!("a{i}"))).collect();
        let goal = from.and(assumptions.clone());
        let proof = assumptions
            .iter()
            .rev()
            .fold(conflict(from.not(goal)), |yes, &atom| {
                split(atom, yes, conflict(atom))
            });
        let original = Obligation { assumptions, goal };
        let (_, _, copy, atoms) = generalize(&mut from, &original, &proof).expect("all guards");
        assert_eq!(proof.nodes(), copy.nodes());
        assert_eq!(atoms.len(), 192);
        // Corrupt the last alternative on the long branch.
        let mut broken = proof;
        let mut at = &mut broken;
        while let Certificate::Split { yes, .. } = at {
            at = yes;
        }
        *at = conflict(original.assumptions[0]);
        assert!(generalize(&mut from, &original, &broken).is_none());
    }

    #[test]
    fn shared_assumptions_respect_the_depth_limit() {
        let mut from = Arena::new();
        let atom = from.bool_var("a");
        let mut chain = atom;
        let mut assumptions = vec![chain];
        for i in 0..MAX_DEPTH {
            let other = from.bool_var(&format!("b{i}"));
            chain = from.iff(chain, other);
            assumptions.push(chain);
        }
        let original = Obligation {
            assumptions,
            goal: from.truth(),
        };
        let proof = conflict(from.falsity());
        assert!(generalize(&mut from, &original, &proof).is_none());
    }
}
