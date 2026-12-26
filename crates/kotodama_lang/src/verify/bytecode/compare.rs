//! Comparison of bytecode outcomes with source outcomes.
//!
//! Both executions are deterministic and exhaustive, so they agree when
//!
//! * no condition or ending of the bytecode fails where the source returns,
//! * no condition of the source fails where the bytecode returns, and
//! * wherever both return, the result, the durable state and the queued instructions are equal.
//!
//! Every part is a set of small implications for the proof kernel. A rejection is compared by its
//! nominal error. Each bytecode path is compared with the source under the decisions of that path,
//! which the path implies.

mod clauses;
mod stream;

use super::{
    super::{
        VerificationOptions,
        exec::{Check, Failure, Machine},
        replay_obligation,
        report::{self, CertificateSummary, ObligationReport, ObligationStatus},
        state::State,
        value::{Modelled, SCALAR_SORT, Unsupported, Value, leaf_kinds, representable},
    },
    executor::{End, Run},
};
use crate::{ast::FunctionKind, semantic::TypedFunction};
use kotodama_verify::{
    Verdict,
    kernel::Obligation,
    model::Model,
    prove,
    search::Limits,
    term::{FormulaId, FormulaNode, MapId, Poly},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
};

/// Search limits of one implication. Both sides compute with the same terms, so an implication that
/// holds has a short proof; a long search is spent on one that does not.
pub(super) const LIMITS: Limits = Limits {
    steps: 600,
    // Read joins can require one conditional equation per term on each
    // branch. Keep the decision budget fixed, but allow those equations.
    lemmas: 384,
    instances: 16,
    depth: 1_000,
};
/// Open implications after which an aspect is given up.
const MAX_OPEN: usize = 4;

fn tightest(limits: Limits) -> Limits {
    Limits {
        steps: limits.steps.min(LIMITS.steps),
        lemmas: limits.lemmas.min(LIMITS.lemmas),
        instances: limits.instances.min(LIMITS.instances),
        depth: limits.depth.min(LIMITS.depth),
    }
}

/// One implication.
struct Goal {
    /// A short candidate can only prove a stronger implication. Recover
    /// all of the actual assumptions before considering a counterexample.
    full: Option<clauses::Full>,
    assumptions: Vec<FormulaId>,
    goal: FormulaId,
    note: String,
}

/// Implications that establish one aspect of the correspondence.
#[derive(Default)]
pub(super) struct Aspect {
    title: String,
    goals: Vec<Goal>,
}

impl Aspect {
    fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            goals: Vec::new(),
        }
    }

    fn push(&mut self, assumptions: Vec<FormulaId>, goal: FormulaId, note: impl Into<String>) {
        self.goals.push(Goal {
            full: None,
            assumptions,
            goal,
            note: note.into(),
        });
    }
    fn failure(
        &mut self,
        machine: &mut Machine<'_>,
        path: &[FormulaId],
        // The failure index and the position of this check in it.
        indexed: Option<(&clauses::Failures<'_>, usize)>,
        check: &Check,
        goal: FormulaId,
        note: String,
    ) {
        let failed = machine.arena.not(check.condition);
        if let Some((index, i)) = indexed {
            if goal == machine.arena.truth() {
                self.push(Vec::new(), goal, note);
                return;
            }
            if let Some((assumptions, full)) =
                index.candidate(&mut machine.arena, i, failed).or_else(|| {
                    if machine.track_rows {
                        index.dispatch(&mut machine.arena, i, failed)
                    } else {
                        None
                    }
                })
            {
                self.goals.push(Goal {
                    assumptions,
                    full: Some(full),
                    goal,
                    note,
                });
                return;
            }
        }
        let mut facts = both(path, &check.prefix);
        facts.push(failed);
        self.push(facts, goal, note);
    }
}

/// What the source does under the decisions of one bytecode path.
struct Source {
    index: Option<clauses::Index>,
    /// Index of source successes in large repeated-dispatch comparisons.
    ends: Option<clauses::Index>,
    outcomes: Vec<(State, Value)>,
    checks: Vec<Check>,
}

/// Both sides of one function.
pub(super) struct Sides<'p, 'a> {
    pub(super) function: &'p TypedFunction,
    pub(super) entry: &'a State,
    pub(super) run: &'a Run,
    depth: usize,
    source: BTreeMap<Vec<FormulaId>, Rc<Source>>,
    postings: clauses::Postings,
}

fn both(a: &[FormulaId], b: &[FormulaId]) -> Vec<FormulaId> {
    let mut seen = BTreeSet::new();
    a.iter()
        .chain(b)
        .copied()
        .filter(|fact| seen.insert(*fact))
        .collect()
}

fn describe(check: &Check) -> String {
    let what = match &check.failure {
        Failure::Fault(title) => title.clone(),
        Failure::NestedCall { binding: None, .. } => "failure of a private call".to_owned(),
        Failure::NestedCall {
            binding: Some(_), ..
        } => "failure of an imported call".to_owned(),
        Failure::Reject { identity, .. } => format!(
            "rejection with `{}`",
            identity.as_deref().unwrap_or("an unnamed error")
        ),
    };
    match &check.site {
        Some(site) => format!("{site}: {what}"),
        None => what,
    }
}

