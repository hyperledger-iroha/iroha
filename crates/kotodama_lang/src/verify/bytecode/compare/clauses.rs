//! Find small sets of *existing* premises for pairs of failing paths.
//! A joined loop can have hundreds of faults and nominal rejections. Do
//! not duplicate thousands of path facts for each pair. The full paths are
//! shared for fallback and are the only basis for reporting a counterexample.
use kotodama_verify::term::{Arena, FormulaId, FormulaNode};
use std::{
    cell::OnceCell,
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
};

use super::{Check, both};

type Facts = BTreeSet<FormulaId>;

/// The short-circuit encoding of a && b can be (¬a ∨ b) ∧ a.
/// Under its negation, a rules out b. Keep the whole negation
/// and the other conjunct as candidate premises, including when
/// the excluded conjunct is itself a disjunction.
pub(super) fn exclusions(
    arena: &Arena,
    fact: FormulaId,
    mut visit: impl FnMut(FormulaId, FormulaId),
) {
    if let FormulaNode::Not(inner) = arena.formula(fact)
        && let FormulaNode::And(parts) = arena.formula(*inner)
        && let [a, b] = parts.as_slice()
    {
        for (&excluded, &required) in [(a, b), (b, a)] {
            visit(excluded, required);
            if let FormulaNode::Or(terms) = arena.formula(excluded) {
                for &part in terms {
                    visit(part, required);
                }
            }
        }
    }
}

#[derive(Default)]
struct Clauses {
    positive: BTreeMap<FormulaId, Facts>,
    negative: BTreeMap<FormulaId, Facts>,
    paired: BTreeMap<FormulaId, BTreeSet<[FormulaId; 2]>>,
}

impl Clauses {
    fn add(&mut self, arena: &Arena, fact: FormulaId) {
        exclusions(arena, fact, |part, other| {
            self.paired.entry(part).or_default().insert([fact, other]);
        });
        if let FormulaNode::Not(inner) = arena.formula(fact)
            && let FormulaNode::Or(parts) = arena.formula(*inner)
        {
            for &p in parts {
                self.negative.entry(p).or_default().insert(fact);
            }
        }
        if let FormulaNode::Or(parts) = arena.formula(fact) {
            for &p in parts {
                self.positive.entry(p).or_default().insert(fact);
            }
        }
    }

    /// A joint guard ¬(a ∨ b) rules out either disjunct. Keep the actual
    /// premise. The shared source index may also contain other prefixes.
    fn denies(&self, path: &Facts, part: FormulaId) -> Option<FormulaId> {
        self.negative
            .get(&part)?
            .iter()
            .copied()
            .find(|p| path.contains(p))
    }

    fn pair(&self, here: &Facts, other: &Facts, part: FormulaId) -> Option<[FormulaId; 2]> {
        self.paired
            .get(&part)?
            .iter()
            .copied()
            .find(|[fact, guard]| {
                here.contains(fact) && (here.contains(guard) || other.contains(guard))
            })
    }

    /// Look for a clause containing the complement of the failed condition.
    /// Require the clause itself on this prefix, even in a shared index.
    fn contradict(
        &self,
        arena: &mut Arena,
        theirs: &Self,
        here: &Facts,
        other: &Facts,
        failed: FormulaId,
    ) -> Option<Vec<FormulaId>> {
        let p = arena.not(failed);
        if here.contains(&p) {
            return Some(vec![p, failed]);
        }
        'next: for &clause in self.positive.get(&p)? {
            if !here.contains(&clause) {
                continue;
            }
            let FormulaNode::Or(parts) = arena.formula(clause).clone() else {
                continue;
            };
            let mut out = vec![clause, failed];
            for part in parts {
                if part == p {
                    continue;
                }
                let required = arena.not(part);
                if other.contains(&required) || here.contains(&required) {
                    out.push(required);
                } else if let Some(guard) = self
                    .denies(here, part)
                    .or_else(|| theirs.denies(other, part))
                {
                    out.push(guard);
                } else if let Some(pair) = self
                    .pair(here, other, part)
                    .or_else(|| theirs.pair(other, here, part))
                {
                    out.extend(pair);
                } else {
                    continue 'next;
                }
            }
            return Some(out);
        }
        None
    }
}

