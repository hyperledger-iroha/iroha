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
    assumptions: Vec<FormulaId>,
    goal: FormulaId,
    note: String,
}

/// Implications that establish one aspect of the correspondence.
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
            assumptions,
            goal,
            note: note.into(),
        });
    }
}

/// What the source does under the decisions of one bytecode path.
struct Source {
    outcomes: Vec<(State, Value)>,
    checks: Vec<Check>,
}

/// Both sides of one function.
pub(super) struct Sides<'p, 'a> {
    pub(super) function: &'p TypedFunction,
    pub(super) entry: &'a State,
    pub(super) run: &'a Run,
    source: BTreeMap<Vec<FormulaId>, Rc<Source>>,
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
        Failure::NestedCall { .. } => "failure of an imported call".to_owned(),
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
    /// Paths the bytecode was split into that no input reaches.
    unreachable: Aspect,
    covers_source: Aspect,
    covers_bytecode: Aspect,
    rejections: Aspect,
    result: Aspect,
    durable: BTreeMap<String, Aspect>,
    effects: Aspect,
}

impl<'p, 'a> Sides<'p, 'a> {
    pub(super) fn new(function: &'p TypedFunction, entry: &'a State, run: &'a Run) -> Self {
        Self {
            function,
            entry,
            run,
            source: BTreeMap::new(),
        }
    }

    /// The source under the decisions of a bytecode path. Everything the source does for inputs
    /// that satisfy them is covered, and where they decide its branches it follows one branch, so
    /// both sides compute with the same terms.
    fn source(&mut self, machine: &mut Machine<'p>, forks: &[FormulaId]) -> Modelled<Rc<Source>> {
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
        let names = self
            .entry
            .durable
            .scalars
            .keys()
            .chain(self.entry.durable.maps.keys());
        let mut aspects = Aspects {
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
        };
        let keys = skolem_keys(machine, self.entry)?;
        let run = self.run;
        for check in &run.checks {
            let source = self.source(machine, &check.forks)?;
            conditional_fault(machine, &mut aspects, &source, &check.what);
        }
        for end in &run.ends {
            let source = self.source(machine, &end.forks)?;
            match &end.what {
                End::Return {
                    state,
                    present,
                    value,
                } => self.returned(
                    machine,
                    &mut aspects,
                    &source,
                    (state, present, value),
                    &keys,
                )?,
                End::Reject {
                    path,
                    identity,
                    code,
                    at,
                } => rejected(machine, &mut aspects, &source, (path, identity, code, *at)),
                End::Trap { path, reason, at } => {
                    trapped(machine, &mut aspects, &source, (path, reason, *at));
                }
                End::Unreachable { path, reason, at } => {
                    let falsity = machine.arena.falsity();
                    aspects.unreachable.push(
                        path.clone(),
                        falsity,
                        format!("instruction {at}: {reason}"),
                    );
                }
            }
        }
        let mut out = Vec::new();
        if !run.reductions.is_empty() {
            let mut reductions =
                Aspect::new("each arithmetic branch decision follows from its premise");
            for (&(fact, decision), &at) in &run.reductions {
                reductions.push(vec![fact], decision, format!("branch at instruction {at}"));
            }
            out.push(reductions);
        }
        // Reported only when the bytecode was split on a number.
        if !aspects.unreachable.goals.is_empty() {
            out.push(aspects.unreachable);
        }
        out.extend([
            aspects.covers_source,
            aspects.covers_bytecode,
            aspects.rejections,
            aspects.result,
        ]);
        out.extend(aspects.durable.into_values());
        out.push(aspects.effects);
        // Nothing to prove is proved by the trivial goal, so every aspect has a certificate.
        let truth = machine.arena.truth();
        for aspect in &mut out {
            if aspect.goals.is_empty() {
                aspect.push(Vec::new(), truth, "");
            }
        }
        Ok(out)
    }

