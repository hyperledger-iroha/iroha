//! Bound the live source replays and pending comparison goals for large segmented runs.
//! Keep the original path order, even when two nonadjacent paths share a replay.
//! The arena, checked implications and output certificates belong to the entire run.

use std::collections::VecDeque;

use super::{
    Aspects, BTreeSet, Discharge, Machine, Modelled, ObligationReport, Sides, VerificationOptions,
    contribute, discharge, paths, segmented, skolem_keys,
};

const EAGER_PREFIXES: usize = 128;
const LIVE_REPLAYS: usize = 4;
const BATCH: usize = 8;

impl<'p> Sides<'p, '_> {
    fn large(&self, machine: &Machine<'_>) -> bool {
        if !segmented(machine) {
            return false;
        }
        // A single guarded queue can have many possible failing transfers
        // on one replay. Bound the live goals as well as the replay count.
        if machine.join_effects {
            return true;
        }
        // Count only distinct replay keys and stop as soon as the bound is crossed.
        let mut prefixes = BTreeSet::new();
        paths(self.run).any(|(forks, _)| {
            prefixes.insert(self.prefix(forks)) && prefixes.len() > EAGER_PREFIXES
        })
    }

    /// Produce a complete comparison or return the source modelling error.
    /// No partial reports escape a failed replay.
    pub(in super::super) fn reports(
        &mut self,
        machine: &mut Machine<'p>,
        options: &VerificationOptions,
    ) -> Modelled<Vec<ObligationReport>> {
        let name = format!(
            "{}_{}_bytecode",
            machine.program.unit.name, self.function.name
        );
        self.named_reports(machine, options, &name)
    }

    pub(in super::super) fn named_reports(
        &mut self,
        machine: &mut Machine<'p>,
        options: &VerificationOptions,
        name: &str,
    ) -> Modelled<Vec<ObligationReport>> {
        if self.large(machine) {
            return self.stream(machine, name, options);
        }
        Ok(self
            .aspects(machine)?
            .into_iter()
            .enumerate()
            .map(|(i, aspect)| {
                discharge(
                    machine,
                    self.function,
                    aspect,
                    &format!("{name}_{i}"),
                    options,
                )
            })
            .collect())
    }

    fn stream(
        &mut self,
        machine: &mut Machine<'p>,
        name: &str,
        options: &VerificationOptions,
    ) -> Modelled<Vec<ObligationReport>> {
        let mut aspects = Aspects::new(self.entry, self.run);
        let keys = skolem_keys(machine, self.entry)?;
        let mut reports = aspects
            .ordered()
            .enumerate()
            .map(|(i, aspect)| {
                Discharge::new(
                    machine,
                    self.function,
                    std::mem::take(&mut aspect.title),
                    format!("{name}_{i}"),
                    options,
                )
            })
            .collect::<Vec<_>>();
        let mut flush = |machine: &mut Machine<'p>, aspects: &mut Aspects| {
            for (proof, aspect) in reports.iter_mut().zip(aspects.ordered()) {
                contribute(machine, proof, std::mem::take(&mut aspect.goals));
            }
        };
        for (&(fact, decision), &at) in &self.run.reductions {
            if let Some(reductions) = &mut aspects.reductions {
                reductions.push(vec![fact], decision, format!("branch at instruction {at}"));
                if reductions.goals.len() == BATCH {
                    flush(machine, &mut aspects);
                }
            }
        }
        // Only the source cache is evicted. Index and replay keys use the
        // same truncated prefix, but every comparison sees its full path.
        // Keep nearby replays hot across successive batches of goals.
        self.source.clear();
        let mut recent = VecDeque::new();
        for (i, (forks, item)) in paths(self.run).enumerate() {
            let prefix = self.prefix(forks);
            if let Some(hit) = recent.iter().position(|key| *key == prefix) {
                recent.remove(hit);
            } else if recent.len() == LIVE_REPLAYS
                && let Some(old) = recent.pop_front()
            {
                self.source.remove(old);
            }
            recent.push_back(prefix);
            self.collect(machine, &mut aspects, &keys, (forks, item))?;
            if (i + 1) % BATCH == 0 {
                flush(machine, &mut aspects);
            }
        }
        self.source.clear();
        flush(machine, &mut aspects);
        Ok(reports
            .into_iter()
            .map(|proof| proof.finish(machine))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        Check, End, Failure, Goal, MAX_OPEN, ObligationStatus, Poly, Run, SCALAR_SORT, Value,
        clauses,
    };
    use super::*;
    use crate::{
        compiler::CompilerOptions,
        semantic::{TypedItem, TypedProgram},
        session::{CompileRequest, CompilerSession},
        verify::bytecode::executor::Reached,
    };

    fn constant() -> TypedProgram {
        let session = CompilerSession::new(CompilerOptions::default());
        let parsed = session
            .parse_compilation_unit(CompileRequest {
                source: "seiyaku Sample { view fn one() authorize(anyone) -> int { 1 } }",
                source_name: None,
            })
            .expect("parses");
        let resolved = session.resolve_compilation_unit(parsed).expect("resolves");
        session
            .type_effect_compilation_unit(resolved)
            .expect("checks")
    }

    #[test]
    fn grouped_exclusions_use_only_the_original_assumptions() {
        use super::super::{LIMITS, Obligation, Verdict, decisive, prove};
        let program = constant();
        let mut machine = Machine::new(&program, BTreeSet::new());
        let a = machine.arena.bool_var("a");
        let b = machine.arena.bool_var("b");
        let ok = machine.arena.bool_var("ok");
        let noise = machine.arena.bool_var("unrelated");
        let either = machine.arena.or(vec![a, b]);
        let excluded = machine.arena.not(either);
        let clause = machine.arena.or(vec![a, b, ok]);
        let failed = machine.arena.not(ok);
        let no = machine.arena.falsity();
        for (goal, expected) in [
            (ok, vec![excluded, clause]),
            (no, vec![excluded, clause, failed]),
        ] {
            let mut path = expected.clone();
            path.insert(0, noise);
            let assumptions = decisive(&mut machine, &path, goal).expect("sufficient premises");
            assert_eq!(assumptions, expected);
            let claim = Obligation { assumptions, goal };
            assert!(matches!(
                prove(&mut machine.arena, &claim, LIMITS),
                Verdict::Proved(_)
            ));
            assert!(decisive(&mut machine, &path[2..], goal).is_none());
        }
    }

    #[test]
    fn streaming_preserves_layout_proofs_and_late_failures() {
        let program = constant();
        let TypedItem::Function(function) = &program.items[0];
        let mut machine = Machine::new(&program, BTreeSet::new());
        machine.execute_exactly();
        let entry = machine.exact_entry(function).expect("source");
        let options = VerificationOptions {
            emit_lean: true,
            ..VerificationOptions::default()
        };
        let mut run = Run {
            reductions: Default::default(),
            checks: Vec::new(),
            ends: Vec::new(),
        };
        let first = machine.arena.bool_var("first");
        let no = machine.arena.falsity();
        for i in 0..=EAGER_PREFIXES {
            let fork = if i == 0 {
                first
            } else {
                machine.arena.bool_var(&format!("p{i}"))
            };
            let test = machine.arena.bool_var(&format!("q{i}"));
            run.reductions.insert((fork, fork), i);
            run.checks.push(Reached {
                forks: vec![fork, test],
                what: Check {
                    prefix: vec![fork, test],
                    condition: test,
                    failure: Failure::Fault(format!("fault {i}")),
                    site: None,
                },
            });
        }
        // Without any return the source replay has depth zero. A return
        // after all checks sets the global depth to one.
        machine.join_breaks = true;
        assert!(!Sides::new(function, &entry, &run).large(&machine));
        run.ends.push(Reached {
            forks: vec![first],
            what: End::Unreachable {
                path: vec![no],
                reason: "split".into(),
                at: 123,
            },
        });
        let mut state = entry.clone();
        state.path.push(first);
        run.ends.push(Reached {
            forks: vec![first],
            what: End::Return {
                state: Box::new(state),
                present: Default::default(),
                value: Value::Scalar(Poly::int(1)),
            },
        });
        machine.join_breaks = false;
        let mut sides = Sides::new(function, &entry, &run);
        assert!(!sides.large(&machine));
        machine.join_breaks = true;
        assert!(sides.large(&machine));
        let reports = sides.reports(&mut machine, &options).expect("comparison");
        assert!(sides.source.is_empty());
        let eager = sides.aspects(&mut machine).expect("all aspects");
        assert_eq!(eager.len(), reports.len());
        assert_eq!(reports.len(), 7);
        for (i, (aspect, got)) in eager.into_iter().zip(&reports).enumerate() {
            let name = format!("Sample_one_bytecode_{i}");
            let expected = discharge(&mut machine, function, aspect, &name, &options);
            assert_eq!(got.status, ObligationStatus::Proved, "{got:?}");
            assert_eq!(got.title, expected.title);
            assert_eq!(got.certificate, expected.certificate);
            assert!(got.lean.is_some());
            assert_eq!(got.lean, expected.lean);
        }
        // Both corruptions are in the last batch. Failure of the last
        // check must not hide a separately refuted unreachable path.
        run.checks.last_mut().expect("last check").what.condition = no;
        if let End::Unreachable { path, .. } = &mut run.ends[0].what {
            path.clear();
        }
        let bad = Sides::new(function, &entry, &run)
            .reports(&mut machine, &options)
            .expect("comparison");
        assert_eq!(bad[1].status, ObligationStatus::Refuted);
        assert_eq!(bad[2].status, ObligationStatus::Refuted);
        assert_eq!(bad[2].detail, Some(format!("fault {EAGER_PREFIXES}")));
        assert!(bad[1].certificate.is_none() && bad[2].lean.is_none());
    }

    #[test]
    fn row_scan_reuse_requires_the_same_goal_and_every_supporting_fact() {
        let program = constant();
        let TypedItem::Function(function) = &program.items[0];
        let mut machine = Machine::new(&program, BTreeSet::new());
        machine.track_rows = true;
        machine.private_lists = true;
        let mut proof = Discharge::new(
            &machine,
            function,
            "test".into(),
            "Test".into(),
            &VerificationOptions {
                emit_lean: true,
                ..VerificationOptions::default()
            },
        );
        let p = machine.arena.bool_var("p");
        let q = machine.arena.bool_var("q");
        let unused = machine.arena.bool_var("unused");
        let other = machine.arena.bool_var("other");
        // Complementary guards on two clauses are already handled by
        // decisive(). Use a genuinely disjunctive third premise.
        let r = machine.arena.bool_var("r");
        let choice = machine.arena.or(vec![p, r]);
        let np = machine.arena.not(p);
        let nr = machine.arena.not(r);
        let left = machine.arena.or(vec![nr, q]);
        let right = machine.arena.or(vec![np, q]);
        let row = |noise, a, b| {
            let mut assumptions = vec![noise; 64];
            assumptions.extend([choice, a, b]);
            Goal {
                assumptions,
                goal: q,
                full: None,
                note: "row".into(),
            }
        };
        contribute(&mut machine, &mut proof, vec![row(unused, left, right)]);
        assert_eq!(proof.out.status, ObligationStatus::Proved);
        assert!(proof.supports.covers(&[right, choice, left, left], q));
        assert!(!proof.supports.covers(&[choice, right, left], p));
        assert!(!proof.supports.covers(&[choice, left, left], q));
        assert!(!proof.supports.covers(&[right, left], q));
        let lean = proof.proofs.lean.clone();
        let limits = proof.limits;
        // With fresh search disabled only a retained proof can close this query.
        proof.limits.steps = 0;
        contribute(&mut machine, &mut proof, vec![row(other, right, left)]);
        assert_eq!(proof.out.status, ObligationStatus::Proved);
        assert_eq!(proof.proofs.lean, lean);
        assert_eq!(proof.seen.len(), 1);
        proof.limits = limits;
        contribute(&mut machine, &mut proof, vec![row(other, left, left)]);
        let report = proof.finish(&mut machine);
        assert_eq!(report.status, ObligationStatus::Refuted);
        assert!(report.lean.is_none() && report.certificate.is_none());
    }

    #[test]
    fn row_scan_index_keeps_the_entire_support_or_nothing() {
        use super::super::{Obligation, Supports};
        let program = constant();
        let mut machine = Machine::new(&program, BTreeSet::new());
        let mut index = Supports::default();
        let facts: Vec<_> = (0..513)
            .map(|i| machine.arena.bool_var(&format!("p{i}")))
            .collect();
        let goal = machine.arena.and(facts.clone());
        index.remember(&Obligation {
            assumptions: facts.clone(),
            goal,
        });
        assert!(!index.covers(&facts, goal));
        let all = machine.arena.and(facts[..512].to_vec());
        index.remember(&Obligation {
            assumptions: facts[..512].to_vec(),
            goal: all,
        });
        assert!(index.covers(&facts, all));
        assert!(!index.covers(&facts[1..], all));
        assert!(!index.covers(&facts[..511], all));
        for &atom in &facts[..16] {
            index.remember(&Obligation {
                assumptions: vec![atom],
                goal: atom,
            });
        }
        assert!(!index.covers(&facts, all));
        assert!(index.covers(&facts, facts[0]));
    }

    #[test]
    fn a_fallback_is_never_reused_for_the_shorter_candidate() {
        let program = constant();
        let TypedItem::Function(function) = &program.items[0];
        let mut machine = Machine::new(&program, BTreeSet::new());
        let mut proof = Discharge::new(
            &machine,
            function,
            "test".into(),
            "Test".into(),
            &VerificationOptions::default(),
        );
        let p = machine.arena.bool_var("p");
        let failed = machine.arena.not(p);
        let goal = machine.arena.falsity();
        let check = Check {
            prefix: vec![],
            condition: p,
            failure: Failure::Fault("test".into()),
            site: None,
        };
        let full = {
            let index = clauses::Index::new(&machine.arena, &[check]);
            index
                .against(&machine.arena, &[p], &mut clauses::Postings::default())
                .candidate(&mut machine.arena, 0, failed)
                .expect("direct conflict")
                .1
        };
        let candidate = |full| Goal {
            assumptions: vec![p],
            goal,
            full,
            note: "missing premise".into(),
        };
        contribute(&mut machine, &mut proof, vec![candidate(Some(full))]);
        assert_eq!(proof.out.status, ObligationStatus::Proved);
        assert_eq!(proof.seen.len(), 1);
        contribute(&mut machine, &mut proof, vec![candidate(None)]);
        assert_eq!(proof.finish(&mut machine).status, ObligationStatus::Refuted);
    }

    #[test]
    fn the_open_limit_is_per_aspect_across_batches() {
        let program = constant();
        let TypedItem::Function(function) = &program.items[0];
        let mut machine = Machine::new(&program, BTreeSet::new());
        let mut proof = Discharge::new(
            &machine,
            function,
            "test".into(),
            "Test".into(),
            &VerificationOptions::default(),
        );
        let x = Poly::term(machine.arena.var("x", SCALAR_SORT));
        let function = machine.arena.function("quotient", SCALAR_SORT);
        let value = machine.arena.app(function, vec![x]);
        let unknown = machine.arena.eq(&value, &Poly::int(3));
        for i in 0..=MAX_OPEN {
            let goal = if i == MAX_OPEN {
                machine.arena.falsity()
            } else {
                unknown
            };
            contribute(
                &mut machine,
                &mut proof,
                vec![Goal {
                    full: None,
                    assumptions: vec![],
                    goal,
                    note: format!("job {i}"),
                }],
            );
        }
        assert_eq!(proof.proofs.open, MAX_OPEN);
        let report = proof.finish(&mut machine);
        assert_eq!(report.status, ObligationStatus::Unknown);
        assert!(report.detail.expect("diagnosis").starts_with("job 0:"));
        assert!(report.certificate.is_none());
    }
}
