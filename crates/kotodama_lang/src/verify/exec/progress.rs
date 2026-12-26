//! Ranking obligations over one fixed active seiyaku. The trace argument is in
//! `formal/lean/Kotodama/Liveness.lean`. Scheduling and settlement are assumptions.

use super::{
    BinaryOp, ExprKind, Failure, FormulaId, FunctionKind, MAX_RETRY_CHECKS, Machine, Modelled,
    ObligationKind, Pending, Poly, SpecContext, State, TypedFunction, Unsupported, Value,
};
use crate::semantic::{Type, TypedInvariant};

impl<'p> Machine<'p> {
    /// The frontend represents a rank R with the ordinary invariant R >= 0. Evaluate the
    /// very same expression, with its own admitted read facts, on each side of a step.
    fn rank(
        &mut self,
        rule: &TypedInvariant,
        state: &State,
        facts: &mut Vec<FormulaId>,
    ) -> Modelled<Poly> {
        let ExprKind::Binary {
            op: BinaryOp::Ge,
            left,
            right,
        } = rule.clause.condition.kind()
        else {
            return Err(Unsupported::new("missing progress rank bound"));
        };
        if rule.transition
            || left.ty != Type::Int
            || !matches!(right.kind(), ExprKind::IntLiteral(n) if n.is_zero())
        {
            return Err(Unsupported::new("invalid progress rank bound"));
        }
        let mut context = SpecContext::new(state, state, None);
        let value = self.spec(left, &mut context)?;
        facts.extend(context.into_facts());
        Ok(value.scalar()?.clone())
    }

    /// No transaction can reset the rank. A designated call at positive rank must
    /// strictly decrease it and may not return an outer error. A refused transaction
    /// contributes a stutter to the trace, never a successful driver invocation.
    pub(super) fn progress_step(
        &mut self,
        rule: &TypedInvariant,
        function: &TypedFunction,
        origin: &State,
        state: &State,
        success: bool,
    ) -> Modelled<()> {
        let mut assumptions = state.path.clone();
        let before = self.rank(rule, origin, &mut assumptions)?;
        let after = self.rank(rule, state, &mut assumptions)?;
        let nonincrease = self.arena.le(&after, &before);
        let (goal, claim) = if rule.progress_driver.as_deref() == Some(function.name.as_str()) {
            let done = self.arena.eq_zero(&before);
            if success {
                let decrease = self.arena.lt(&after, &before);
                let progress = self.arena.or(vec![done, decrease]);
                (
                    self.arena.and(vec![nonincrease, progress]),
                    "decreases when positive and stays zero",
                )
            } else {
                (done, "can roll back only at zero")
            }
        } else {
            (nonincrease, "does not increase")
        };
        self.pending.push(Pending {
            kind: ObligationKind::Progress,
            title: format!("{}: {} {claim}", rule.name, rule.clause.text),
            source: rule.clause.source,
            assumptions,
            goal,
            conclusive: true,
            iteration: None,
        });
        Ok(())
    }

    /// Unroll loops and unfold local calls. The ordinary summary-based safety check
    /// of the same driver is required too. A partial or abstract run cannot justify
    /// termination. In particular, never assume `requires`, a successful settlement,
    /// a callee postcondition or even the existence of a normal return.
    pub(in crate::verify) fn verify_progress_driver(
        &mut self,
        rule: &'p TypedInvariant,
        driver: &str,
    ) -> Modelled<()> {
        let function = self
            .function(driver)
            .filter(|f| {
                f.modifiers.kind == FunctionKind::Kotoage
                    && !f.modifiers.is_test
                    && f.spec.verified
                    && f.param_types.is_empty()
            })
            .ok_or_else(|| {
                Unsupported::new("a progress driver must be a verified parameterless kotoage")
            })?;
        let mut state = self.entry_state(function)?;
        let program = self.program;
        for invariant in program.invariants.iter().filter(|i| !i.transition) {
            let fact = self.clause(&invariant.clause, &state, None)?;
            state.path.push(fact);
        }
        let mut assumptions = state.path.clone();
        let rank = self.rank(rule, &state, &mut assumptions)?;
        assumptions.push(self.arena.lt(&Poly::zero(), &rank));
        state.path.clone_from(&assumptions);
        self.execute_exactly();
        let outcomes = self.run_exactly(function, state)?;
        if self.checks.len() > MAX_RETRY_CHECKS {
            return Err(Unsupported::new(
                "too many executable checks in the progress driver",
            ));
        }
        // Each failure condition has its own path prefix. A success on another
        // branch cannot be used to discharge this guard.
        let mut goals = Vec::new();
        for check in core::mem::take(&mut self.checks) {
            if matches!(check.failure, Failure::NestedCall { .. }) {
                return Err(Unsupported::new(
                    "a progress driver depends on a nested contract call",
                ));
            }
            let prefix = self.arena.and(check.prefix);
            goals.push(self.arena.implies(prefix, check.condition));
        }
        let mut returns = Vec::new();
        for (state, value) in outcomes {
            // Recheck descent on the actual unfolded return, independently of
            // the ordinary call summaries and loop invariant proofs.
            let mut facts = state.path.clone();
            let after = self.rank(rule, &state, &mut facts)?;
            let nonnegative = self.arena.le(&Poly::zero(), &after);
            let smaller = self.arena.lt(&after, &rank);
            self.pending.push(Pending {
                kind: ObligationKind::Progress,
                title: format!(
                    "unfolded {driver} decreases {} without going negative",
                    rule.clause.text
                ),
                source: rule.clause.source,
                assumptions: facts,
                goal: self.arena.and(vec![nonnegative, smaller]),
                conclusive: true,
                iteration: None,
            });
            let path = self.arena.and(state.path);
            // A normal source return with an impossible settlement is not progress.
            // Derive the known necessary commit conditions rather than using them
            // as premises. Host conditions outside this model still need evidence.
            let necessary = self.arena.and(state.commit);
            goals.push(self.arena.implies(path, necessary));
            if let Value::Result { ok, .. } = value {
                goals.push(self.arena.implies(path, ok));
                returns.push(self.arena.and(vec![path, ok]));
            } else {
                returns.push(path);
            }
        }
        goals.push(self.arena.or(returns));
        self.pending.push(Pending {
            kind: ObligationKind::DriverReturn,
            title: format!(
                "{driver} returns successfully and satisfies modeled commit conditions whenever {} > 0",
                rule.clause.text
            ),
            source: rule.clause.source,
            assumptions,
            goal: self.arena.and(goals),
            conclusive: true,
            iteration: None,
        });
        Ok(())
    }
}