    /// A path on which the bytecode returns.
    fn returned(
        &self,
        machine: &mut Machine<'_>,
        aspects: &mut Aspects,
        source: &Source,
        (state, present, value): (&State, &BTreeMap<String, bool>, &Value),
        keys: &BTreeMap<String, Vec<Poly>>,
    ) -> Modelled<()> {
        for check in &source.checks {
            aspects.covers_bytecode.push(
                both(&state.path, &check.prefix),
                check.condition,
                format!("source: {}", describe(check)),
            );
        }
        for (expected, result) in &source.outcomes {
            let facts = both(&expected.path, &state.path);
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

/// A condition without which the bytecode faults.
fn conditional_fault(
    machine: &mut Machine<'_>,
    aspects: &mut Aspects,
    source: &Source,
    check: &Check,
) {
    for (state, _) in &source.outcomes {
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
        for expected in &source.checks {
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
            let mut facts = both(&faulted, &expected.prefix);
            facts.push(machine.arena.not(expected.condition));
            aspects.rejections.push(
                facts,
                goal,
                format!("{}, source: {}", describe(check), describe(expected)),
            );
        }
    } else {
        faults_are_faults(machine, aspects, source, &faulted, &describe(check));
    }
}

/// A path on which the bytecode traps.
fn trapped(
    machine: &mut Machine<'_>,
    aspects: &mut Aspects,
    source: &Source,
    (path, reason, at): (&[FormulaId], &str, usize),
) {
    let note = format!("instruction {at}: {reason}");
    let falsity = machine.arena.falsity();
    for (state, _) in &source.outcomes {
        aspects
            .covers_source
            .push(both(&state.path, path), falsity, note.clone());
    }
    faults_are_faults(machine, aspects, source, path, &note);
}

/// Where the bytecode faults the source does not reject with a nominal error.
fn faults_are_faults(
    machine: &mut Machine<'_>,
    aspects: &mut Aspects,
    source: &Source,
    path: &[FormulaId],
    note: &str,
) {
    let falsity = machine.arena.falsity();
    for check in &source.checks {
        if matches!(
            check.failure,
            Failure::Reject { .. } | Failure::NestedCall { .. }
        ) {
            let mut facts = both(path, &check.prefix);
            facts.push(machine.arena.not(check.condition));
            aspects.rejections.push(
                facts,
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
) {
    let falsity = machine.arena.falsity();
    for (state, _) in &source.outcomes {
        aspects.covers_source.push(
            both(&state.path, path),
            falsity,
            format!("instruction {at}: rejection with `{identity}`"),
        );
    }
    for check in &source.checks {
        let goal = match &check.failure {
            Failure::Reject {
                identity: Some(name),
                code: Some(expected),
            } if name == identity => machine.arena.eq(code, expected),
            _ => falsity,
        };
        let mut facts = both(path, &check.prefix);
        facts.push(machine.arena.not(check.condition));
        aspects.rejections.push(
            facts,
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
        return guarded_premises(machine, assumptions, &facts, goal);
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

/// Prove every implication of one aspect. `name` identifies its exported theorems.
pub(super) fn discharge(
    machine: &mut Machine<'_>,
    function: &TypedFunction,
    aspect: Aspect,
    name: &str,
    options: &VerificationOptions,
) -> ObligationReport {
    let limits = tightest(options.limits);
    let mut out = report::bytecode(machine.program, function, aspect.title);
    out.status = ObligationStatus::Proved;
    let mut proofs = Proofs {
        nodes: 0,
        rendered: String::new(),
        lean: options.emit_lean.then(String::new),
        open: 0,
    };
    let mut seen = BTreeSet::new();
    for goal in aspect.goals {
        // The fewest assumptions first; a counterexample needs all of them.
        let mut attempts = Vec::new();
        if let Some(assumptions) = decisive(machine, &goal.assumptions, goal.goal) {
            attempts.push(assumptions);
        }
        attempts.push(goal.assumptions);
        let last = attempts.len() - 1;
        for (attempt, assumptions) in attempts.into_iter().enumerate() {
            // A proof from a fallback's full path must not be reused as a
            // proof from a smaller set of assumptions on another path.
            let key = (assumptions, goal.goal);
            if seen.contains(&key) {
                break;
            }
            let obligation = Obligation {
                assumptions: key.0,
                goal: goal.goal,
            };
            let verdict = prove(&mut machine.arena, &obligation, limits);
            if let Verdict::Proved(certificate) = &verdict {
                let obligation = replay_obligation(&mut machine.arena, obligation, certificate);
                if seen.contains(&(obligation.assumptions.clone(), obligation.goal)) {
                    break;
                }
                proofs.nodes += certificate.nodes();
                proofs.rendered.push_str(&format!("{certificate:?}\n"));
                if let Some(lean) = &mut proofs.lean {
                    let theorem = format!("{name}_{}", seen.len() + 1);
                    let text = kotodama_verify::lean::export(
                        &machine.arena,
                        &theorem,
                        &obligation,
                        certificate,
                    );
                    lean.push_str(&text);
                    lean.push('\n');
                }
                seen.insert((obligation.assumptions, obligation.goal));
                break;
            }
            if attempt == last {
                open(machine, &mut out, &mut proofs, verdict, &goal.note);
            }
        }
        if out.status == ObligationStatus::Refuted || proofs.open == MAX_OPEN {
            break;
        }
    }
    if out.status == ObligationStatus::Proved {
        out.certificate = Some(CertificateSummary {
            nodes: proofs.nodes,
            digest: hex::encode(iroha_crypto::Hash::new(proofs.rendered.as_bytes()).as_ref()),
        });
        out.lean = proofs.lean;
    }
    out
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
        session::{CompileRequest, CompilerSession},
    };
    use kotodama_verify::rational::Rational;

    #[test]
    fn a_difference_that_rests_on_an_unknown_function_is_not_confirmed() {
        let session = CompilerSession::new(CompilerOptions::default());
        let request = CompileRequest {
            source: "seiyaku Empty { view fn one() authorize(anyone) -> int { 1 } }",
            source_name: None,
        };
        let parsed = session.parse_compilation_unit(request).expect("parses");
        let resolved = session.resolve_compilation_unit(parsed).expect("resolves");
        let program = session
            .type_effect_compilation_unit(resolved)
            .expect("checks");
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