/// Bytecode-side posting lists shared by the comparison of a single run.
/// The arena only grows, so each fact's postings can be expanded once.
/// These are search hints, never path facts. In FormulaId order, filtering
/// each list to the current path gives exactly the list constructed for
/// that path alone: contradict, denies and pair all require the owning
/// fact here, and pair still requires its companion on one of these paths.
#[derive(Default)]
pub(super) struct Postings {
    seen: Vec<bool>,
    clauses: Clauses,
}

impl Postings {
    fn extend(&mut self, arena: &Arena, path: &[FormulaId]) {
        for &fact in path {
            let i = fact.index();
            if i >= self.seen.len() {
                self.seen.resize(i + 1, false);
            }
            if !self.seen[i] {
                self.seen[i] = true;
                self.clauses.add(arena, fact);
            }
        }
    }
}

struct Prefix {
    path: Rc<[FormulaId]>,
    facts: OnceCell<Facts>,
}

impl Prefix {
    fn new(path: &[FormulaId]) -> Self {
        Self {
            path: path.into(),
            facts: OnceCell::new(),
        }
    }

    // A segmented replay often examines only the nominal failures.
    // Keep the ordered path (including duplicates) for full obligations.
    fn facts(&self) -> &Facts {
        self.facts
            .get_or_init(|| self.path.iter().copied().collect())
    }
}

pub(super) struct Index {
    checks: Vec<Prefix>,
    clauses: Clauses,
}

impl Index {
    pub(super) fn new(arena: &Arena, checks: &[Check]) -> Self {
        Self::from_paths(arena, checks.iter().map(|c| c.prefix.as_slice()).collect())
    }
    pub(super) fn from_paths(arena: &Arena, checks: Vec<&[FormulaId]>) -> Self {
        // Long shared prefixes made sorting the full multiset dominate
        // source replay. Expand each distinct formula once. The posting
        // lists remain ordered by FormulaId regardless of encounter order.
        let mut postings = Postings::default();
        for path in &checks {
            postings.extend(arena, path);
        }
        Self {
            checks: checks.iter().map(|c| Prefix::new(c)).collect(),
            clauses: postings.clauses,
        }
    }

    pub(super) fn against<'a>(
        &'a self,
        arena: &Arena,
        path: &[FormulaId],
        postings: &'a mut Postings,
    ) -> Failures<'a> {
        postings.extend(arena, path);
        Failures {
            source: self,
            path: Prefix::new(path),
            clauses: &postings.clauses,
        }
    }
}

/// One bytecode failure paired with each possible source failure in turn.
pub(super) struct Failures<'a> {
    source: &'a Index,
    path: Prefix,
    clauses: &'a Clauses,
}

pub(super) struct Full {
    bytecode: Rc<[FormulaId]>,
    source: Rc<[FormulaId]>,
    failed: Option<FormulaId>,
}

impl Full {
    pub(super) fn expand(self) -> Vec<FormulaId> {
        let mut all = both(&self.bytecode, &self.source);
        all.extend(self.failed);
        all
    }
}