/// Aspects in the order they are reported.
struct Aspects {
    reductions: Option<Aspect>,
    has_unreachable: bool,
    /// Paths the bytecode was split into that no input reaches.
    unreachable: Aspect,
    covers_source: Aspect,
    covers_bytecode: Aspect,
    rejections: Aspect,
    result: Aspect,
    durable: BTreeMap<String, Aspect>,
    effects: Aspect,
}

impl Aspects {
    fn new(entry: &State, run: &Run) -> Self {
        let names = entry
            .durable
            .scalars
            .keys()
            .chain(entry.durable.maps.keys());
        Self {
            reductions: (!run.reductions.is_empty())
                .then(|| Aspect::new("each arithmetic branch decision follows from its premise")),
            has_unreachable: run
                .ends
                .iter()
                .any(|e| matches!(e.what, End::Unreachable { .. })),
            unreachable: Aspect::new(
                "every number the bytecode uses as a machine word is enumerated",
            ),
            covers_source: Aspect::new("the bytecode returns wherever the source returns"),
            covers_bytecode: Aspect::new("the bytecode returns only where the source returns"),
            rejections: Aspect::new("the bytecode rejects with the error of the source"),
            result: Aspect::new("the result is the source result"),
            durable: names
                .map(|name| {
                    let title = format!("`{name}` is left as the source leaves it");
                    (name.clone(), Aspect::new(title))
                })
                .collect(),
            effects: Aspect::new("the queued ledger effects are those of the source"),
        }
    }

    // The layout is fixed by the whole run. In particular, an unreachable
    // path in the last batch must have its own slot from the beginning.
    fn ordered(&mut self) -> impl Iterator<Item = &mut Aspect> {
        self.reductions
            .iter_mut()
            .chain(self.has_unreachable.then_some(&mut self.unreachable))
            .chain([
                &mut self.covers_source,
                &mut self.covers_bytecode,
                &mut self.rejections,
                &mut self.result,
            ])
            .chain(self.durable.values_mut())
            .chain(std::iter::once(&mut self.effects))
    }
}

pub(super) fn segmented(machine: &Machine<'_>) -> bool {
    machine.join_breaks || machine.join_deletes || (machine.source_retry && machine.guarded_returns)
}

/// One original path, in the same order for eager and streamed comparisons.
#[derive(Clone, Copy)]
enum PathItem<'a> {
    Check(&'a Check),
    End(&'a End),
}

fn paths(run: &Run) -> impl Iterator<Item = (&[FormulaId], PathItem<'_>)> {
    run.checks
        .iter()
        .map(|c| (c.forks.as_slice(), PathItem::Check(&c.what)))
        .chain(
            run.ends
                .iter()
                .map(|e| (e.forks.as_slice(), PathItem::End(&e.what))),
        )
}

impl<'p, 'a> Sides<'p, 'a> {
    pub(super) fn new(function: &'p TypedFunction, entry: &'a State, run: &'a Run) -> Self {
        Self {
            function,
            entry,
            run,
            // Cap every source replay using all returns, including later batches.
            depth: run
                .ends
                .iter()
                .filter(|e| matches!(e.what, End::Return { .. }))
                .map(|e| e.forks.len())
                .max()
                .unwrap_or(0),
            source: BTreeMap::new(),
            postings: clauses::Postings::default(),
        }
    }

    /// The source under the decisions of a bytecode path. Everything the source does for inputs
    /// that satisfy them is covered, and where they decide its branches it follows one branch, so
    /// both sides compute with the same terms.
    fn source(&mut self, machine: &mut Machine<'p>, forks: &[FormulaId]) -> Modelled<Rc<Source>> {
        let segmented = segmented(machine);
        // Compare against every source outcome under the weaker prefix.
        // The complete bytecode path stays on the other side.
        let forks = if segmented { self.prefix(forks) } else { forks };
        if let Some(known) = self.source.get(forks) {
            return Ok(Rc::clone(known));
        }
        let mut entry = self.entry.clone();
        entry.path.extend_from_slice(forks);
        machine.checks.clear();
        let outcomes = machine
            .run_exactly(self.function, entry)
            .map_err(|Unsupported(reason)| Unsupported::new(format!("source: {reason}")))?;
        let source = Rc::new(Source {
            ends: ((machine.repeated_calls || machine.private_lists) && machine.join_effects).then(
                || {
                    clauses::Index::from_paths(
                        &machine.arena,
                        outcomes
                            .iter()
                            .map(|(state, _)| state.path.as_slice())
                            .collect(),
                    )
                },
            ),
            index: segmented.then(|| clauses::Index::new(&machine.arena, &machine.checks)),
            outcomes,
            checks: core::mem::take(&mut machine.checks),
        });
        self.source.insert(forks.to_vec(), Rc::clone(&source));
        Ok(source)
    }

    /// Whether the facts of some returning path and its source outcome are not contradictory.
    #[cfg(test)]
    pub(super) fn possible(&mut self, machine: &mut Machine<'p>) -> Modelled<bool> {
        let run = self.run;
        let falsity = machine.arena.falsity();
        for end in &run.ends {
            let End::Return { state, .. } = &end.what else {
                continue;
            };
            let source = self.source(machine, &end.forks)?;
            for (expected, _) in &source.outcomes {
                let mut assumptions = both(&expected.path, &state.path);
                assumptions.extend(both(&expected.commit, &state.commit));
                let obligation = Obligation {
                    assumptions,
                    goal: falsity,
                };
                let verdict = prove(&mut machine.arena, &obligation, LIMITS);
                if matches!(verdict, Verdict::Refuted(_)) {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    /// Everything that has to be proved.
    pub(super) fn aspects(&mut self, machine: &mut Machine<'p>) -> Modelled<Vec<Aspect>> {
        let mut aspects = Aspects::new(self.entry, self.run);
        let keys = skolem_keys(machine, self.entry)?;
        if let Some(reductions) = &mut aspects.reductions {
            for (&(fact, decision), &at) in &self.run.reductions {
                reductions.push(vec![fact], decision, format!("branch at instruction {at}"));
            }
        }
        for item in paths(self.run) {
            self.collect(machine, &mut aspects, &keys, item)?;
        }
        Ok(aspects.ordered().map(std::mem::take).collect())
    }

    fn prefix<'b>(&self, forks: &'b [FormulaId]) -> &'b [FormulaId] {
        &forks[..forks.len().min(self.depth)]
    }

    fn collect(
        &mut self,
        machine: &mut Machine<'p>,
        aspects: &mut Aspects,
        keys: &BTreeMap<String, Vec<Poly>>,
        (forks, item): (&[FormulaId], PathItem<'_>),
    ) -> Modelled<()> {
        let source = self.source(machine, forks)?;
        match item {
            PathItem::Check(check) => {
                conditional_fault(machine, aspects, &source, check, &mut self.postings)
            }
            PathItem::End(end) => match end {
                End::Return {
                    state,
                    present,
                    value,
                } => self.returned(machine, aspects, &source, (state, present, value), keys)?,
                End::Reject {
                    path,
                    identity,
                    code,
                    at,
                } => rejected(
                    machine,
                    aspects,
                    &source,
                    (path, identity, code, *at),
                    &mut self.postings,
                ),
                End::Trap { path, reason, at } => {
                    trapped(
                        machine,
                        aspects,
                        &source,
                        (path, reason, *at),
                        &mut self.postings,
                    );
                }
                End::Unreachable { path, reason, at } => {
                    let falsity = machine.arena.falsity();
                    aspects.unreachable.push(
                        path.clone(),
                        falsity,
                        format!("instruction {at}: {reason}"),
                    );
                }
            },
        }
        Ok(())
    }

    /// A path on which the bytecode returns.
    fn returned(
        &mut self,
        machine: &mut Machine<'_>,
        aspects: &mut Aspects,
        source: &Source,
        (state, present, value): (&State, &BTreeMap<String, bool>, &Value),
        keys: &BTreeMap<String, Vec<Poly>>,
    ) -> Modelled<()> {
        let indexed = source
            .index
            .as_ref()
            .filter(|_| source.ends.is_some())
            .map(|x| x.against(&machine.arena, &state.path, &mut self.postings));
        for (i, check) in source.checks.iter().enumerate() {
            if let Some((assumptions, full)) = indexed
                .as_ref()
                .and_then(|ix| ix.cover(&mut machine.arena, i, check.condition, machine.track_rows))
            {
                aspects.covers_bytecode.goals.push(Goal {
                    assumptions,
                    goal: check.condition,
                    full: Some(full),
                    note: describe(check),
                });
                continue;
            }
            aspects.covers_bytecode.push(
                both(&state.path, &check.prefix),
                check.condition,
                format!("source: {}", describe(check)),
            );
        }
        let ix = source
            .ends
            .as_ref()
            .map(|q| q.against(&machine.arena, &state.path, &mut self.postings));
        for (j, (expected, result)) in source.outcomes.iter().enumerate() {
            // A kernel-proved contradiction rules out this pair for
            // every return component. Place that stronger implication
            // in the result obligations for ordinary proof and replay.
            if let Some(assumptions) = ix.as_ref().and_then(|v| v.conflict(&mut machine.arena, j))
                && incompatible(machine, &mut aspects.result, assumptions)
            {
                continue;
            }
            let facts = both(&expected.path, &state.path);
            let bad = machine.arena.falsity();
            if source.ends.is_some()
                && let Some(assumptions) = decisive(machine, &facts, bad)
                && incompatible(machine, &mut aspects.result, assumptions)
            {
                continue;
            }
            // The bytecode returns the contents of its lists, as the host encodes them.
            let result = Machine::contents(expected, result)?;
            let same = Value::equal(&mut machine.arena, &result, value)?;
            aspects.result.push(facts.clone(), same, "");
            for (name, initial) in &self.entry.durable.scalars {
                let Some(aspect) = aspects.durable.get_mut(name) else {
                    continue;
                };
                let same = match (
                    expected.durable.scalars.get(name),
                    state.durable.scalars.get(name),
                ) {
                    (Some(wanted), Some(found)) => {
                        if present.get(name).copied().unwrap_or(false) {
                            Value::equal(&mut machine.arena, wanted, found)?
                        } else {
                            // A scalar that does not exist: it did not exist before, and the source
                            // has not written it either.
                            let absent = self.function.modifiers.kind == FunctionKind::Hajimari;
                            machine.arena.boolean(absent && wanted == initial)
                        }
                    }
                    _ => machine.arena.falsity(),
                };
                aspect.push(facts.clone(), same, "");
            }
            for (name, key) in keys {
                let Some(aspect) = aspects.durable.get_mut(name) else {
                    continue;
                };
                let (Some(wanted), Some(found)) = (
                    expected.durable.maps.get(name),
                    state.durable.maps.get(name),
                ) else {
                    let falsity = machine.arena.falsity();
                    aspect.push(facts.clone(), falsity, "");
                    continue;
                };
                // Later scans can observe a deleted position even when every
                // key has the same membership and value at return.
                let positions = machine.arena.eq(&wanted.positions, &found.positions);
                if positions != machine.arena.truth() {
                    aspect.push(facts.clone(), positions, "map scan positions at return");
                }
                let pairs = core::iter::once((wanted.present, found.present)).chain(
                    wanted
                        .leaves
                        .iter()
                        .copied()
                        .zip(found.leaves.iter().copied()),
                );
                for (a, b) in pairs {
                    let same = same_at(machine, a, b, key);
                    aspect.push(facts.clone(), same, "");
                }
            }
            let (wanted, found) = (
                &expected.durable.ledger.queued,
                &state.durable.ledger.queued,
            );
            let same = machine.arena.eq(wanted, found);
            aspects.effects.push(facts, same, "");
        }
        Ok(())
    }
}

/// Only a positive kernel result can replace the individual component
/// checks. Re-discharge and export this contradiction through the same
/// pipeline as any other goal. A failed hint falls back to comparison.
fn incompatible(
    machine: &mut Machine<'_>,
    result: &mut Aspect,
    assumptions: Vec<FormulaId>,
) -> bool {
    let query = Obligation {
        assumptions,
        goal: machine.arena.falsity(),
    };
    if let Verdict::Proved(_) = prove(&mut machine.arena, &query, LIMITS) {
        result.push(query.assumptions, query.goal, "incompatible return");
        return true;
    }
    false
}

/// A condition without which the bytecode faults.
fn conditional_fault(
    machine: &mut Machine<'_>,
    aspects: &mut Aspects,
    source: &Source,
    check: &Check,
    postings: &mut clauses::Postings,
) {
    let idx = source
        .ends
        .as_ref()
        .map(|q| q.against(&machine.arena, &check.prefix, postings));
    for (i, (state, _)) in source.outcomes.iter().enumerate() {
        if let Some((assumptions, full)) = idx
            .as_ref()
            .and_then(|ix| ix.cover(&mut machine.arena, i, check.condition, machine.track_rows))
        {
            aspects.covers_source.goals.push(Goal {
                assumptions,
                goal: check.condition,
                full: Some(full),
                note: describe(check),
            });
            continue;
        }
        aspects.covers_source.push(
            both(&state.path, &check.prefix),
            check.condition,
            describe(check),
        );
    }
    let mut faulted = check.prefix.clone();
    faulted.push(machine.arena.not(check.condition));
    if let Failure::NestedCall { binding, inputs } = &check.failure {
        // An opaque refusal can be a child contract's nominal rejection.
        // A generic trap or an unrelated nested call cannot stand in for it.
        let index = source
            .index
            .as_ref()
            .filter(|_| source.ends.is_some())
            .map(|x| x.against(&machine.arena, &faulted, postings));
        for (i, expected) in source.checks.iter().enumerate() {
            let goal = match &expected.failure {
                Failure::NestedCall {
                    binding: other,
                    inputs: args,
                } if binding == other && inputs.len() == args.len() => {
                    let equal = inputs
                        .iter()
                        .zip(args)
                        .map(|(x, y)| machine.arena.eq(x, y))
                        .collect();
                    machine.arena.and(equal)
                }
                _ => machine.arena.falsity(),
            };
            aspects.rejections.failure(
                machine,
                &faulted,
                index.as_ref().map(|index| (index, i)),
                expected,
                goal,
                format!("{}, source: {}", describe(check), describe(expected)),
            );
        }
    } else {
        faults_are_faults(
            machine,
            aspects,
            source,
            &faulted,
            &describe(check),
            postings,
        );
    }
}

/// A path on which the bytecode traps.
fn trapped(
    machine: &mut Machine<'_>,
    aspects: &mut Aspects,
    source: &Source,
    (path, reason, at): (&[FormulaId], &str, usize),
    postings: &mut clauses::Postings,
) {
    let note = format!("instruction {at}: {reason}");
    let falsity = machine.arena.falsity();
    for (state, _) in &source.outcomes {
        aspects
            .covers_source
            .push(both(&state.path, path), falsity, note.clone());
    }
    faults_are_faults(machine, aspects, source, path, &note, postings);
}

/// Where the bytecode faults the source does not reject with a nominal error.
fn faults_are_faults(
    machine: &mut Machine<'_>,
    aspects: &mut Aspects,
    source: &Source,
    path: &[FormulaId],
    note: &str,
    postings: &mut clauses::Postings,
) {
    let falsity = machine.arena.falsity();
    let indexed = source
        .index
        .as_ref()
        .map(|x| x.against(&machine.arena, path, postings));
    for (i, check) in source.checks.iter().enumerate() {
        if matches!(
            check.failure,
            Failure::Reject { .. } | Failure::NestedCall { .. }
        ) {
            aspects.rejections.failure(
                machine,
                path,
                indexed.as_ref().map(|index| (index, i)),
                check,
                falsity,
                format!("{note}, source: {}", describe(check)),
            );
        }
    }
}

/// A path on which the bytecode rejects with a nominal error: the source does, with the same one.
fn rejected(
    machine: &mut Machine<'_>,
    aspects: &mut Aspects,
    source: &Source,
    (path, identity, code, at): (&[FormulaId], &str, &Poly, usize),
    postings: &mut clauses::Postings,
) {
    let falsity = machine.arena.falsity();
    for (state, _) in &source.outcomes {
        aspects.covers_source.push(
            both(&state.path, path),
            falsity,
            format!("instruction {at}: rejection with `{identity}`"),
        );
    }
    let indexed = source
        .index
        .as_ref()
        .map(|x| x.against(&machine.arena, path, postings));
    for (i, check) in source.checks.iter().enumerate() {
        let goal = match &check.failure {
            Failure::Reject {
                identity: Some(name),
                code: Some(expected),
            } if name == identity => machine.arena.eq(code, expected),
            _ => falsity,
        };
        aspects.rejections.failure(
            machine,
            path,
            indexed.as_ref().map(|index| (index, i)),
            check,
            goal,
            format!("instruction {at}, source: {}", describe(check)),
        );
    }
}

fn skolem(machine: &mut Machine<'_>) -> Poly {
    let name = machine.fresh.name("key");
    Poly::term(machine.arena.var(&name, SCALAR_SORT))
}

/// One arbitrary key of every map.
fn skolem_keys(machine: &mut Machine<'_>, entry: &State) -> Modelled<BTreeMap<String, Vec<Poly>>> {
    entry
        .durable
        .maps
        .iter()
        .map(|(name, map)| {
            let width = leaf_kinds(&map.key)?.len();
            let key = (0..width).map(|_| skolem(machine)).collect();
            Ok((name.clone(), key))
        })
        .collect()
}

/// Two maps agree at an arbitrary key.
fn same_at(machine: &mut Machine<'_>, a: MapId, b: MapId, key: &[Poly]) -> FormulaId {
    if a == b {
        return machine.arena.truth();
    }
    let left = machine.arena.select(a, key.to_vec());
    let right = machine.arena.select(b, key.to_vec());
    machine.arena.eq(&left, &right)
}

/// Assumptions that decide the goal by themselves, if there are such.
fn decisive(
    machine: &mut Machine<'_>,
    assumptions: &[FormulaId],
    goal: FormulaId,
) -> Option<Vec<FormulaId>> {
    if goal == machine.arena.truth() {
        return Some(Vec::new());
    }
    if machine.repeated_calls || machine.private_lists {
        if assumptions.contains(&goal) {
            return Some(vec![goal]);
        }
        if let FormulaNode::And(parts) = machine.arena.formula(goal)
            && parts.iter().all(|p| assumptions.contains(p))
        {
            return Some(parts.to_vec());
        }
    }
    let mut facts = BTreeSet::new();
    let mut pending = assumptions.to_vec();
    while let Some(fact) = pending.pop() {
        if let FormulaNode::And(parts) = machine.arena.formula(fact) {
            pending.extend(parts.iter().copied());
        }
        facts.insert(fact);
    }
    if facts.contains(&goal) {
        // The goal may be a part of one conjunction.
        return Some(
            assumptions
                .iter()
                .copied()
                .filter(|fact| *fact == goal || mentions(machine, *fact, goal))
                .collect(),
        );
    }
    let contradiction = facts
        .iter()
        .copied()
        .find(|fact| match machine.arena.formula(*fact) {
            FormulaNode::False => true,
            FormulaNode::Not(inner) => facts.contains(inner),
            _ => false,
        });
    let Some(contradiction) = contradiction else {
        let prior = guarded_premises(machine, assumptions, &facts, goal);
        if !(machine.repeated_calls || machine.private_lists) || prior.is_some() {
            return prior;
        }
        return unit_premises(&mut machine.arena, assumptions, goal);
    };
    let positive = match machine.arena.formula(contradiction) {
        FormulaNode::Not(inner) => *inner,
        _ => contradiction,
    };
    Some(
        assumptions
            .iter()
            .copied()
            .filter(|fact| {
                [contradiction, positive]
                    .into_iter()
                    .any(|part| *fact == part || mentions(machine, *fact, part))
            })
            .collect(),
    )
}

/// Track original premises through a bounded number of unit propagation
/// rounds. A derived fact never becomes an assumption in the certificate.
fn unit_premises(
    arena: &mut kotodama_verify::term::Arena,
    assumptions: &[FormulaId],
    goal: FormulaId,
) -> Option<Vec<FormulaId>> {
    let mut support = BTreeMap::new();
    for &f in assumptions {
        support.insert(f, vec![f]);
    }
    for _ in 0..8 {
        let before = support.len();
        // A derived conjunction may itself contain the required guard.
        // Carry only the original clauses into the kernel, including for
        // the dual case of a negated disjunction.
        let mut expanded = Vec::new();
        for (&fact, sources) in &support {
            match arena.formula(fact) {
                FormulaNode::And(parts) => {
                    for &x in parts {
                        expanded.push((x, sources.clone()));
                    }
                }
                FormulaNode::Not(inner) => {
                    if let FormulaNode::Or(parts) = arena.formula(*inner) {
                        for x in parts.clone() {
                            expanded.push((arena.not(x), sources.clone()));
                        }
                    }
                }
                _ => {}
            }
        }
        for (x, sources) in expanded {
            if x == goal {
                return Some(sources);
            }
            if let Some(denial) = support.get(&arena.not(x)) {
                return Some(sources.into_iter().chain(denial.iter().copied()).collect());
            }
            support.entry(x).or_insert(sources);
        }
        for &f in assumptions {
            let FormulaNode::Or(parts) = arena.formula(f) else {
                continue;
            };
            if parts.len() > 8 {
                continue;
            }
            let mut found = None;
            let mut base = vec![f];
            for p in parts.clone() {
                let no = arena.not(p);
                if let Some(used) = support.get(&no) {
                    base.extend_from_slice(used);
                } else if found.is_none() {
                    found = Some(p);
                } else {
                    base.clear();
                    break;
                }
            }
            if base.is_empty() {
                continue;
            }
            base.sort_unstable();
            base.dedup();
            if base.len() > 14 {
                continue;
            }
            match found {
                Some(p) if p != goal => {
                    support.entry(p).or_insert(base);
                }
                _ => return Some(base),
            }
        }
        if before == support.len() {
            break;
        }
    }
    None
}

/// A path merged under a guard g contains implications such as ¬g ∨ p.
/// Isolate the clause and the facts refuting all alternatives except
/// the goal. These are candidate premises only. The kernel checks the
/// implication and an unsuccessful attempt falls back to the full path.
fn guarded_premises(
    machine: &mut Machine<'_>,
    assumptions: &[FormulaId],
    facts: &BTreeSet<FormulaId>,
    goal: FormulaId,
) -> Option<Vec<FormulaId>> {
    let select = |machine: &Machine<'_>, parts: &[FormulaId]| {
        assumptions
            .iter()
            .copied()
            .filter(|fact| {
                parts
                    .iter()
                    .any(|p| fact == p || mentions(machine, *fact, *p))
            })
            .collect::<Vec<_>>()
    };
    if let FormulaNode::Or(parts) = machine.arena.formula(goal)
        && let Some(part) = parts.iter().find(|part| facts.contains(part))
    {
        return Some(select(machine, &[*part]));
    }
    let mut required = Vec::new();
    // A single failed disjunction can exclude several alternatives.
    // Pick the original fact for each, so replay checks the entire
    // premise even when it came from a conjunction.
    let mut negated = BTreeMap::new();
    let mut paired = BTreeMap::new();
    for &fact in facts {
        if machine.join_effects {
            clauses::exclusions(&machine.arena, fact, |part, other| {
                if facts.contains(&other) {
                    paired.insert(part, [fact, other]);
                }
            });
        }
        if let FormulaNode::Not(inner) = machine.arena.formula(fact)
            && let FormulaNode::Or(parts) = machine.arena.formula(*inner)
        {
            for &part in parts {
                negated.insert(part, fact);
            }
        }
    }
    // A return join may wrap the same check in two clauses with
    // complementary guards. Collect the original premises for both.
    // The kernel must still prove the goal from these premises alone.
    let mut branches = BTreeMap::<FormulaId, Vec<FormulaId>>::new();
    for fact in facts {
        let FormulaNode::Or(parts) = machine.arena.formula(*fact) else {
            continue;
        };
        let guarded = parts.contains(&goal);
        let mut missing = None;
        required.clear();
        required.push(*fact);
        for part in parts.clone() {
            if part == goal {
                continue;
            }
            let opposite = machine.arena.not(part);
            if !facts.contains(&opposite) {
                if let Some(&premise) = negated.get(&part) {
                    required.push(premise);
                    continue;
                }
                if let Some(pair) = paired.get(&part) {
                    required.extend_from_slice(pair);
                    continue;
                }
                if guarded && missing.is_none() {
                    missing = Some(part);
                    continue;
                }
                required.clear();
                break;
            }
            required.push(opposite);
        }
        if !required.is_empty() {
            if let Some(guard) = missing {
                let opposite = machine.arena.not(guard);
                if let Some(other) = branches.get(&opposite) {
                    required.extend_from_slice(other);
                    return Some(select(machine, &required));
                }
                branches.insert(guard, required.clone());
            } else {
                return Some(select(machine, &required));
            }
        }
    }
    None
}

/// Whether a conjunction has this part.
fn mentions(machine: &Machine<'_>, fact: FormulaId, part: FormulaId) -> bool {
    matches!(machine.arena.formula(fact), FormulaNode::And(parts) if parts.contains(&part))
}

/// Why a counterexample need not be one of the program, if it need not: it rests on a value the
/// logic knows nothing about.
fn unconfirmed(machine: &Machine<'_>, model: &Model) -> Option<String> {
    // Ledger contents and references are inputs; different sequences of instructions are different.
    let inputs = ["queued:", "restricted_balance.", "contract_at."];
    if let Some(function) = model
        .applied_functions(&machine.arena)
        .find(|name| !inputs.iter().any(|input| name.starts_with(input)))
    {
        let function = function.split_once('.').map_or(function, |(name, _)| name);
        return Some(format!(
            "no proof found, and a difference would depend on the value of `{function}`"
        ));
    }
    model
        .applied_predicates(&machine.arena)
        .find(|(name, args, holds)| match *name {
            "representable" => args.first().map(representable) != Some(*holds),
            name => name.starts_with("accepts:"),
        })
        .map(|_| {
            "no proof found, and a difference would depend on which arguments the host accepts"
                .to_owned()
        })
}

/// Certificates of one aspect.
struct Proofs {
    nodes: usize,
    rendered: String,
    lean: Option<String>,
    open: usize,
}

/// On long row scans, different outcomes can share a tiny proof under
/// unrelated prefix facts. Keep a bounded index into this aspect's
/// transcript. Each entry is the actual obligation checked by the kernel
/// in this arena, never the candidate that led to it.
#[derive(Default)]
struct Supports {
    recent: std::collections::VecDeque<(Vec<FormulaId>, FormulaId)>,
}

impl Supports {
    fn remember(&mut self, proved: &Obligation) {
        if proved.assumptions.len() <= 512 {
            if self.recent.len() == 16 {
                self.recent.pop_front();
            }
            self.recent
                .push_back((proved.assumptions.clone(), proved.goal));
        }
    }

    fn covers(&self, facts: &[FormulaId], goal: FormulaId) -> bool {
        self.recent.iter().rev().any(|(needed, conclusion)| {
            *conclusion == goal && needed.iter().all(|id| facts.contains(id))
        })
    }
}

/// Keep one proof transcript and search history for each report position.
/// The cache keys are precisely the kernel-checked implications.
struct Discharge {
    out: ObligationReport,
    proofs: Proofs,
    name: String,
    limits: Limits,
    seen: BTreeSet<(Vec<FormulaId>, FormulaId)>,
    supports: Supports,
    schemas: BTreeMap<String, String>,
}

impl Discharge {
    fn new(
        machine: &Machine<'_>,
        function: &TypedFunction,
        title: String,
        name: String,
        options: &VerificationOptions,
    ) -> Self {
        let mut out = report::bytecode(machine.program, function, title);
        out.status = ObligationStatus::Proved;
        Self {
            out,
            proofs: Proofs {
                nodes: 0,
                rendered: String::new(),
                lean: options.emit_lean.then(String::new),
                open: 0,
            },
            name,
            limits: tightest(options.limits),
            seen: BTreeSet::new(),
            supports: Supports::default(),
            schemas: BTreeMap::new(),
        }
    }

    fn finish(mut self, machine: &mut Machine<'_>) -> ObligationReport {
        // Only a globally empty aspect receives a trivial certificate.
        if self.seen.is_empty() && self.out.status == ObligationStatus::Proved {
            let mut empty = Aspect::default();
            empty.push(Vec::new(), machine.arena.truth(), "");
            contribute(machine, &mut self, empty.goals);
        }
        if self.out.status == ObligationStatus::Proved {
            self.out.certificate = Some(CertificateSummary {
                nodes: self.proofs.nodes,
                digest: hex::encode(
                    iroha_crypto::Hash::new(self.proofs.rendered.as_bytes()).as_ref(),
                ),
            });
            self.out.lean = self.proofs.lean;
        }
        self.out
    }
}

/// Prove every implication of one aspect. `name` identifies its exported theorems.
pub(super) fn discharge(
    machine: &mut Machine<'_>,
    function: &TypedFunction,
    aspect: Aspect,
    name: &str,
    options: &VerificationOptions,
) -> ObligationReport {
    let mut proof = Discharge::new(machine, function, aspect.title, name.to_owned(), options);
    contribute(machine, &mut proof, aspect.goals);
    proof.finish(machine)
}

fn contribute(machine: &mut Machine<'_>, proof: &mut Discharge, goals: Vec<Goal>) {
    let limits = proof.limits;
    let Discharge {
        out,
        proofs,
        name,
        seen,
        supports,
        schemas,
        ..
    } = proof;
    for goal in goals {
        if out.status == ObligationStatus::Refuted || proofs.open == MAX_OPEN {
            break;
        }
        if seen.contains(&(goal.assumptions.clone(), goal.goal)) {
            continue;
        }
        // The fewest assumptions first; a counterexample needs all of them.
        let mut attempts = Vec::new();
        if let Some(assumptions) = decisive(machine, &goal.assumptions, goal.goal) {
            attempts.push(assumptions);
        }
        attempts.push(goal.assumptions);
        let last = attempts.len() - 1 + usize::from(goal.full.is_some());
        let fallback = goal.full.into_iter().map(clauses::Full::expand);
        for (attempt, assumptions) in attempts.into_iter().chain(fallback).enumerate() {
            // A proof from a fallback's full path must not be reused as a
            // proof from a smaller set of assumptions on another path.
            let key = (assumptions, goal.goal);
            let long_scan = machine.track_rows && key.0.len() >= 64;
            if seen.contains(&key) || (long_scan && supports.covers(&key.0, key.1)) {
                break;
            }
            let obligation = Obligation {
                assumptions: key.0,
                goal: goal.goal,
            };
            let verdict = prove(&mut machine.arena, &obligation, limits);
            if let Verdict::Proved(certificate) = &verdict {
                let obligation = replay_obligation(&mut machine.arena, obligation, certificate);
                if long_scan {
                    supports.remember(&obligation);
                }
                if seen.contains(&(obligation.assumptions.clone(), obligation.goal)) {
                    break;
                }
                proofs.nodes += certificate.nodes();
                proofs.rendered.push_str(&format!("{certificate:?}\n"));
                if let Some(lean) = &mut proofs.lean {
                    let theorem = format!("{name}_{}", seen.len() + 1);
                    let generalized = if segmented(machine) {
                        super::boolean::generalize(&mut machine.arena, &obligation, certificate)
                    } else {
                        None
                    };
                    if let Some((arena, claim, proof, atoms)) = generalized {
                        // The native kernel checked the exact certificate.
                        // Lean proves its stronger universal form for every
                        // assignment of the original closed atoms. Reuse
                        // only byte-identical propositions AND certificates.
                        let key =
                            kotodama_verify::lean::export(&arena, "Comparison0", &claim, &proof);
                        let schema = schemas.entry(key).or_insert_with(|| {
                            lean.push_str(&kotodama_verify::lean::export(
                                &arena, &theorem, &claim, &proof,
                            ));
                            theorem.clone()
                        });
                        lean.push_str(&format!(
                            "\n-- {theorem} uses {schema} with p1 onwards = {atoms:?}\n"
                        ));
                    } else {
                        lean.push_str(&kotodama_verify::lean::export(
                            &machine.arena,
                            &theorem,
                            &obligation,
                            certificate,
                        ));
                        lean.push('\n');
                    }
                }
                seen.insert((obligation.assumptions, obligation.goal));
                break;
            }
            if attempt == last {
                open(machine, out, proofs, verdict, &goal.note);
            }
        }
    }
}

/// Record an implication that is not proved.
fn open(
    machine: &Machine<'_>,
    out: &mut ObligationReport,
    proofs: &mut Proofs,
    verdict: Verdict,
    note: &str,
) {
    let reason = match verdict {
        Verdict::Proved(_) => return,
        Verdict::Refuted(model) => match unconfirmed(machine, &model) {
            None => {
                out.status = ObligationStatus::Refuted;
                out.counterexample = report::counterexample(&machine.arena, machine, &model);
                out.detail = (!note.is_empty()).then(|| note.to_owned());
                return;
            }
            Some(reason) => reason,
        },
        Verdict::Unknown(reason) => reason,
    };
    proofs.open += 1;
    if out.status == ObligationStatus::Proved {
        out.status = ObligationStatus::Unknown;
        out.detail = Some(if note.is_empty() {
            reason
        } else {
            format!("{note}: {reason}")
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        compiler::CompilerOptions,
        semantic::TypedProgram,
        session::{CompileRequest, CompilerSession},
    };
    use kotodama_verify::rational::Rational;

    fn empty_program() -> TypedProgram {
        let session = CompilerSession::new(CompilerOptions::default());
        let request = CompileRequest {
            source: "seiyaku Empty { view fn one() authorize(anyone) -> int { 1 } }",
            source_name: None,
        };
        let parsed = session.parse_compilation_unit(request).expect("parses");
        let resolved = session.resolve_compilation_unit(parsed).expect("resolves");
        session
            .type_effect_compilation_unit(resolved)
            .expect("checks")
    }

    #[test]
    fn indexed_failure_replays_the_selected_source_prefix() {
        let program = empty_program();
        let mut machine = Machine::new(&program, BTreeSet::new());
        let guard = machine.arena.bool_var("guard");
        let condition = machine.arena.bool_var("condition");
        let failed = machine.arena.not(condition);
        let check = Check {
            prefix: vec![guard],
            condition,
            failure: Failure::Fault("fault".into()),
            site: None,
        };
        let index = clauses::Index::from_paths(&machine.arena, vec![&[], &check.prefix]);
        let mut postings = clauses::Postings::default();
        let path = [condition];
        let indexed = index.against(&machine.arena, &path, &mut postings);
        let mut aspect = Aspect::default();
        let goal = machine.arena.falsity();
        aspect.failure(
            &mut machine,
            &path,
            Some((&indexed, 1)),
            &check,
            goal,
            describe(&check),
        );
        let query = aspect.goals.pop().expect("failure obligation");
        assert_eq!(query.assumptions, vec![condition, failed]);
        let full = query.full.expect("fallback").expand();
        assert_eq!(full, vec![condition, guard, failed]);

        aspect.failure(&mut machine, &path, None, &check, goal, describe(&check));
        let direct = aspect.goals.pop().expect("unindexed failure obligation");
        assert!(direct.full.is_none());
        assert_eq!(direct.assumptions, full);
    }

    #[test]
    fn a_difference_that_rests_on_an_unknown_function_is_not_confirmed() {
        let program = empty_program();
        let mut machine = Machine::new(&program, BTreeSet::new());
        let x = Poly::term(machine.arena.var("x", SCALAR_SORT));
        let mut model = |name: &str, predicate: bool| {
            let mut formula = machine.arena.falsity();
            let mut value = Poly::zero();
            if predicate {
                let symbol = machine.arena.predicate(name);
                formula = machine.arena.pred(symbol, vec![x.clone()]);
            } else {
                let symbol = machine.arena.function(name, SCALAR_SORT);
                value = machine.arena.app(symbol, vec![x.clone()]);
            }
            let goal = if predicate {
                formula
            } else {
                machine.arena.eq(&value, &Poly::int(3))
            };
            let obligation = Obligation {
                assumptions: Vec::new(),
                goal,
            };
            let verdict = prove(&mut machine.arena, &obligation, LIMITS);
            match verdict {
                Verdict::Refuted(model) => unconfirmed(&machine, &model),
                other => panic!("{other:?}"),
            }
        };
        assert!(model("quotient", false).is_some());
        assert!(model("queued:transfer/1", false).is_none());
        // Zero is representable, so a model that denies it proves nothing.
        assert!(model("representable", true).is_some());
        assert!(model("accepts:hash/1", true).is_some());
        assert!(model("is:AccountId", true).is_none());
        assert!(representable(&Rational::zero()));
    }

    #[test]
    fn tighter_limits_win() {
        let caller = Limits {
            steps: 10,
            lemmas: usize::MAX,
            instances: 1,
            depth: usize::MAX,
        };
        let limits = tightest(caller);
        assert_eq!((limits.steps, limits.lemmas), (10, LIMITS.lemmas));
        assert_eq!((limits.instances, limits.depth), (1, LIMITS.depth));
    }
}