impl Failures<'_> {
    /// A successful path must imply this check. The failure literal
    /// belongs only to the search. Remove it from both candidate and
    /// fallback before presenting the positive implication.
    pub(super) fn cover(
        &self,
        arena: &mut Arena,
        index: usize,
        goal: FormulaId,
        dispatch: bool,
    ) -> Option<(Vec<FormulaId>, Full)> {
        let failed = arena.not(goal);
        let check = self.source.checks.get(index)?;
        let (mut facts, mut full) = self
            .candidate(arena, index, failed)
            .or_else(|| {
                // The successful implication may be guarded on the source
                // rather than the bytecode side of this pair.
                let facts = self.source.clauses.contradict(
                    arena,
                    self.clauses,
                    check.facts(),
                    self.path.facts(),
                    failed,
                )?;
                Some((
                    facts,
                    Full {
                        bytecode: self.path.path.clone(),
                        source: check.path.clone(),
                        failed: None,
                    },
                ))
            })
            .or_else(|| {
                if dispatch {
                    self.dispatch(arena, index, failed)
                } else {
                    None
                }
            })?;
        facts.retain(|p| *p != failed);
        if !facts
            .iter()
            .all(|p| self.path.facts().contains(p) || check.facts().contains(p))
        {
            return None;
        }
        full.failed = None;
        Some((facts, full))
    }
    /// Candidate proof of disjoint paths, from actual path facts only.
    pub(super) fn conflict(&self, arena: &mut Arena, index: usize) -> Option<Vec<FormulaId>> {
        let check = self.source.checks.get(index)?;
        let a = self.path.facts();
        let b = check.facts();
        for p in check
            .path
            .iter()
            .rev()
            .take(6)
            .chain(self.path.path.iter().rev().take(6))
        {
            if let Some(candidate) = self
                .clauses
                .contradict(arena, &self.source.clauses, a, b, *p)
                .or_else(|| {
                    self.source
                        .clauses
                        .contradict(arena, self.clauses, b, a, *p)
                })
                && candidate.iter().all(|x| a.contains(x) || b.contains(x))
            {
                return Some(candidate);
            }
        }
        None
    }

    /// A dispatch can branch on a numeric flag computed from a comparison.
    /// The first differing path facts then contain the flag test and the
    /// original guard, which need not be syntactic complements. Keep these
    /// actual premises when a matching success clause is nearby. As with
    /// other candidates the kernel must prove the result or replay in full.
    pub(super) fn dispatch(
        &self,
        arena: &mut Arena,
        i: usize,
        failed: FormulaId,
    ) -> Option<(Vec<FormulaId>, Full)> {
        let source = &self.source.checks.get(i)?.path;
        let vm = &self.path.path;
        let start = vm
            .iter()
            .zip(source.iter())
            .take_while(|(x, y)| x == y)
            .count();
        let positive = arena.not(failed);
        if !vm[start..].iter().take(4).any(
            |f| matches!(arena.formula(*f), FormulaNode::Or(parts) if parts.contains(&positive)),
        ) {
            return None;
        }
        let mut facts: Vec<_> = vm[start..]
            .iter()
            .take(4)
            .chain(source[start..].iter().take(4))
            .copied()
            .collect();
        facts.push(failed);
        Some((
            facts,
            Full {
                bytecode: vm.clone(),
                source: source.clone(),
                failed: Some(failed),
            },
        ))
    }

    /// Try both orders. On a nominal rejection the path's last fact often
    /// records the failed test. A different final fact is safe to try too.
    pub(super) fn candidate(
        &self,
        arena: &mut Arena,
        index: usize,
        failed: FormulaId,
    ) -> Option<(Vec<FormulaId>, Full)> {
        let check = self.source.checks.get(index)?;
        let a = self.path.facts();
        let b = check.facts();
        let mut facts = self
            .clauses
            .contradict(arena, &self.source.clauses, a, b, failed)
            .or_else(|| {
                self.source
                    .clauses
                    .contradict(arena, self.clauses, b, a, *self.path.path.last()?)
            })
            .or_else(|| {
                self.path.path.iter().rev().take(10).find_map(|&p| {
                    let q = arena.not(p);
                    b.contains(&q).then(|| vec![p, q])
                })
            })?;
        facts.sort_unstable();
        facts.dedup();
        // Clause selection is just a search hint. Reject any premise that
        // is not literally present in this exact pair of paths.
        if !facts
            .iter()
            .all(|p| a.contains(p) || b.contains(p) || *p == failed)
        {
            return None;
        }
        Some((
            facts,
            Full {
                bytecode: self.path.path.clone(),
                source: check.path.clone(),
                failed: Some(failed),
            },
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Failure, LIMITS};
    use super::{Arena, Check, Clauses, Failures, FormulaId, Full, Index, Postings, Prefix};
    use kotodama_verify::{Verdict, kernel::Obligation, prove};

    fn source(prefix: &[FormulaId], condition: FormulaId) -> Check {
        Check {
            prefix: prefix.to_vec(),
            condition,
            failure: Failure::Fault("test".into()),
            site: None,
        }
    }

    fn refute(arena: &mut Arena, assumptions: Vec<FormulaId>) -> Verdict {
        let claim = Obligation {
            assumptions,
            goal: arena.falsity(),
        };
        prove(arena, &claim, LIMITS)
    }

    fn check_candidate(
        arena: &mut Arena,
        candidate: Option<(Vec<FormulaId>, Full)>,
        expected: &[FormulaId],
        fallback: &[FormulaId],
    ) {
        let (short, full) = candidate.expect("a contradiction in the paired prefixes");
        let all = full.expand();
        assert_eq!(all, fallback);
        assert!(short.iter().all(|p| all.contains(p)));
        let mut expected = expected.to_vec();
        expected.sort_unstable();
        assert_eq!(short, expected);
        assert!(matches!(refute(arena, short), Verdict::Proved(_)));
        assert!(matches!(refute(arena, all), Verdict::Proved(_)));
    }

    #[test]
    fn source_postings_match_sorted_union_and_preserve_each_ordered_path() {
        let mut arena = Arena::new();
        let a = arena.bool_var("a");
        let b = arena.bool_var("b");
        let c = arena.bool_var("c");
        let disjunction = arena.or(vec![a, b]);
        let negative = arena.not(disjunction);
        let conjunction = arena.and(vec![c, disjunction]);
        let paired = arena.not(conjunction);
        let mut shared = [paired, negative, c, disjunction, a].repeat(128);
        let short = [disjunction, b, a, b];
        shared.push(negative);
        let paths: Vec<&[FormulaId]> = vec![&shared, &short, &[], &shared];
        let mut reference = Clauses::default();
        for fact in paths
            .iter()
            .flat_map(|xs| xs.iter().copied())
            .collect::<super::Facts>()
        {
            reference.add(&arena, fact);
        }

        let index = Index::from_paths(&arena, paths.clone());
        assert_eq!(index.clauses.positive, reference.positive);
        assert_eq!(index.clauses.negative, reference.negative);
        assert_eq!(index.clauses.paired, reference.paired);
        assert_eq!(index.checks.len(), paths.len());
        for (check, path) in index.checks.iter().zip(paths) {
            assert!(check.facts.get().is_none());
            assert_eq!(&*check.path, path);
            assert_eq!(
                check.facts(),
                &path.iter().copied().collect::<super::Facts>()
            );
            assert_eq!(&*check.path, path);
        }
    }

    #[test]
    fn shared_postings_match_isolated_choices_and_fallbacks_across_alternating_prefixes() {
        let mut arena = Arena::new();
        let ok = arena.bool_var("ok");
        let failed = arena.not(ok);
        let a = arena.bool_var("a");
        let b = arena.bool_var("b");
        let guard = arena.bool_var("guard");
        let extra = arena.bool_var("extra");
        let left = arena.or(vec![a, ok]);
        let right = arena.or(vec![b, ok]);
        let either = arena.or(vec![a, b]);
        let neither = arena.not(either);
        let another = arena.or(vec![a, extra]);
        let excluded = arena.not(another);
        let both = arena.and(vec![a, guard]);
        let paired = arena.not(both);
        let checks = Index::new(&arena, &[source(&[guard], ok), source(&[], ok)]);
        let ends = Index::from_paths(&arena, vec![&[left, guard], &[right]]);
        // Learn higher IDs first, then prefer lower IDs, omit the
        // preferred clause or its companion, and revisit earlier paths.
        let paths: &[&[FormulaId]] = &[
            &[right, excluded, neither],
            &[left, excluded],
            &[right, left, excluded, neither, left],
            &[left],
            &[left, paired],
            &[paired, failed],
            &[guard, right],
            &[left, neither, failed],
            &[],
        ];
        let mut postings = Postings::default();
        let expanded = |candidate: Option<(Vec<FormulaId>, Full)>| {
            candidate.map(|(short, full)| (short, full.expand()))
        };
        for &path in paths.iter().chain(paths.iter().rev()) {
            // The original algorithm builds a fresh VM index per path.
            let mut local = Clauses::default();
            for &fact in path {
                local.add(&arena, fact);
            }
            for source in [&checks, &ends] {
                let isolated = Failures {
                    source,
                    path: Prefix::new(path),
                    clauses: &local,
                };
                let shared = source.against(&arena, path, &mut postings);
                for i in 0..source.checks.len() {
                    assert_eq!(
                        expanded(shared.candidate(&mut arena, i, failed)),
                        expanded(isolated.candidate(&mut arena, i, failed))
                    );
                    for dispatch in [false, true] {
                        assert_eq!(
                            expanded(shared.cover(&mut arena, i, ok, dispatch)),
                            expanded(isolated.cover(&mut arena, i, ok, dispatch))
                        );
                    }
                    assert_eq!(
                        shared.conflict(&mut arena, i),
                        isolated.conflict(&mut arena, i)
                    );
                }
            }
        }
        // Learning both guards must not discharge a later unguarded goal.
        let absent = checks.against(&arena, &[left], &mut postings);
        assert!(absent.candidate(&mut arena, 0, failed).is_none());
        assert!(matches!(
            refute(&mut arena, vec![left, guard, failed]),
            Verdict::Refuted(_)
        ));
    }

    #[test]
    fn numeric_dispatch_uses_real_guards_and_keeps_full_fallback() {
        use kotodama_verify::term::Poly;
        let mut arena = Arena::new();
        let shared = arena.bool_var("shared");
        let base = arena.bool_var("base");
        let quote = arena.bool_var("quote");
        let allowed = arena.or(vec![base, quote]);
        let flag = arena.ite(base, Poly::int(1), Poly::zero());
        let zero = arena.eq(&flag, &Poly::zero());
        let failed = arena.not(quote);
        let extra = arena.bool_var("later");
        let index = Index::new(&arena, &[source(&[shared, zero], quote)]);
        let mut postings = Postings::default();
        let paths = index.against(&arena, &[shared, allowed, zero, extra], &mut postings);
        let (short, full) = paths
            .dispatch(&mut arena, 0, failed)
            .expect("paired dispatch");
        let all = full.expand();
        assert_eq!(all, vec![shared, allowed, zero, extra, failed]);
        assert!(!short.contains(&shared));
        assert!(short.iter().all(|p| all.contains(p)));
        assert!(matches!(refute(&mut arena, short), Verdict::Proved(_)));
        let (premises, full) = paths
            .cover(&mut arena, 0, quote, true)
            .expect("positive guard");
        assert!(!premises.contains(&failed));
        assert_eq!(full.expand(), vec![shared, allowed, zero, extra]);
        let claim = Obligation {
            assumptions: premises,
            goal: quote,
        };
        assert!(matches!(
            prove(&mut arena, &claim, LIMITS),
            Verdict::Proved(_)
        ));
        // A disjunction alone admits the other choice. The hint must
        // never establish the omitted flag test or a missing guard.
        let index = Index::new(&arena, &[source(&[shared], quote)]);
        let paths = index.against(&arena, &[shared, allowed], &mut postings);
        let (short, full) = paths
            .dispatch(&mut arena, 0, failed)
            .expect("candidate only");
        assert!(!matches!(refute(&mut arena, short), Verdict::Proved(_)));
        assert!(!matches!(
            refute(&mut arena, full.expand()),
            Verdict::Proved(_)
        ));
        assert!(
            index
                .against(&arena, &[shared, zero], &mut postings)
                .dispatch(&mut arena, 0, failed)
                .is_none()
        );
    }

    #[test]
    fn direct_conflict_preserves_the_full_failure_for_fallback() {
        let mut arena = Arena::new();
        let condition = arena.bool_var("condition");
        let failed = arena.not(condition);
        let shared = arena.bool_var("shared");
        let extra = arena.bool_var("source");
        let candidate = {
            let index = Index::new(&arena, &[source(&[shared, extra], condition)]);
            index
                .against(&arena, &[condition, shared], &mut Postings::default())
                .candidate(&mut arena, 0, failed)
        };
        // The fallback outlives the index and retains each shared path fact once.
        check_candidate(
            &mut arena,
            candidate,
            &[condition, failed],
            &[condition, shared, extra, failed],
        );
    }

    #[test]
    fn negative_short_circuit_needs_its_companion_on_this_pair() {
        let mut arena = Arena::new();
        let a = arena.bool_var("a");
        let b = arena.bool_var("b");
        let ok = arena.bool_var("ok");
        let failed = arena.not(ok);
        let rule = arena.implies(a, b);
        let clause = arena.or(vec![b, ok]);
        for both in [arena.and(vec![rule, a]), arena.and(vec![a, rule])] {
            let denied = arena.not(both);
            let index = Index::new(&arena, &[source(&[a], ok), source(&[], ok)]);
            let mut postings = Postings::default();
            let pair = index.against(&arena, &[denied, clause], &mut postings);
            let candidate = pair.candidate(&mut arena, 0, failed);
            let expected = [denied, clause, a, failed];
            check_candidate(&mut arena, candidate, &expected, &expected);
            assert!(pair.candidate(&mut arena, 1, failed).is_none());
            assert!(matches!(
                refute(&mut arena, vec![denied, clause, failed]),
                Verdict::Refuted(_)
            ));
            let missing = index.against(&arena, &[clause], &mut postings);
            assert!(missing.candidate(&mut arena, 0, failed).is_none());
            assert!(matches!(
                refute(&mut arena, vec![clause, a, failed]),
                Verdict::Refuted(_)
            ));
        }
    }

    #[test]
    fn guarded_clause_needs_every_guard_across_both_prefixes() {
        let mut arena = Arena::new();
        let condition = arena.bool_var("condition");
        let failed = arena.not(condition);
        let a = arena.bool_var("a");
        let b = arena.bool_var("b");
        let not_a = arena.not(a);
        let not_b = arena.not(b);
        let clause = arena.or(vec![not_a, condition, not_b]);
        let index = Index::new(&arena, &[source(&[b], condition), source(&[], condition)]);
        let mut postings = Postings::default();
        let pair = index.against(&arena, &[clause, a], &mut postings);
        let candidate = pair.candidate(&mut arena, 0, failed);
        check_candidate(
            &mut arena,
            candidate,
            &[a, b, clause, failed],
            &[clause, a, b, failed],
        );
        assert!(pair.candidate(&mut arena, 1, failed).is_none());
        assert!(matches!(
            refute(&mut arena, vec![clause, a, failed]),
            Verdict::Refuted(_)
        ));
    }

    #[test]
    fn grouped_guards_must_belong_to_this_pair_of_paths() {
        let mut arena = Arena::new();
        let a = arena.bool_var("a");
        let b = arena.bool_var("b");
        let c = arena.bool_var("c");
        let ok = arena.bool_var("rounded");
        let either = arena.or(vec![a, b]);
        let excluded = arena.not(either);
        let not_c = arena.not(c);
        let clause = arena.or(vec![a, b, c, ok]);
        let failed = arena.not(ok);
        let index = Index::new(
            &arena,
            &[
                source(&[excluded, not_c], ok),
                source(&[not_c], ok),
                source(&[excluded], ok),
            ],
        );
        let mut postings = Postings::default();
        let against = index.against(&arena, &[clause], &mut postings);
        let candidate = against.candidate(&mut arena, 0, failed);
        check_candidate(
            &mut arena,
            candidate,
            &[clause, excluded, not_c, failed],
            &[clause, excluded, not_c, failed],
        );
        // The shared index sees both guards but each of these prefixes
        // lacks one. A shortened proof here would hide a counterexample.
        for (i, single) in [(1, not_c), (2, excluded)] {
            assert!(against.candidate(&mut arena, i, failed).is_none());
            assert!(matches!(
                refute(&mut arena, vec![clause, single, failed]),
                Verdict::Refuted(_)
            ));
        }
        let other = index.against(&arena, &[clause, excluded], &mut postings);
        let candidate = other.candidate(&mut arena, 1, failed);
        check_candidate(
            &mut arena,
            candidate,
            &[clause, excluded, not_c, failed],
            &[clause, excluded, not_c, failed],
        );
    }

    #[test]
    fn reverse_search_requires_the_clause_on_this_source_prefix() {
        let mut arena = Arena::new();
        let guard = arena.bool_var("guard");
        let test = arena.bool_var("bytecode test");
        let condition = arena.bool_var("source test");
        let failed = arena.not(condition);
        let last = arena.not(test);
        let absent = arena.not(guard);
        let clause = arena.or(vec![absent, test]);
        let index = Index::new(
            &arena,
            &[source(&[clause], condition), source(&[guard], condition)],
        );
        let mut postings = Postings::default();
        let pair = index.against(&arena, &[guard, last], &mut postings);
        let candidate = pair.candidate(&mut arena, 0, failed);
        check_candidate(
            &mut arena,
            candidate,
            &[guard, last, clause],
            &[guard, last, clause, failed],
        );
        // The other check shares the index, but its prefix lacks the clause.
        assert!(pair.candidate(&mut arena, 1, failed).is_none());
        assert!(matches!(
            refute(&mut arena, vec![guard, last, failed]),
            Verdict::Refuted(_)
        ));
    }

    #[test]
    fn complementary_earlier_facts_can_refute_independent_failures() {
        let mut arena = Arena::new();
        let prior = arena.bool_var("prior");
        let opposite = arena.not(prior);
        let last = arena.bool_var("last");
        let condition = arena.bool_var("condition");
        let failed = arena.not(condition);
        let index = Index::new(&arena, &[source(&[opposite], condition)]);
        let candidate = index
            .against(&arena, &[prior, last], &mut Postings::default())
            .candidate(&mut arena, 0, failed);
        check_candidate(
            &mut arena,
            candidate,
            &[prior, opposite],
            &[prior, last, opposite, failed],
        );
    }

    #[test]
    fn successful_coverage_never_assumes_the_failure_being_tested() {
        let mut arena = Arena::new();
        let guard = arena.bool_var("guard");
        let condition = arena.bool_var("condition");
        let no = arena.not(guard);
        let failed = arena.not(condition);
        let clause = arena.or(vec![no, condition]);
        let index = Index::from_paths(&arena, vec![&[clause], &[]]);
        let mut postings = Postings::default();
        let enabled = index.against(&arena, &[guard], &mut postings);
        let (short, full) = enabled
            .cover(&mut arena, 0, condition, false)
            .expect("guarded check");
        assert_eq!(full.expand(), vec![guard, clause]);
        assert!(!short.contains(&failed));
        assert!(matches!(
            prove(
                &mut arena,
                &Obligation {
                    assumptions: short,
                    goal: condition
                },
                LIMITS
            ),
            Verdict::Proved(_)
        ));
        assert!(enabled.cover(&mut arena, 1, condition, false).is_none());
        assert!(enabled.conflict(&mut arena, 0).is_none());
        let denied = index.against(&arena, &[guard, failed], &mut postings);
        let facts = denied
            .conflict(&mut arena, 0)
            .expect("actual disjoint paths");
        assert!(matches!(refute(&mut arena, facts), Verdict::Proved(_)));
        assert!(denied.conflict(&mut arena, 1).is_none());
    }

    #[test]
    fn propagation_uses_only_the_supplied_guard_chain() {
        let mut arena = Arena::new();
        let a = arena.bool_var("a");
        let b = arena.bool_var("b");
        let c = arena.bool_var("c");
        let no_a = arena.not(a);
        let no_b = arena.not(b);
        let no_c = arena.not(c);
        let ab = arena.or(vec![a, b]);
        let ac = arena.or(vec![no_a, c]);
        let full = [ac, ab, no_b, no_c];
        let bad = arena.falsity();
        let used =
            super::super::unit_premises(&mut arena, &full, bad).expect("propagated contradiction");
        assert!(used.iter().all(|f| full.contains(f)));
        assert!(matches!(refute(&mut arena, used), Verdict::Proved(_)));
        for skip in 0..full.len() {
            let mut partial = full.to_vec();
            partial.remove(skip);
            assert!(super::super::unit_premises(&mut arena, &partial, bad).is_none());
            assert!(!matches!(refute(&mut arena, partial), Verdict::Proved(_)));
        }
    }
}
