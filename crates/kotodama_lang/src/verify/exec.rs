//! Symbolic execution of typed functions.
//!
//! Execution is exact for the modelled fragment: every reachable outcome of a function is covered
//! by some symbolic outcome. Branches are joined with conditional values when their shapes agree
//! and kept apart otherwise. Anything outside the fragment is an error, never a skipped effect.

use super::{
    builtins,
    spec::SpecContext,
    state::{Durable, Fresh, Ledger, State, fresh_value},
    value::{
        Leaf, Modelled, Unsupported, Value, code_fact, leaf_range, placeholder, units_per_one,
    },
};
use crate::{
    ast::{BinaryOp, FunctionKind, PatternBinding, UnaryOp},
    semantic::{
        CallTarget, CompilerIntrinsic, ExprKind, Type, TypedBlock, TypedClause, TypedExpr,
        TypedFunction, TypedItem, TypedProgram, TypedStatement, TypedSumPattern,
        resolve_struct_type, type_name, typed_state_handle_name,
    },
    source::SourceRange,
};
use kotodama_surface::builtins::Builtin;
use kotodama_verify::{
    kernel::{Decisions, evaluate, is_atom},
    rational::Rational,
    term::{Arena, FormulaId, FormulaNode, Poly, TermNode},
};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    ops::Range,
};

mod callees;
mod lists;
mod pages;
mod private;
mod progress;

/// Largest number of simultaneous symbolic outcomes of one function.
const MAX_OUTCOMES: usize = 256;
/// Bound the additional work when the ordinary exact entry run overflowed.
const MAX_RETRY_CHECKS: usize = 4096;
/// Deepest unfolding of private functions.
const MAX_CALL_DEPTH: usize = 64;
/// Iterations a loop without an invariant is unrolled at most.
pub(super) const MAX_UNROLLED: usize = 64;
/// Iterations a loop is unrolled at most when its exact outcome is wanted.
const MAX_UNROLLED_EXACTLY: usize = 4096;

/// Kind of a proof obligation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ObligationKind {
    /// A postcondition.
    Ensures,
    /// A seiyaku invariant.
    Invariant,
    /// A two-state property of every ordinary state-changing entry.
    Transition,
    /// A ranking function is nonincreasing, with strict descent on designated calls.
    Progress,
    /// Every positive-rank state allows the driver to return successfully.
    DriverReturn,
    /// A private callee's `requires`.
    Precondition,
    /// A loop invariant before the loop.
    LoopEntry,
    /// A loop invariant after an iteration.
    LoopStep,
    /// A `prove` statement.
    Prove,
    /// A checked operation stays in its domain.
    Arithmetic,
    /// A divisor is nonzero and the quotient exact.
    Division,
    /// A list operation is in range.
    Bounds,
    /// A durable scalar has been initialized.
    Presence,
    /// The emitted bytecode implements the typed source.
    Bytecode,
}

impl ObligationKind {
    /// Stable spelling used in reports.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Ensures => "ensures",
            Self::Invariant => "invariant",
            Self::Transition => "transition",
            Self::Progress => "progress",
            Self::DriverReturn => "driver-return",
            Self::Precondition => "precondition",
            Self::LoopEntry => "loop-entry",
            Self::LoopStep => "loop-step",
            Self::Prove => "prove",
            Self::Arithmetic => "arithmetic",
            Self::Division => "division",
            Self::Bounds => "bounds",
            Self::Presence => "presence",
            Self::Bytecode => "bytecode",
        }
    }

    /// Phrase used in diagnostics.
    #[must_use]
    pub const fn describe(self) -> &'static str {
        match self {
            Self::Ensures => "a postcondition",
            Self::Invariant => "a seiyaku invariant",
            Self::Transition => "a transition property",
            Self::Progress => "progress toward rank zero",
            Self::DriverReturn => "a successful driver return whenever work remains",
            Self::Precondition => "a precondition",
            Self::LoopEntry => "a loop invariant at loop entry",
            Self::LoopStep => "a loop invariant after an iteration",
            Self::Prove => "a `prove` statement",
            Self::Arithmetic => "arithmetic safety",
            Self::Division => "division safety",
            Self::Bounds => "bounds safety",
            Self::Presence => "presence of durable state",
            Self::Bytecode => "bytecode correspondence",
        }
    }
}

/// An obligation waiting for the prover.
#[derive(Clone, Debug)]
pub(super) struct Pending {
    pub(super) kind: ObligationKind,
    pub(super) title: String,
    pub(super) source: Option<SourceRange>,
    pub(super) assumptions: Vec<FormulaId>,
    pub(super) goal: FormulaId,
    /// Whether a counterexample of the formula is one of the program.
    pub(super) conclusive: bool,
    /// Names of the arbitrary state a loop step starts from.
    pub(super) iteration: Option<Range<u64>>,
}

/// What happens when a condition of the program does not hold.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Failure {
    /// The program rejects with this variant of a nominal error.
    Reject {
        /// Nominal identity, if the error has one.
        identity: Option<String>,
        /// Variant code, when it is known.
        code: Option<Poly>,
    },
    /// The operation faults.
    Fault(String),
    /// Require the same invocation on failure, even if neither path returns.
    /// Some identifies an import. None is the separately verified private
    /// callable (at most one per comparison) and cannot match an import.
    NestedCall {
        binding: Option<Vec<u8>>,
        inputs: Vec<Poly>,
    },
}

/// A condition without which an exact execution does not continue.
#[derive(Clone, Debug)]
pub(super) struct Check {
    /// Path facts when execution reaches the condition.
    pub(super) prefix: Vec<FormulaId>,
    /// The condition.
    pub(super) condition: FormulaId,
    /// What happens otherwise.
    pub(super) failure: Failure,
    /// Where it stands, for diagnostics.
    pub(super) site: Option<String>,
}

/// How a function's own body relates to verification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Level {
    /// Contract clauses only.
    Contracts,
    /// Contract clauses and implicit-fault freedom.
    NoFaults,
}

struct Flow {
    normal: Vec<State>,
    breaks: Vec<State>,
    continues: Vec<State>,
}

impl Flow {
    const fn normal(states: Vec<State>) -> Self {
        Self {
            normal: states,
            breaks: Vec::new(),
            continues: Vec::new(),
        }
    }
}

/// Symbolic executor for one verified function.
pub(super) struct Machine<'p> {
    pub(super) program: &'p TypedProgram,
    functions: HashMap<&'p str, &'p TypedFunction>,
    private: Option<private::Invocation<'p>>,
    effectful: BTreeSet<String>,
    /// Effectful private summaries known to leave the effect ledger intact.
    pub(super) storage_only: BTreeSet<String>,
    pub(super) arena: Arena,
    pub(super) fresh: Fresh,
    pub(super) pending: Vec<Pending>,
    /// Return paths before assuming any postcondition, separated by the outer Result.
    pub(super) success_paths: Vec<FormulaId>,
    pub(super) rollback_paths: Vec<FormulaId>,
    /// Type facts for fresh durable state after calls with abstract effects.
    pub(super) post_state_facts: BTreeSet<FormulaId>,
    level: Level,
    /// Durable scalars may be absent: the code that declares them has not run yet.
    migrating: bool,
    /// Returns of the function being executed, innermost last.
    returns: Vec<Vec<(State, Value)>>,
    /// Return types of those functions.
    return_types: Vec<Type>,
    /// Entry state of the function being verified.
    entry: Option<State>,
    /// What ledger reads return during execution: the snapshot the invocation started from.
    pub(super) observed: Ledger,
    call_depth: usize,
    /// Execute what the program does instead of what its specification says about it: calls are
    /// unfolded, loops unrolled, and anything with more than one possible result is refused.
    exact: bool,
    /// In the last bytecode enumeration pass, also combine complementary
    /// private exits with different arithmetic facts or state updates.
    pub(super) join_exits: bool,
    /// The initial exact execution itself needed private return joins.
    pub(super) source_retry: bool,
    /// One fresh attempt can join different queues after the source
    /// check budget was exhausted by private returns with distinct effects.
    pub(super) join_effects: bool,
    split_ledger: bool,
    /// Exact execution reached another call after a mutating child.
    pub(super) repeated_calls: bool,
    /// Permit private list joins during exact retries.
    pub(super) private_lists: bool,
    /// Mutating callers may need individual numeric fields after a join.
    /// Views retain only shape and must reject every payload observation.
    pub(super) track_rows: bool,
    /// Even with private returns joined, independent early exits from
    /// bounded loops can overflow the outcome budget.
    pub(super) join_breaks: bool,
    /// Keep decisions on state-changing value returns explicit while the
    /// bytecode runner records deductions made at arithmetic branches.
    pub(super) guarded_returns: bool,
    /// The final pass after store joins can meet at the option tag of a
    /// conditional deletion. Keep its source replay policy for comparison.
    pub(super) join_deletes: bool,
    /// Conditions met by exact execution, in order.
    pub(super) checks: Vec<Check>,
    /// Handle of the next list this machine allocates.
    next_list: u32,
    /// Functions that may change a list.
    list_mutators: BTreeSet<String>,
    /// Functions that may `pop` from a list.
    list_poppers: BTreeSet<String>,
    /// Proved specifications of the seiyaku this one calls.
    pub(super) callees: Vec<super::CalleeSpecification>,
    /// Check public methods at arbitrary points in a queued transaction.
    pub(super) queued_ledger: bool,
    /// A positive universal assumption includes facts scoped to its binder.
    pub(super) has_quantified_reads: bool,
    /// Retry a summary chain with admitted reads at the intermediate state.
    pub(super) project_reads: bool,
}

pub(super) type Outcomes = Vec<(State, Value)>;

impl<'p> Machine<'p> {
    pub(super) fn new(program: &'p TypedProgram, effectful: BTreeSet<String>) -> Self {
        let functions = program
            .items
            .iter()
            .map(|TypedItem::Function(function)| (function.name.as_str(), function))
            .collect();
        let mut arena = Arena::new();
        let mut fresh = Fresh::default();
        let observed = Ledger::arbitrary(&mut arena, &mut fresh);
        Self {
            program,
            functions,
            private: None,
            effectful,
            storage_only: BTreeSet::new(),
            arena,
            fresh,
            pending: Vec::new(),
            success_paths: Vec::new(),
            rollback_paths: Vec::new(),
            post_state_facts: BTreeSet::new(),
            level: Level::Contracts,
            migrating: false,
            returns: Vec::new(),
            return_types: Vec::new(),
            entry: None,
            observed,
            call_depth: 0,
            exact: false,
            join_exits: false,
            source_retry: false,
            join_effects: false,
            split_ledger: false,
            repeated_calls: false,
            private_lists: false,
            track_rows: false,
            join_breaks: false,
            guarded_returns: false,
            join_deletes: false,
            checks: Vec::new(),
            next_list: 0,
            list_mutators: lists::functions_calling(program, &lists::mutates_receiver),
            list_poppers: lists::functions_calling(program, &|intrinsic| {
                intrinsic == CompilerIntrinsic::ListPop
            }),
            callees: Vec::new(),
            queued_ledger: false,
            has_quantified_reads: false,
            project_reads: false,
        }
    }

    /// Switch to exact execution.
    pub(super) const fn execute_exactly(&mut self) {
        self.exact = true;
    }

    /// Whether execution is exact.
    pub(super) const fn is_exact(&self) -> bool {
        self.exact
    }

    /// A condition without which the program does not continue past this point.
    pub(super) fn condition(&mut self, state: &mut State, condition: FormulaId, failure: Failure) {
        if self.exact {
            if condition == self.arena.truth() {
                return;
            }
            self.checks.push(Check {
                prefix: state.path.clone(),
                condition,
                failure,
                site: None,
            });
        }
        state.path.push(condition);
    }

    pub(super) fn function(&self, name: &str) -> Option<&'p TypedFunction> {
        self.functions.get(name).copied()
    }

    /// Report an operation that may fault for reasons the logic does not express.
    pub(super) fn may_fault(&mut self, state: &State, kind: ObligationKind, title: &str) {
        let impossible = self.arena.falsity();
        self.may_fault_unless(state, kind, title, impossible);
    }

    /// A sufficient condition for host acceptance. Failing to establish it
    /// leaves the obligation open because the host inputs are abstract.
    pub(super) fn may_fault_unless(
        &mut self,
        state: &State,
        kind: ObligationKind,
        title: &str,
        condition: FormulaId,
    ) {
        if self.level == Level::NoFaults {
            self.pending.push(Pending {
                kind,
                title: title.to_owned(),
                source: None,
                assumptions: state.path.clone(),
                goal: condition,
                conclusive: false,
                iteration: None,
            });
        }
    }

    // ----- entry points ---------------------------------------------------------------------

    /// Generate every obligation of one function.
    pub(super) fn verify(&mut self, function: &'p TypedFunction) -> Modelled<()> {
        self.level = if function.spec.verified {
            Level::NoFaults
        } else {
            Level::Contracts
        };
        let kind = function.modifiers.kind;
        self.migrating = kind == FunctionKind::Kaizen;
        let mut state = self.entry_state(function)?;
        let public = kind != FunctionKind::Private;
        self.return_types = vec![function.ret_ty.clone().unwrap_or(Type::Unit)];
        if matches!(kind, FunctionKind::Kotoage | FunctionKind::View) {
            let program = self.program;
            for invariant in program.invariants.iter().filter(|i| !i.transition) {
                let fact = self.clause(&invariant.clause, &state, None)?;
                state.path.push(fact);
            }
        }
        if !public {
            for clause in &function.spec.requires {
                let fact = self.clause(clause, &state, None)?;
                state.path.push(fact);
            }
        }
        // Public `requires` are the first `entry_checks` statements of the body: run them first,
        // so the entry state of `old` is the state after the checks.
        let entry_checks = function.spec.entry_checks;
        let origin = state.clone();
        let mut prefix = vec![state];
        self.returns.push(Vec::new());
        for (index, statement) in function
            .body
            .statements
            .iter()
            .enumerate()
            .take(entry_checks)
        {
            let source = function.body.statement_source(index);
            let mut next = Vec::new();
            for state in prefix {
                next.extend(self.statement(state, statement, source)?.normal);
            }
            prefix = next;
        }
        // The frontend excludes early returns in both arguments. Still check any
        // such exit if an independently constructed typed program contains one.
        for (state, value) in self.returns.pop().unwrap_or_default() {
            self.entry = Some(origin.clone());
            self.exit(function, &origin, state, value)?;
        }
        for state in prefix {
            self.entry = Some(state.clone());
            self.returns.push(Vec::new());
            let rest = self.block_from(state, &function.body, entry_checks)?;
            for (state, value) in rest {
                self.note_return(state, value);
            }
            let exits = self.returns.pop().unwrap_or_default();
            for (state, value) in exits {
                self.exit(function, &origin, state, value)?;
            }
        }
        self.entry = None;
        Ok(())
    }

    /// Arbitrary admitted arguments and typed durable state.
    pub(super) fn entry_state(&mut self, function: &TypedFunction) -> Modelled<State> {
        let mut facts = Vec::new();
        let durable = if function.modifiers.kind == FunctionKind::Hajimari {
            Durable::initial(&mut self.arena, &mut self.fresh, self.program, &mut facts)?
        } else {
            // A private summary must hold after any caller prefix. Its `old` ledger
            // includes queued effects. Executable reads still use self.observed.
            let queued = self.queued_ledger
                && matches!(
                    function.modifiers.kind,
                    FunctionKind::Kotoage | FunctionKind::View
                );
            let ledger = if function.modifiers.kind == FunctionKind::Private || queued {
                Ledger::unrestricted
            } else {
                Ledger::arbitrary
            };
            Durable::arbitrary(
                &mut self.arena,
                &mut self.fresh,
                self.program,
                &mut facts,
                ledger,
            )?
        };
        let mut state = State {
            locals: BTreeMap::new(),
            handles: BTreeMap::new(),
            durable,
            lists: BTreeMap::new(),
            path: Vec::new(),
            commit: Vec::new(),
        };
        for param in &function.param_types {
            if param.is_state {
                return Err(Unsupported::new(format!(
                    "`{}` takes a state handle; it is verified where it is called",
                    function.name
                )));
            }
            let value = fresh_value(
                &mut self.arena,
                &mut self.fresh,
                &param.ty,
                &param.name,
                &mut facts,
            )?;
            // Each decoded argument has lists of its own.
            let value = self.materialize(&mut state, &param.ty, value)?;
            state.locals.insert(param.name.clone(), value);
        }
        state.path = facts;
        Ok(state)
    }

    /// Discover the literals and check coverage of the entire source before
    /// running any bytecode. Only an enumeration limit merits a fresh attempt.
    /// Recreate even the entry values: no path, check, fresh name or literal
    /// from an interrupted call may influence the next execution.
    pub(super) fn exact_entry(&mut self, function: &'p TypedFunction) -> Modelled<State> {
        let mut entry = self.entry_state(function)?;
        while let Err(reason) = self.run_exactly(function, entry.clone()) {
            let effects = self.source_retry && self.split_ledger && reason == Self::retry_limit();
            // Keep ordinary list paths while they fit. A dense conditional
            // row needlessly entangles the indices of short independent
            // scans. Retry with rows only after ordinary joins are exhausted.
            let exhausted = self.join_effects
                || (!effects
                    && (self.join_breaks
                        || (self.join_exits && !self.source_retry)
                        || reason != Self::outcome_limit()));
            let mutates_list = self.list_mutators.contains(&function.name);
            let rows = exhausted
                && !self.private_lists
                && Self::enumeration_limit(&reason)
                && mutates_list
                && function.modifiers.kind == FunctionKind::Kotoage;
            if exhausted && !rows {
                return Err(reason);
            }
            let joining_loops = self.source_retry && !effects && !rows;
            *self = self.fresh_machine();
            self.join_exits = true;
            self.source_retry = true;
            self.join_breaks = joining_loops;
            self.track_rows = rows;
            self.private_lists =
                self.track_rows || (mutates_list && function.modifiers.kind == FunctionKind::View);
            self.join_effects = effects || self.private_lists;
            self.join_deletes = self.join_effects;
            entry = self.entry_state(function)?;
        }
        self.checks.clear();
        Ok(entry)
    }

    /// Every successful outcome of a function from an entry state.
    pub(super) fn run_exactly(
        &mut self,
        function: &'p TypedFunction,
        entry: State,
    ) -> Modelled<Outcomes> {
        self.level = Level::Contracts;
        self.entry = None;
        self.return_types = vec![function.ret_ty.clone().unwrap_or(Type::Unit)];
        self.returns.push(Vec::new());
        let tail = self.block_from(entry, &function.body, 0);
        let mut outcomes = self.returns.pop().unwrap_or_default();
        outcomes.extend(tail?);
        self.check_retry_budget()?;
        Self::limit(outcomes)
    }

    fn retry_limit() -> Unsupported {
        Unsupported::new(format!(
            "the source retry has more than {MAX_RETRY_CHECKS} checks"
        ))
    }

    fn check_retry_budget(&self) -> Modelled<()> {
        if self.source_retry && self.checks.len() > MAX_RETRY_CHECKS {
            return Err(Self::retry_limit());
        }
        Ok(())
    }

    /// Truth of a condition, if it is known. Exact execution also uses the facts of its path, so it
    /// follows the one branch that a decided path takes.
    fn known(&mut self, path: &[FormulaId], condition: FormulaId) -> Option<bool> {
        if condition == self.arena.truth() {
            return Some(true);
        }
        if condition == self.arena.falsity() {
            return Some(false);
        }
        if self.exact {
            decide_path(&self.arena, path, condition, self.join_effects)
        } else {
            None
        }
    }

    /// Obligations at one normal return of an invocation that started in `origin`.
    fn exit(
        &mut self,
        function: &'p TypedFunction,
        origin: &State,
        state: State,
        value: Value,
    ) -> Modelled<()> {
        let kind = function.modifiers.kind;
        let public = kind != FunctionKind::Private;
        let mut exits = Vec::new();
        if public && let Value::Result { ok, .. } = &value {
            // The outer Result of a public function decides whether its effects are kept.
            let ok = *ok;
            let mut kept = state.clone();
            kept.path.push(ok);
            exits.push(kept);
            let mut rolled_back = state;
            let failed = self.arena.not(ok);
            rolled_back.path.push(failed);
            // Rolling back also undoes what the public checks did before the body.
            rolled_back.durable = origin.durable.clone();
            rolled_back.commit.clear();
            exits.push(rolled_back);
        } else {
            exits.push(state);
        }
        for (index, state) in exits.into_iter().enumerate() {
            if public {
                // Feasibility is about a source return. It does not assume that the
                // host will authorize or settle any queued instructions.
                let path = self.arena.and(state.path.clone());
                if index == 0 {
                    self.success_paths.push(path);
                } else {
                    self.rollback_paths.push(path);
                }
            }
            for clause in &function.spec.ensures {
                self.goal(ObligationKind::Ensures, clause, &state, Some(&value), None)?;
            }
            // A failed activation leaves the hook pending and ordinary entries blocked.
            // Its postconditions still see rollback above. Only a completed activation
            // establishes the invariant for later calls.
            if kind == FunctionKind::Kotoage
                || (index == 0 && matches!(kind, FunctionKind::Hajimari | FunctionKind::Kaizen))
            {
                let program = self.program;
                for invariant in &program.invariants {
                    if invariant.transition && kind != FunctionKind::Kotoage {
                        continue;
                    }
                    let property = if invariant.transition {
                        ObligationKind::Transition
                    } else {
                        ObligationKind::Invariant
                    };
                    self.state_goal(property, invariant, &state)?;
                    if kind == FunctionKind::Kotoage && invariant.progress_driver.is_some() {
                        self.progress_step(invariant, function, origin, &state, index == 0)?;
                    }
                }
            }
        }
        Ok(())
    }

    /// Establish the invariants when activation runs no hook. A first deployment
    /// starts empty. A replacement retains typed values, with no fact from the
    /// previous program or the new program's fresh-deployment initializer.
    pub(super) fn verify_activation_invariants(&mut self, retained: bool) -> Modelled<()> {
        let mut facts = Vec::new();
        let durable = if retained {
            Durable::arbitrary(
                &mut self.arena,
                &mut self.fresh,
                self.program,
                &mut facts,
                Ledger::arbitrary,
            )?
        } else {
            Durable::initial(&mut self.arena, &mut self.fresh, self.program, &mut facts)?
        };
        let state = State {
            locals: BTreeMap::new(),
            handles: BTreeMap::new(),
            durable,
            lists: BTreeMap::new(),
            path: facts,
            commit: Vec::new(),
        };
        let program = self.program;
        for invariant in program.invariants.iter().filter(|i| !i.transition) {
            self.state_goal(ObligationKind::Invariant, invariant, &state)?;
        }
        Ok(())
    }

    // ----- obligations ----------------------------------------------------------------------

    fn state_goal(
        &mut self,
        kind: ObligationKind,
        invariant: &crate::semantic::TypedInvariant,
        state: &State,
    ) -> Modelled<()> {
        let suffix = if invariant.progress_driver.is_some() {
            " >= 0"
        } else {
            ""
        };
        let title = format!("{}: {}{suffix}", invariant.name, invariant.clause.text);
        self.goal(kind, &invariant.clause, state, None, Some(&title))
    }

    /// Evaluate a clause in a state, adding the facts its reads rely on to that state's path.
    fn clause(
        &mut self,
        clause: &TypedClause,
        state: &State,
        result: Option<&Value>,
    ) -> Modelled<FormulaId> {
        let entry = self.entry.clone().unwrap_or_else(|| state.clone());
        let mut context = SpecContext::new(state, &entry, result);
        context.assuming(&clause.condition);
        let value = self.spec(&clause.condition, &mut context)?;
        let formula = value.boolean()?;
        let facts = context.into_facts();
        // Facts about admitted reads are valid, so assuming them with the clause is exact.
        let mut parts = facts;
        parts.push(formula);
        Ok(self.arena.and(parts))
    }

    fn goal(
        &mut self,
        kind: ObligationKind,
        clause: &TypedClause,
        state: &State,
        result: Option<&Value>,
        title: Option<&str>,
    ) -> Modelled<()> {
        let entry = self.entry.clone().unwrap_or_else(|| state.clone());
        let mut context = SpecContext::new(state, &entry, result);
        let value = self.spec(&clause.condition, &mut context)?;
        let goal = value.boolean()?;
        let mut assumptions = state.path.clone();
        if !context.settlement {
            assumptions.extend(state.commit.iter().copied());
        }
        assumptions.extend(context.into_facts());
        self.pending.push(Pending {
            kind,
            title: title.map_or_else(|| clause.text.clone(), str::to_owned),
            source: clause.source,
            assumptions,
            goal,
            conclusive: true,
            iteration: None,
        });
        Ok(())
    }

    /// A condition without which the operation faults. Continuing states satisfy it.
    pub(super) fn fault(
        &mut self,
        state: &mut State,
        kind: ObligationKind,
        title: &str,
        condition: FormulaId,
        source: Option<SourceRange>,
    ) {
        if self.level == Level::NoFaults {
            self.pending.push(Pending {
                kind,
                title: title.to_owned(),
                source,
                assumptions: state.path.clone(),
                goal: condition,
                conclusive: true,
                iteration: None,
            });
        }
        self.condition(state, condition, Failure::Fault(title.to_owned()));
    }

    fn note_return(&mut self, state: State, value: Value) {
        if let Some(returns) = self.returns.last_mut() {
            returns.push((state, value));
        }
    }

    fn outcome_limit() -> Unsupported {
        Unsupported::new(format!(
            "the function has more than {MAX_OUTCOMES} distinct symbolic outcomes"
        ))
    }

    fn limit<T>(items: Vec<T>) -> Modelled<Vec<T>> {
        if items.len() > MAX_OUTCOMES {
            return Err(Self::outcome_limit());
        }
        Ok(items)
    }

    // ----- blocks and statements --------------------------------------------------------------

    /// Execute a value block from statement `from`.
    fn block_from(&mut self, state: State, block: &TypedBlock, from: usize) -> Modelled<Outcomes> {
        let flow = self.statements(vec![state], block, from)?;
        if !flow.breaks.is_empty() || !flow.continues.is_empty() {
            return Err(Unsupported::new("loop control leaves a value block"));
        }
        let mut out = Vec::new();
        for state in flow.normal {
            match &block.tail {
                Some(tail) => out.extend(self.eval(state, tail)?),
                None => out.push((state, Value::Unit)),
            }
        }
        Self::limit(out)
    }

    fn statements(
        &mut self,
        states: Vec<State>,
        block: &TypedBlock,
        from: usize,
    ) -> Modelled<Flow> {
        let mut flow = Flow::normal(states);
        for (index, statement) in block.statements.iter().enumerate().skip(from) {
            let source = block.statement_source(index);
            let mut next = Vec::new();
            for state in core::mem::take(&mut flow.normal) {
                self.check_retry_budget()?;
                let step = self.statement(state, statement, source)?;
                next.extend(step.normal);
                flow.breaks.extend(step.breaks);
                flow.continues.extend(step.continues);
            }
            flow.normal = Self::limit(next)?;
        }
        Ok(flow)
    }

    /// Execute a block for its effects and drop its locals.
    fn scoped(&mut self, state: State, block: &TypedBlock) -> Modelled<Flow> {
        let outer: BTreeSet<String> = state.locals.keys().cloned().collect();
        let mut flow = self.statements(vec![state], block, 0)?;
        if let Some(tail) = &block.tail {
            let mut next = Vec::new();
            for state in flow.normal {
                next.extend(self.eval(state, tail)?.into_iter().map(|(state, _)| state));
            }
            flow.normal = next;
        }
        for state in flow
            .normal
            .iter_mut()
            .chain(&mut flow.breaks)
            .chain(&mut flow.continues)
        {
            state.locals.retain(|name, _| outer.contains(name));
        }
        Ok(flow)
    }

    fn statement(
        &mut self,
        state: State,
        statement: &TypedStatement,
        source: Option<SourceRange>,
    ) -> Modelled<Flow> {
        Ok(match statement {
            TypedStatement::Let { name, value } => {
                let mut out = Vec::new();
                for (mut state, value) in self.eval(state, value)? {
                    self.assign(&mut state, name, value)?;
                    out.push(state);
                }
                Flow::normal(out)
            }
            TypedStatement::Expr(expr) => Flow::normal(
                self.eval(state, expr)?
                    .into_iter()
                    .map(|(state, _)| state)
                    .collect(),
            ),
            TypedStatement::Return(value) => {
                let outcomes = match value {
                    Some(value) => self.eval(state, value)?,
                    None => vec![(state, Value::Unit)],
                };
                for (state, value) in outcomes {
                    self.note_return(state, value);
                }
                Flow::normal(Vec::new())
            }
            TypedStatement::Break => Flow {
                normal: Vec::new(),
                breaks: vec![state],
                continues: Vec::new(),
            },
            TypedStatement::Continue => Flow {
                normal: Vec::new(),
                breaks: Vec::new(),
                continues: vec![state],
            },
            TypedStatement::If {
                cond,
                then_branch,
                else_branch,
            } => {
                let mut flow = Flow::normal(Vec::new());
                for (state, cond) in self.eval(state, cond)? {
                    let cond = cond.boolean()?;
                    let step = self.branch(
                        state,
                        cond,
                        |machine, state| machine.scoped(state, then_branch),
                        |machine, state| match else_branch {
                            Some(block) => machine.scoped(state, block),
                            None => Ok(Flow::normal(vec![state])),
                        },
                    )?;
                    flow.normal.extend(step.normal);
                    flow.breaks.extend(step.breaks);
                    flow.continues.extend(step.continues);
                }
                flow
            }
            TypedStatement::IfLet {
                pattern,
                value,
                then_branch,
                else_branch,
            } => {
                let mut flow = Flow::normal(Vec::new());
                for (state, value) in self.eval(state, value)? {
                    let (cond, binding) = self.pattern(pattern, &value)?;
                    let step = self.branch(
                        state,
                        cond,
                        |machine, mut state| {
                            let outer: BTreeSet<String> = state.locals.keys().cloned().collect();
                            if let Some((name, value)) = binding {
                                machine.bind(&mut state, &name, value);
                            }
                            let mut flow = machine.scoped(state, then_branch)?;
                            for state in flow
                                .normal
                                .iter_mut()
                                .chain(&mut flow.breaks)
                                .chain(&mut flow.continues)
                            {
                                state.locals.retain(|name, _| outer.contains(name));
                            }
                            Ok(flow)
                        },
                        |machine, state| match else_branch {
                            Some(block) => machine.scoped(state, block),
                            None => Ok(Flow::normal(vec![state])),
                        },
                    )?;
                    flow.normal.extend(step.normal);
                    flow.breaks.extend(step.breaks);
                    flow.continues.extend(step.continues);
                }
                flow
            }
            TypedStatement::While { .. } => {
                return Err(Unsupported::new("`while` is not part of Kotodama V1"));
            }
            TypedStatement::For {
                init,
                cond,
                step,
                body,
                invariants,
                ..
            } => self.counted_loop(
                state,
                init.as_deref(),
                cond.as_ref(),
                step.as_deref(),
                body,
                invariants,
                source,
            )?,
            TypedStatement::ForEachMap {
                key,
                map,
                body,
                invariants,
                ..
            } => {
                if !invariants.is_empty() && !self.exact {
                    return Err(Unsupported::new(
                        "invariants on list traversal are not modelled; the loop is unrolled without them",
                    ));
                }
                self.list_traversal(state, key, map, body)?
            }
            TypedStatement::MapSet { map, key, value } => {
                let name = typed_state_handle_name(map)
                    .ok_or_else(|| Unsupported::new("a StateMap write through an expression"))?;
                let mut out = Vec::new();
                for (state, key) in self.eval(state, key)? {
                    for (mut state, value) in self.eval(state, value)? {
                        let mut parts = Vec::new();
                        key.key(&mut self.arena, &mut parts)?;
                        // A map stores the contents of the lists in a value.
                        let stored = Self::contents(&state, &value)?;
                        let updated = state.map(&name)?.set(&mut self.arena, &parts, &stored)?;
                        let durable = state.durable_name(&name);
                        state.durable.maps.insert(durable, updated);
                        out.push(state);
                    }
                }
                Flow::normal(out)
            }
            TypedStatement::Prove(_) | TypedStatement::Ghost { .. } if self.exact => {
                Flow::normal(vec![state])
            }
            TypedStatement::Ghost { name, value } => {
                let mut state = state;
                let entry = self.entry.clone().unwrap_or_else(|| state.clone());
                let mut cx = SpecContext::new(&state, &entry, None);
                let captured = self.spec(&value.condition, &mut cx)?;
                let facts = cx.into_facts();
                state.path.extend(facts);
                state.locals.insert(name.clone(), captured);
                Flow::normal(vec![state])
            }
            TypedStatement::Prove(clause) => {
                // The statement holds whenever execution reaches it, so it must not rest on facts
                // that only hold when the queued effects apply.
                let mut reached = state.clone();
                reached.commit.clear();
                self.goal(ObligationKind::Prove, clause, &reached, None, None)?;
                let mut state = state;
                let fact = self.clause(clause, &state, None)?;
                state.path.push(fact);
                Flow::normal(vec![state])
            }
        })
    }

    /// Assign a local or a durable scalar.
    fn assign(&mut self, state: &mut State, name: &str, value: Value) -> Modelled<()> {
        let durable = state.durable_name(name);
        if state.durable.scalars.contains_key(&durable) {
            // Durable state stores the contents of a list, not its handle.
            let stored = lists::contents(state, &value)?;
            state.durable.scalars.insert(durable.clone(), stored);
            if self.migrating {
                state.locals.insert(written(&durable), Value::Unit);
            }
            return Ok(());
        }
        if name == "_" {
            return Ok(());
        }
        // Rebinding a product replaces its flattened projections.
        let prefix = format!("{name}#");
        state.locals.retain(|local, _| !local.starts_with(&prefix));
        state.locals.insert(name.to_owned(), value);
        Ok(())
    }

    fn bind(&mut self, state: &mut State, name: &str, value: Value) {
        if name != "_" {
            state.locals.insert(name.to_owned(), value);
        }
    }

    fn branch(
        &mut self,
        state: State,
        cond: FormulaId,
        then: impl FnOnce(&mut Self, State) -> Modelled<Flow>,
        els: impl FnOnce(&mut Self, State) -> Modelled<Flow>,
    ) -> Modelled<Flow> {
        match self.known(&state.path, cond) {
            Some(true) => return then(self, state),
            Some(false) => return els(self, state),
            None => {}
        }
        let marks = (state.path.len(), state.commit.len());
        let mut first = state.clone();
        first.path.push(cond);
        let mut second = state;
        let negated = self.arena.not(cond);
        second.path.push(negated);
        let mut a = then(self, first)?;
        let b = els(self, second)?;
        a.breaks.extend(b.breaks);
        a.continues.extend(b.continues);
        a.normal = self.join(cond, marks, a.normal, b.normal)?;
        Ok(a)
    }

    fn join(
        &mut self,
        cond: FormulaId,
        marks: (usize, usize),
        a: Vec<State>,
        b: Vec<State>,
    ) -> Modelled<Vec<State>> {
        if let ([x], [y]) = (a.as_slice(), b.as_slice())
            && let Ok(joined) = State::merge(&mut self.arena, cond, marks, x, y)
        {
            return Ok(vec![joined]);
        }
        let mut out = a;
        out.extend(b);
        Self::limit(out)
    }

    /// Branch on a condition and join the values.
    fn choose(
        &mut self,
        state: State,
        cond: FormulaId,
        then: impl FnOnce(&mut Self, State) -> Modelled<Outcomes>,
        els: impl FnOnce(&mut Self, State) -> Modelled<Outcomes>,
    ) -> Modelled<Outcomes> {
        match self.known(&state.path, cond) {
            Some(true) => return then(self, state),
            Some(false) => return els(self, state),
            None => {}
        }
        let marks = (state.path.len(), state.commit.len());
        let mut first = state.clone();
        first.path.push(cond);
        let mut second = state;
        let negated = self.arena.not(cond);
        second.path.push(negated);
        let a = then(self, first)?;
        let b = els(self, second)?;
        if let ([(x, u)], [(y, v)]) = (a.as_slice(), b.as_slice())
            && let Ok(value) = Value::ite(&mut self.arena, cond, u, v)
            && let Ok(joined) = State::merge(&mut self.arena, cond, marks, x, y)
        {
            return Ok(vec![(joined, value)]);
        }
        let mut out = a;
        out.extend(b);
        Self::limit(out)
    }

    // ----- loops ------------------------------------------------------------------------------

    #[expect(
        clippy::too_many_arguments,
        reason = "the parts of one typed `for` statement have no separate type"
    )]
    fn counted_loop(
        &mut self,
        state: State,
        init: Option<&TypedStatement>,
        cond: Option<&TypedExpr>,
        step: Option<&TypedStatement>,
        body: &TypedBlock,
        invariants: &[TypedClause],
        source: Option<SourceRange>,
    ) -> Modelled<Flow> {
        let outer: BTreeSet<String> = state.locals.keys().cloned().collect();
        let mut starts = vec![state];
        if let Some(init) = init {
            starts = self.statement(starts.remove(0), init, source)?.normal;
        }
        let Some(cond) = cond else {
            return Err(Unsupported::new("an unbounded loop"));
        };
        let mut done = Vec::new();
        for start in starts {
            if invariants.is_empty() || self.exact {
                done.extend(self.unroll(start, cond, step, body, source)?);
            } else {
                done.extend(self.summarize(start, cond, step, body, invariants, source)?);
            }
        }
        for state in &mut done {
            state.locals.retain(|name, _| outer.contains(name));
        }
        // A fully unrolled loop can have multiple independent exits per
        // iteration. Join only complementary outcomes. All checks retain
        // their own prefixes. On a numeric list retry, State::merge selects
        // both the length and each field of the same allocated cells.
        if ((self.join_breaks && (2..=MAX_UNROLLED + 1).contains(&done.len()))
            || ((self.track_rows || self.private.is_some())
                && (2..=MAX_OUTCOMES).contains(&done.len())))
            && done.iter().all(|s| {
                s.durable == done[0].durable
                    && (if self.track_rows {
                        s.lists.keys().eq(done[0].lists.keys())
                    } else {
                        s.lists == done[0].lists
                    })
                    && s.locals.keys().eq(done[0].locals.keys())
            })
        {
            let mut outcomes: Outcomes = done.into_iter().map(|s| (s, Value::Unit)).collect();
            self.join_private_exits(&mut outcomes);
            done = outcomes.into_iter().map(|(s, _)| s).collect();
        }
        Ok(Flow::normal(Self::limit(done)?))
    }

    fn unroll(
        &mut self,
        start: State,
        cond: &TypedExpr,
        step: Option<&TypedStatement>,
        body: &TypedBlock,
        source: Option<SourceRange>,
    ) -> Modelled<Vec<State>> {
        let bound = if self.exact {
            MAX_UNROLLED_EXACTLY
        } else {
            MAX_UNROLLED
        };
        let mut running = vec![start];
        let mut done = Vec::new();
        for iteration in 0.. {
            if running.is_empty() {
                break;
            }
            if iteration > bound {
                return Err(Unsupported::new(format!(
                    "a loop of more than {bound} iterations needs an invariant"
                )));
            }
            let mut next = Vec::new();
            for state in running {
                for (state, value) in self.eval(state, cond)? {
                    let value = value.boolean()?;
                    if value == self.arena.falsity() {
                        done.push(state);
                        continue;
                    }
                    if value != self.arena.truth() {
                        return Err(Unsupported::new("a loop bound is not constant"));
                    }
                    let mut flow = self.scoped(state, body)?;
                    // A fully enumerated iteration can have several break sites.
                    // Keep the ordinary per-loop outcome cap. Only compress
                    // completed exits within this iteration when they exceed
                    // its share of a MAX_UNROLLED scan. The normal paths and
                    // every earlier failure keep their original guards.
                    if self.join_effects
                        && self.repeated_calls
                        && flow.breaks.len() > MAX_OUTCOMES / MAX_UNROLLED
                    {
                        let mut exits: Outcomes =
                            flow.breaks.drain(..).map(|s| (s, Value::Unit)).collect();
                        self.join_private_exits(&mut exits);
                        done.extend(exits.into_iter().map(|(s, _)| s));
                    }
                    done.append(&mut flow.breaks);
                    let mut ends = flow.normal;
                    ends.append(&mut flow.continues);
                    for end in ends {
                        match step {
                            Some(step) => next.extend(self.statement(end, step, source)?.normal),
                            None => next.push(end),
                        }
                    }
                }
            }
            running = Self::limit(next)?;
        }
        Self::limit(done)
    }

    /// Replace a loop by its invariants.
    fn summarize(
        &mut self,
        start: State,
        cond: &TypedExpr,
        step: Option<&TypedStatement>,
        body: &TypedBlock,
        invariants: &[TypedClause],
        source: Option<SourceRange>,
    ) -> Modelled<Vec<State>> {
        for invariant in invariants {
            self.goal(ObligationKind::LoopEntry, invariant, &start, None, None)?;
        }
        let mut assigned = BTreeSet::new();
        builtins::assigned_names(body, &mut assigned);
        if let Some(TypedStatement::Let { name, .. }) = step {
            assigned.insert(name.clone());
        }
        let touches_durable = builtins::may_change_state(body, &self.effectful)
            || assigned.iter().any(|name| {
                start
                    .durable
                    .scalars
                    .contains_key(&start.durable_name(name))
            });
        // Without queued effects the invariants rest on path facts alone.
        let path_only = start.commit.is_empty() && !touches_durable;
        let mut arbitrary = start;
        let mark = self.fresh.mark();
        let locals = arbitrary.locals.clone();
        for (name, value) in &locals {
            let root = name.split('#').next().unwrap_or(name);
            if assigned.contains(name) || assigned.contains(root) {
                let replaced = self.forget(value)?;
                arbitrary.locals.insert(name.clone(), replaced);
            }
        }
        if builtins::may_call_intrinsic(body, &self.list_mutators, &lists::mutates_receiver) {
            // The lists the body changes through bindings of the enclosing code, or every list
            // when a change goes through a binding of the body or a call.
            let roots = lists::mutated_roots(body, &self.list_mutators)
                .filter(|roots| roots.iter().all(|root| locals.contains_key(root)));
            let changed = self.changeable_lists(&arbitrary, roots.as_ref());
            self.forget_lists(&mut arbitrary, &changed)?;
        }
        if touches_durable {
            let mut facts = Vec::new();
            // Earlier iterations or the prefix before this loop may have queued effects.
            arbitrary.durable = Durable::arbitrary(
                &mut self.arena,
                &mut self.fresh,
                self.program,
                &mut facts,
                Ledger::unrestricted,
            )?;
            arbitrary.path.extend(facts);
        }
        let iteration = self.fresh.abstracted_since(mark);
        for invariant in invariants {
            let fact = self.clause(invariant, &arbitrary, None)?;
            // A loop invariant may rest on commit facts of earlier iterations.
            if path_only {
                arbitrary.path.push(fact);
            } else {
                arbitrary.commit.push(fact);
            }
        }
        let mut after = Vec::new();
        for (state, value) in self.eval(arbitrary, cond)? {
            let value = value.boolean()?;
            let mut inside = state.clone();
            inside.path.push(value);
            let mut flow = self.scoped(inside, body)?;
            after.append(&mut flow.breaks);
            let mut ends = flow.normal;
            ends.append(&mut flow.continues);
            for end in ends {
                let stepped = match step {
                    Some(step) => self.statement(end, step, source)?.normal,
                    None => vec![end],
                };
                for state in stepped {
                    for invariant in invariants {
                        self.goal(ObligationKind::LoopStep, invariant, &state, None, None)?;
                        if let Some(step) = self.pending.last_mut() {
                            step.iteration = Some(iteration.clone());
                        }
                    }
                }
            }
            let mut outside = state;
            let finished = self.arena.not(value);
            outside.path.push(finished);
            after.push(outside);
        }
        Self::limit(after)
    }

    /// An arbitrary value of the same shape.
    fn forget(&mut self, value: &Value) -> Modelled<Value> {
        Ok(match value {
            Value::Unit => Value::Unit,
            Value::Scalar(_) => Value::Scalar(Poly::term(
                self.arena
                    .var(&self.fresh.name("loop"), super::value::SCALAR_SORT),
            )),
            Value::Bool(_) => {
                let name = self.fresh.name("loop");
                Value::Bool(self.arena.bool_var(&name))
            }
            Value::Product(fields) => Value::Product(
                fields
                    .iter()
                    .map(|field| self.forget(field))
                    .collect::<Modelled<_>>()?,
            ),
            Value::Option { payload, .. } => {
                let name = self.fresh.name("loop");
                Value::Option {
                    some: self.arena.bool_var(&name),
                    payload: Box::new(self.forget(payload)?),
                }
            }
            Value::Result { value, error, .. } => {
                let name = self.fresh.name("loop");
                Value::Result {
                    ok: self.arena.bool_var(&name),
                    value: Box::new(self.forget(value)?),
                    error: Box::new(self.forget(error)?),
                }
            }
            Value::List { items, .. } => Value::List {
                len: Poly::term(
                    self.arena
                        .var(&self.fresh.name("loop"), super::value::SCALAR_SORT),
                ),
                items: items
                    .iter()
                    .map(|item| self.forget(item))
                    .collect::<Modelled<_>>()?,
            },
            Value::ListRef(_) => {
                // Which list the binding denotes in an arbitrary iteration is not known.
                return Err(Unsupported::new(
                    "a loop with an invariant rebinds a List binding of the enclosing code",
                ));
            }
        })
    }

    // ----- expressions --------------------------------------------------------------------------

    /// Evaluate several expressions left to right.
    pub(super) fn eval_all(
        &mut self,
        state: State,
        exprs: &[&TypedExpr],
    ) -> Modelled<Vec<(State, Vec<Value>)>> {
        let mut out = vec![(state, Vec::new())];
        for expr in exprs {
            let mut next = Vec::new();
            for (state, values) in out {
                for (state, value) in self.eval(state, expr)? {
                    let mut values = values.clone();
                    values.push(value);
                    next.push((state, values));
                }
            }
            out = Self::limit(next)?;
        }
        Ok(out)
    }

    /// Evaluate one expression.
    pub(super) fn eval(&mut self, state: State, expr: &TypedExpr) -> Modelled<Outcomes> {
        Ok(match expr.kind() {
            ExprKind::VariantCode(code) => {
                vec![(state, Value::Scalar(Poly::int(i64::from(*code))))]
            }
            ExprKind::IntLiteral(_)
            | ExprKind::DecimalLiteral { .. }
            | ExprKind::Bool(_)
            | ExprKind::String(_)
            | ExprKind::Bytes(_) => {
                let value = builtins::literal(&mut self.arena, expr)?;
                let mut state = state;
                state
                    .path
                    .extend(code_fact(&mut self.arena, &expr.ty, &value));
                vec![(state, value)]
            }
            ExprKind::Ident(name) => {
                let mut state = state;
                let value = self.read(&state, name, &expr.ty)?;
                // Each read of durable state has lists of its own.
                let value = if state.locals.contains_key(name) {
                    value
                } else {
                    self.materialize(&mut state, &expr.ty, value)?
                };
                vec![(state, value)]
            }
            ExprKind::Member { object, field } => {
                if let Some(name) = typed_state_handle_name(expr) {
                    let durable = state.durable_name(&name);
                    if let Some(value) = state.durable.scalars.get(&durable) {
                        let value = value.clone();
                        self.present(&state, &durable);
                        let mut state = state;
                        let value = self.materialize(&mut state, &expr.ty, value)?;
                        return Ok(vec![(state, value)]);
                    }
                }
                let index = field_index(object, field)?;
                self.eval(state, object)?
                    .into_iter()
                    .map(|(state, value)| Ok((state, project(value, index)?)))
                    .collect::<Modelled<_>>()?
            }
            ExprKind::Binary { op, left, right } => {
                self.binary(state, *op, left, right, &expr.ty)?
            }
            ExprKind::Unary { op, expr: inner } => {
                let mut out = Vec::new();
                for (mut state, value) in self.eval(state, inner)? {
                    let value = match op {
                        UnaryOp::Not => Value::Bool(self.arena.not(value.boolean()?)),
                        UnaryOp::Neg => {
                            let result = value.scalar()?.neg();
                            self.domain(&mut state, &expr.ty, &result, "negation");
                            Value::Scalar(result)
                        }
                    };
                    out.push((state, value));
                }
                out
            }
            ExprKind::NumericCast { expr: inner } => {
                let mut out = Vec::new();
                for (mut state, value) in self.eval(state, inner)? {
                    let value = self.cast(&mut state, &inner.ty, &expr.ty, &value)?;
                    out.push((state, value));
                }
                out
            }
            ExprKind::NumericTryCast { expr: inner } => {
                let Type::Result(target, error) = resolve_struct_type(&expr.ty) else {
                    return Err(Unsupported::new("a recoverable cast without a Result type"));
                };
                if *target != Type::Quantity || !matches!(inner.ty, Type::Int | Type::Decimal) {
                    return Err(Unsupported::new("an unmodelled recoverable conversion"));
                }
                let mut out = Vec::new();
                for (state, value) in self.eval(state, inner)? {
                    let units = self.to_units(&inner.ty, value.scalar()?);
                    let ok = self.arena.le(&Poly::zero(), &units);
                    // Every `int` and `decimal` has a decimal value, so a negative one is the only
                    // failure.
                    let Type::ErrorEnum(descriptor) = resolve_struct_type(&error) else {
                        return Err(Unsupported::new("a recoverable cast without its error"));
                    };
                    let negative = descriptor
                        .variants
                        .iter()
                        .find(|variant| variant.name == "NegativeQuantity")
                        .ok_or_else(|| Unsupported::new("an unknown numeric error"))?;
                    let error = Value::Scalar(Poly::int(i64::from(negative.code)));
                    out.push((
                        state,
                        Value::Result {
                            ok,
                            value: Box::new(Value::Scalar(units)),
                            error: Box::new(error),
                        },
                    ));
                }
                out
            }
            ExprKind::Conditional {
                cond,
                then_expr,
                else_expr,
            } => {
                let mut out = Vec::new();
                for (state, cond) in self.eval(state, cond)? {
                    let cond = cond.boolean()?;
                    out.extend(self.choose(
                        state,
                        cond,
                        |machine, state| machine.eval(state, then_expr),
                        |machine, state| machine.eval(state, else_expr),
                    )?);
                }
                out
            }
            ExprKind::If {
                condition,
                then_branch,
                else_branch,
            } => {
                let mut out = Vec::new();
                for (state, cond) in self.eval(state, condition)? {
                    let cond = cond.boolean()?;
                    out.extend(self.choose(
                        state,
                        cond,
                        |machine, state| machine.value_block(state, then_branch),
                        |machine, state| machine.value_block(state, else_branch),
                    )?);
                }
                out
            }
            ExprKind::IfLet {
                pattern,
                value,
                then_branch,
                else_branch,
            } => {
                let mut out = Vec::new();
                for (state, value) in self.eval(state, value)? {
                    let (cond, binding) = self.pattern(pattern, &value)?;
                    out.extend(self.choose(
                        state,
                        cond,
                        |machine, state| machine.arm(state, binding, then_branch),
                        |machine, state| machine.value_block(state, else_branch),
                    )?);
                }
                out
            }
            ExprKind::Match { value, arms } => {
                let mut out = Vec::new();
                for (state, value) in self.eval(state, value)? {
                    out.extend(self.arms(state, &value, arms)?);
                }
                out
            }
            ExprKind::OptionSome { value } => self
                .eval(state, value)?
                .into_iter()
                .map(|(state, value)| {
                    let some = self.arena.truth();
                    (
                        state,
                        Value::Option {
                            some,
                            payload: Box::new(value),
                        },
                    )
                })
                .collect(),
            ExprKind::OptionNone => {
                let Type::Option(inner) = resolve_struct_type(&expr.ty) else {
                    return Err(Unsupported::new("Option::none without an Option type"));
                };
                let payload = placeholder(&mut self.arena, &inner)?;
                let some = self.arena.falsity();
                vec![(
                    state,
                    Value::Option {
                        some,
                        payload: Box::new(payload),
                    },
                )]
            }
            ExprKind::ResultOk { value } => {
                let Type::Result(_, error) = resolve_struct_type(&expr.ty) else {
                    return Err(Unsupported::new("Result::ok without a Result type"));
                };
                let error = placeholder(&mut self.arena, &error)?;
                let ok = self.arena.truth();
                self.eval(state, value)?
                    .into_iter()
                    .map(|(state, value)| {
                        (
                            state,
                            Value::Result {
                                ok,
                                value: Box::new(value),
                                error: Box::new(error.clone()),
                            },
                        )
                    })
                    .collect()
            }
            ExprKind::ResultErr { error } => {
                let Type::Result(value, _) = resolve_struct_type(&expr.ty) else {
                    return Err(Unsupported::new("Result::err without a Result type"));
                };
                let value = placeholder(&mut self.arena, &value)?;
                let ok = self.arena.falsity();
                self.eval(state, error)?
                    .into_iter()
                    .map(|(state, error)| {
                        (
                            state,
                            Value::Result {
                                ok,
                                value: Box::new(value.clone()),
                                error: Box::new(error),
                            },
                        )
                    })
                    .collect()
            }
            ExprKind::Propagate { value } => {
                let mut out = Vec::new();
                for (state, value) in self.eval(state, value)? {
                    let (cond, payload) = match &value {
                        Value::Option { some, payload } => (*some, (**payload).clone()),
                        Value::Result { ok, value, .. } => (*ok, (**value).clone()),
                        _ => return Err(Unsupported::new("propagation of a non-sum value")),
                    };
                    let mut early = state.clone();
                    let failed = self.arena.not(cond);
                    early.path.push(failed);
                    let known = self.known(&state.path, cond);
                    if known != Some(true) {
                        let returned = self.propagated(&value)?;
                        self.note_return(early, returned);
                    }
                    let mut state = state;
                    state.path.push(cond);
                    if known != Some(false) {
                        out.push((state, payload));
                    }
                }
                out
            }
            ExprKind::Call { target, args } => {
                let order: Vec<usize> = (0..args.len()).collect();
                self.call(state, target, args, &order, expr)?
            }
            ExprKind::NamedCall {
                target,
                args,
                evaluation_order,
            } => self.call(state, target, args, evaluation_order, expr)?,
            ExprKind::StructLiteral { name, fields } => {
                let Type::Struct {
                    fields: declared, ..
                } = resolve_struct_type(&expr.ty)
                else {
                    return Err(Unsupported::new(format!("`{name}` is not a struct")));
                };
                let values: Vec<&TypedExpr> = fields.iter().map(|(_, value)| value).collect();
                let mut out = Vec::new();
                for (state, values) in self.eval_all(state, &values)? {
                    let ordered = declared
                        .iter()
                        .map(|(wanted, _)| {
                            fields
                                .iter()
                                .position(|(name, _)| name == wanted)
                                .map(|index| values[index].clone())
                                .ok_or_else(|| {
                                    Unsupported::new(format!("field `{wanted}` is missing"))
                                })
                        })
                        .collect::<Modelled<_>>()?;
                    out.push((state, Value::Product(ordered)));
                }
                out
            }
            ExprKind::Tuple(items) => {
                let items: Vec<&TypedExpr> = items.iter().collect();
                self.eval_all(state, &items)?
                    .into_iter()
                    .map(|(state, values)| (state, Value::Product(values)))
                    .collect()
            }
            ExprKind::List(items) => {
                let Type::List(element, capacity) = resolve_struct_type(&expr.ty) else {
                    return Err(Unsupported::new("a list literal without a List type"));
                };
                let items: Vec<&TypedExpr> = items.iter().collect();
                let mut out = Vec::new();
                for (mut state, mut values) in self.eval_all(state, &items)? {
                    let len = i64::try_from(values.len())
                        .map_err(|_| Unsupported::new("list literal is too long"))?;
                    while values.len() < usize::from(capacity) {
                        values.push(placeholder(&mut self.arena, &element)?);
                    }
                    let list =
                        self.allocate(&mut state, (*element).clone(), Poly::int(len), values);
                    out.push((state, list));
                }
                out
            }
            ExprKind::JsonObject(entries) => {
                let items: Vec<&TypedExpr> = entries.iter().map(|(_, value)| value).collect();
                if entries.iter().any(|(key, _)| key.contains('\u{1f}')) {
                    // The separator of the symbol below: two objects could share it.
                    return Err(Unsupported::new("a JSON key with the character U+001F"));
                }
                let label = format!(
                    "json_object:{}",
                    entries
                        .iter()
                        .map(|(key, _)| key.as_str())
                        .collect::<Vec<_>>()
                        .join("\u{1f}")
                );
                let label = builtins::typed_label(&label, items.iter().copied());
                self.json(state, &label, &items)?
            }
            ExprKind::JsonArray(items) => {
                let items: Vec<&TypedExpr> = items.iter().collect();
                let label = builtins::typed_label("json_array", items.iter().copied());
                self.json(state, &label, &items)?
            }
            ExprKind::ListComprehension {
                expression,
                item,
                source,
                condition,
            } => self.list_comprehension(
                state,
                expression,
                item,
                source,
                condition.as_deref(),
                &expr.ty,
            )?,
            ExprKind::Index { .. } => {
                return Err(Unsupported::new("indexed reads are not modelled"));
            }
            ExprKind::Old(_)
            | ExprKind::SpecResult
            | ExprKind::Quantified { .. }
            | ExprKind::Spec { .. } => {
                return Err(Unsupported::new(
                    "a specification expression in executable code",
                ));
            }
        })
    }

    fn value_block(&mut self, state: State, block: &TypedBlock) -> Modelled<Outcomes> {
        self.arm(state, None, block)
    }

    /// A block inside an expression.
    fn arm(
        &mut self,
        mut state: State,
        binding: Option<(String, Value)>,
        block: &TypedBlock,
    ) -> Modelled<Outcomes> {
        let outer: BTreeSet<String> = state.locals.keys().cloned().collect();
        if let Some((name, value)) = binding {
            self.bind(&mut state, &name, value);
        }
        let mut out = self.block_from(state, block, 0)?;
        for (state, _) in &mut out {
            state.locals.retain(|name, _| outer.contains(name));
        }
        Ok(out)
    }

    fn arms(
        &mut self,
        state: State,
        value: &Value,
        arms: &[crate::semantic::TypedMatchArm],
    ) -> Modelled<Outcomes> {
        let Some((first, rest)) = arms.split_first() else {
            return Ok(Vec::new());
        };
        let (cond, binding) = self.pattern(&first.pattern, value)?;
        if rest.is_empty() {
            // Exhaustive: the last arm is the only remaining case.
            let mut state = state;
            state.path.push(cond);
            return self.arm(state, binding, &first.body);
        }
        self.choose(
            state,
            cond,
            |machine, state| machine.arm(state, binding, &first.body),
            |machine, state| machine.arms(state, value, rest),
        )
    }

    /// Condition and binding of a pattern.
    pub(super) fn pattern(
        &mut self,
        pattern: &TypedSumPattern,
        value: &Value,
    ) -> Modelled<(FormulaId, Option<(String, Value)>)> {
        let (cond, payload) = builtins::match_pattern(&mut self.arena, pattern, value)?;
        let binding = match (&pattern.pattern.binding, payload) {
            (Some(PatternBinding::Name(name)), Some(payload)) => Some((name.clone(), payload)),
            _ => None,
        };
        Ok((cond, binding))
    }

    /// The value an early `?` returns: the same failure in the function's return type.
    fn propagated(&mut self, value: &Value) -> Modelled<Value> {
        let ret = self
            .return_types
            .last()
            .cloned()
            .ok_or_else(|| Unsupported::new("propagation outside a function"))?;
        match (resolve_struct_type(&ret), value) {
            (Type::Option(inner), Value::Option { .. }) => Ok(Value::Option {
                some: self.arena.falsity(),
                payload: Box::new(placeholder(&mut self.arena, &inner)?),
            }),
            (Type::Result(inner, _), Value::Result { error, .. }) => Ok(Value::Result {
                ok: self.arena.falsity(),
                value: Box::new(placeholder(&mut self.arena, &inner)?),
                error: error.clone(),
            }),
            _ => Err(Unsupported::new("propagation into a different family")),
        }
    }

    /// Reading a durable scalar faults when a migration adds it and has not written it yet.
    fn present(&mut self, state: &State, durable: &str) {
        if self.migrating && !state.locals.contains_key(&written(durable)) {
            let title = format!("`{durable}` has been initialized");
            self.may_fault(state, ObligationKind::Presence, &title);
        }
    }

    fn read(&mut self, state: &State, name: &str, ty: &Type) -> Modelled<Value> {
        if let Some(value) = state.locals.get(name) {
            return Ok(value.clone());
        }
        let durable = state.durable_name(name);
        if let Some(value) = state.durable.scalars.get(&durable) {
            self.present(state, &durable);
            return Ok(value.clone());
        }
        // A whole durable struct whose fields are stored separately.
        if let Type::Struct { .. } | Type::Tuple(_) = resolve_struct_type(ty) {
            let prefix = format!("{durable}#");
            let mut fields: Vec<(usize, Value)> = state
                .durable
                .scalars
                .iter()
                .filter_map(|(name, value)| {
                    name.strip_prefix(&prefix)
                        .and_then(|rest| rest.parse::<usize>().ok())
                        .map(|index| (index, value.clone()))
                })
                .collect();
            if !fields.is_empty() {
                fields.sort_by_key(|(index, _)| *index);
                return Ok(Value::Product(
                    fields.into_iter().map(|(_, value)| value).collect(),
                ));
            }
        }
        Err(Unsupported::new(format!(
            "`{name}` of type `{}` is not a modelled value",
            type_name(ty)
        )))
    }

    // ----- arithmetic -----------------------------------------------------------------------

    /// A checked result stays in its domain.
    pub(super) fn domain(&mut self, state: &mut State, ty: &Type, result: &Poly, operation: &str) {
        let kind = match ty {
            Type::Int => Leaf::Int,
            Type::Decimal => Leaf::Decimal,
            Type::Quantity => Leaf::Quantity,
            _ => return,
        };
        if self.exact {
            let inside = self.in_domain(kind, result);
            let title = format!("{operation} stays in the `{}` domain", type_name(ty));
            self.condition(state, inside, Failure::Fault(title));
            return;
        }
        if kind == Leaf::Quantity {
            let nonnegative = self.arena.le(&Poly::zero(), result);
            self.fault(
                state,
                ObligationKind::Arithmetic,
                &format!("{operation} does not go below zero"),
                nonnegative,
                None,
            );
        }
        // For obligations use the range every scale-28 value fits; the fact that the operation
        // succeeded only gives the wider range of all admitted values.
        if self.level == Level::NoFaults {
            let limit = match kind {
                Leaf::Int => leaf_range(Leaf::Int),
                _ => Some((
                    Rational::from(-super::value::max_int()),
                    Rational::from(super::value::max_int()),
                )),
            };
            if let Some((low, high)) = limit {
                let low = self.arena.le(&Poly::constant(low), result);
                let high = self.arena.le(result, &Poly::constant(high));
                let inside = self.arena.and(vec![low, high]);
                self.pending.push(Pending {
                    kind: ObligationKind::Arithmetic,
                    title: format!("{operation} stays in the `{}` domain", type_name(ty)),
                    source: None,
                    assumptions: state.path.clone(),
                    goal: inside,
                    // Outside the range of every scale only the digits decide.
                    conclusive: kind == Leaf::Int,
                    iteration: None,
                });
            }
        }
        if let Some((low, high)) = leaf_range(kind) {
            let low = self.arena.le(&Poly::constant(low), result);
            let high = self.arena.le(result, &Poly::constant(high));
            state.path.extend([low, high]);
        }
    }

    /// Whether a number is a value of its type. Which numbers of more than 28 whole digits a
    /// `decimal` can hold depends on their scale; that part stays an unknown predicate of the
    /// number, except for constants.
    fn in_domain(&mut self, kind: Leaf, value: &Poly) -> FormulaId {
        let Some((low, high)) = leaf_range(kind) else {
            return self.arena.truth();
        };
        let mut parts = vec![
            self.arena.le(&Poly::constant(low), value),
            self.arena.le(value, &Poly::constant(high)),
        ];
        if matches!(kind, Leaf::Decimal | Leaf::Quantity) && !self.admitted(value) {
            let predicate = self.arena.predicate("representable");
            parts.push(self.arena.pred(predicate, vec![value.clone()]));
        }
        self.arena.and(parts)
    }

    /// Whether a number certainly has an exact representation: a constant that does, an argument,
    /// a stored value, or a choice between such.
    fn admitted(&self, value: &Poly) -> bool {
        if let Some(units) = value.as_constant() {
            return super::value::representable(units);
        }
        match value.as_term().map(|term| self.arena.term(term)) {
            Some(TermNode::Var { name, .. }) => {
                matches!(self.fresh.kind(name), Some(Leaf::Decimal | Leaf::Quantity))
            }
            Some(TermNode::Select { .. }) => true,
            Some(TermNode::Ite { then, els, .. }) => self.admitted(then) && self.admitted(els),
            _ => false,
        }
    }

    /// Units of a numeric value.
    pub(super) fn to_units(&self, ty: &Type, value: &Poly) -> Poly {
        match ty {
            Type::Int => value.scale(&units_per_one()),
            _ => value.clone(),
        }
    }

    /// An integer equal to an exact rational expression on every path that continues.
    fn exact(
        &mut self,
        state: &mut State,
        expression: Poly,
        kind: ObligationKind,
        title: &str,
    ) -> Poly {
        if self.arena.integer_valued(&expression) {
            return expression;
        }
        let result = self.determined("exact", core::slice::from_ref(&expression));
        let equal = self.arena.eq(&result, &expression);
        // Exactness needs divisibility, which the logic does not express.
        self.may_fault(state, kind, &format!("{title} is exact"));
        self.condition(state, equal, Failure::Fault(format!("{title} is exact")));
        result
    }

    /// An integer that its arguments determine.
    pub(super) fn determined(&mut self, label: &str, args: &[Poly]) -> Poly {
        if self.exact {
            let symbol = self.arena.function(label, super::value::SCALAR_SORT);
            return self.arena.app(symbol, args.to_vec());
        }
        let name = self.fresh.name(label);
        Poly::term(self.arena.var(&name, super::value::SCALAR_SORT))
    }

    pub(super) fn cast(
        &mut self,
        state: &mut State,
        from: &Type,
        to: &Type,
        value: &Value,
    ) -> Modelled<Value> {
        let poly = value.scalar()?.clone();
        Ok(Value::Scalar(match (from, to) {
            (Type::Int, Type::Decimal | Type::Quantity) => {
                let units = self.to_units(from, &poly);
                if *to == Type::Quantity {
                    self.domain(state, to, &units, "conversion");
                }
                units
            }
            (Type::Quantity, Type::Decimal) => poly,
            (Type::Decimal, Type::Quantity) => {
                self.domain(state, to, &poly, "conversion");
                poly
            }
            (Type::Decimal | Type::Quantity, Type::Int) => {
                let scale = units_per_one().recip().unwrap_or_else(Rational::one);
                self.exact(
                    state,
                    poly.scale(&scale),
                    ObligationKind::Division,
                    "conversion to int",
                )
            }
            (a, b) if a == b => poly,
            (a, b) => {
                return Err(Unsupported::new(format!(
                    "conversion from `{}` to `{}`",
                    type_name(a),
                    type_name(b)
                )));
            }
        }))
    }

    fn binary(
        &mut self,
        state: State,
        op: BinaryOp,
        left: &TypedExpr,
        right: &TypedExpr,
        ty: &Type,
    ) -> Modelled<Outcomes> {
        if matches!(op, BinaryOp::And | BinaryOp::Or) {
            let mut out = Vec::new();
            for (state, value) in self.eval(state, left)? {
                let cond = value.boolean()?;
                let short = Value::Bool(self.arena.boolean(op == BinaryOp::Or));
                if op == BinaryOp::And {
                    out.extend(self.choose(
                        state,
                        cond,
                        |machine, state| machine.eval(state, right),
                        |_, state| Ok(vec![(state, short)]),
                    )?);
                } else {
                    out.extend(self.choose(
                        state,
                        cond,
                        |_, state| Ok(vec![(state, short)]),
                        |machine, state| machine.eval(state, right),
                    )?);
                }
            }
            return Ok(out);
        }
        let mut out = Vec::new();
        for (mut state, values) in self.eval_all(state, &[left, right])? {
            let (a, b) = (&values[0], &values[1]);
            let value = match op {
                BinaryOp::Eq | BinaryOp::Ne => {
                    // Equality compares the active contents of lists.
                    let (a, b) = (lists::contents(&state, a)?, lists::contents(&state, b)?);
                    let same = Value::equal(&mut self.arena, &a, &b)?;
                    Value::Bool(if op == BinaryOp::Eq {
                        same
                    } else {
                        self.arena.not(same)
                    })
                }
                BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge => {
                    let (a, b) = (a.scalar()?, b.scalar()?);
                    Value::Bool(match op {
                        BinaryOp::Lt => self.arena.lt(a, b),
                        BinaryOp::Le => self.arena.le(a, b),
                        BinaryOp::Gt => self.arena.lt(b, a),
                        _ => self.arena.le(b, a),
                    })
                }
                BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Mod => {
                    let (a, b) = (a.scalar()?.clone(), b.scalar()?.clone());
                    Value::Scalar(self.arithmetic(
                        &mut state,
                        op,
                        (&left.ty, a),
                        (&right.ty, b),
                        ty,
                    )?)
                }
                BinaryOp::And | BinaryOp::Or => continue,
            };
            out.push((state, value));
        }
        Ok(out)
    }

    pub(super) fn arithmetic(
        &mut self,
        state: &mut State,
        op: BinaryOp,
        (left_ty, a): (&Type, Poly),
        (_, b): (&Type, Poly),
        ty: &Type,
    ) -> Modelled<Poly> {
        let per_one = units_per_one();
        let inverse = per_one.recip().unwrap_or_else(Rational::one);
        Ok(match op {
            BinaryOp::Add => {
                let result = a.add(&b);
                self.domain(state, ty, &result, "addition");
                result
            }
            BinaryOp::Sub => {
                let result = a.sub(&b);
                self.domain(state, ty, &result, "subtraction");
                result
            }
            BinaryOp::Mul => {
                let product = a.mul(&b);
                let result = if *ty == Type::Int {
                    product
                } else {
                    self.exact(
                        state,
                        product.scale(&inverse),
                        ObligationKind::Arithmetic,
                        "multiplication",
                    )
                };
                self.domain(state, ty, &result, "multiplication");
                result
            }
            BinaryOp::Div | BinaryOp::Mod => {
                let zero = self.arena.eq_zero(&b);
                let nonzero = self.arena.not(zero);
                self.fault(
                    state,
                    ObligationKind::Division,
                    "the divisor is not zero",
                    nonzero,
                    None,
                );
                if *left_ty == Type::Int {
                    let term = if op == BinaryOp::Div {
                        self.arena.div(a.clone(), b.clone())
                    } else {
                        self.arena.rem(a.clone(), b.clone())
                    };
                    let result = Poly::term(term);
                    // Quotient and remainder are one operation: the remainder of the smallest
                    // `int` by -1 faults with its quotient.
                    let quotient = Poly::term(self.arena.div(a, b));
                    self.domain(state, ty, &quotient, "division");
                    result
                } else if op == BinaryOp::Div {
                    // r * b = a * 10^28, exactly.
                    let result = self.determined("quotient", &[a.clone(), b.clone()]);
                    let equal = self.arena.eq(&result.mul(&b), &a.scale(&per_one));
                    self.may_fault(state, ObligationKind::Division, "the quotient is exact");
                    self.condition(
                        state,
                        equal,
                        Failure::Fault("the quotient is exact".to_owned()),
                    );
                    self.domain(state, ty, &result, "division");
                    result
                } else {
                    return Err(Unsupported::new("a decimal remainder"));
                }
            }
            _ => return Err(Unsupported::new("not an arithmetic operator")),
        })
    }

    // ----- calls ----------------------------------------------------------------------------

    fn call(
        &mut self,
        state: State,
        target: &CallTarget,
        args: &[TypedExpr],
        order: &[usize],
        expr: &TypedExpr,
    ) -> Modelled<Outcomes> {
        match target {
            CallTarget::User(name) => self.user_call(state, name, args, order),
            CallTarget::Contract(method) if self.exact => {
                let signature = builtins::call_signature(method)
                    .ok_or_else(|| Unsupported::new("a nested call outside the flat ABI"))?;
                if expr.ty != signature.result
                    || args.len() != signature.arguments.len() + 1
                    || args[1..]
                        .iter()
                        .zip(&signature.arguments)
                        .any(|(arg, ty)| &arg.ty != ty)
                {
                    return Err(Unsupported::new("a nested call with a different signature"));
                }
                let ordered: Vec<_> = order.iter().map(|i| &args[*i]).collect();
                let mut out = Vec::new();
                for (mut state, values) in self.eval_all(state, &ordered)? {
                    // Evaluate named expressions in source order, then compare
                    // the table in declared parameter order, receiver first.
                    let mut slots = vec![Value::Unit; args.len()];
                    for (&slot, value) in order.iter().zip(values) {
                        slots[slot] = value;
                    }
                    slots[0].scalar()?;
                    let value = builtins::nested_call(self, &mut state, &signature, &slots)?;
                    out.push((state, value));
                }
                Ok(out)
            }
            CallTarget::Contract(method) => {
                let ordered: Vec<&TypedExpr> = order.iter().map(|index| &args[*index]).collect();
                let view = builtins::is_view_method(method);
                let mut out = Vec::new();
                let mut arguments = Vec::new();
                let mut priors = Vec::new();
                for (mut state, values) in self.eval_all(state, &ordered)? {
                    priors.push(state.durable.ledger.clone());
                    if !view {
                        state.durable.ledger =
                            Ledger::unrestricted(&mut self.arena, &mut self.fresh);
                    }
                    let value = self.unknown(&mut state, &expr.ty, "contract_result")?;
                    out.push((state, value));
                    arguments.push(values);
                }
                self.callee_clauses(out, method, order, &arguments, &priors)
            }
            CallTarget::Intrinsic(intrinsic) => {
                self.intrinsic(state, *intrinsic, args, order, expr)
            }
            CallTarget::Builtin(builtin) => self.builtin(state, *builtin, args, order, expr),
        }
    }

    /// An arbitrary admitted value.
    pub(super) fn unknown(&mut self, state: &mut State, ty: &Type, hint: &str) -> Modelled<Value> {
        if self.exact {
            return Err(Unsupported::new(format!(
                "the result of `{hint}` is not determined by the model"
            )));
        }
        let mut facts = Vec::new();
        let value = fresh_value(&mut self.arena, &mut self.fresh, ty, hint, &mut facts)?;
        state.path.extend(facts);
        // A decoded result has lists of its own.
        self.materialize(state, ty, value)
    }

    /// A deterministic function of its arguments about which nothing else is known.
    pub(super) fn opaque_call(
        &mut self,
        state: State,
        label: &str,
        args: &[&TypedExpr],
        ty: &Type,
    ) -> Modelled<Outcomes> {
        let mut out = Vec::new();
        for (mut state, values) in self.eval_all(state, args)? {
            let value = self.opaque(&mut state, label, &values, ty)?;
            out.push((state, value));
        }
        Ok(out)
    }

    fn json(&mut self, state: State, label: &str, items: &[&TypedExpr]) -> Modelled<Outcomes> {
        let mut out = Vec::new();
        for (mut state, values) in self.eval_all(state, items)? {
            let value = builtins::json(self, &mut state, label, &values)?;
            out.push((state, value));
        }
        Ok(out)
    }

    pub(super) fn opaque(
        &mut self,
        state: &mut State,
        label: &str,
        values: &[Value],
        ty: &Type,
    ) -> Modelled<Value> {
        let mut leaves = Vec::new();
        for value in values {
            // A function of a list is one of its contents.
            let leaved = Self::contents(state, value)
                .and_then(|contents| contents.leaves(&mut self.arena, &mut leaves));
            if leaved.is_err() {
                return self.unknown(state, ty, label);
            }
        }
        let mut facts = Vec::new();
        let mut index = 0_usize;
        let value = super::value::Shaper {
            arena: &mut self.arena,
            facts: &mut facts,
        }
        .build(ty, &mut |arena, _| {
            let symbol = arena.function(
                &format!("{label}.{index}/{}", leaves.len()),
                super::value::SCALAR_SORT,
            );
            index += 1;
            arena.app(symbol, leaves.clone())
        })?;
        state.path.extend(facts);
        self.materialize(state, ty, value)
    }

    fn user_call(
        &mut self,
        state: State,
        name: &str,
        args: &[TypedExpr],
        order: &[usize],
    ) -> Modelled<Outcomes> {
        let Some(function) = self.function(name) else {
            return Err(Unsupported::new(format!(
                "`{name}` has no body in this unit"
            )));
        };
        if self.call_depth >= MAX_CALL_DEPTH {
            return Err(Unsupported::new("private calls are nested too deeply"));
        }
        // State handles are passed by name; everything else by value in source order.
        let mut handles = BTreeMap::new();
        let mut value_slots = Vec::new();
        for index in order {
            let param = function
                .param_types
                .get(*index)
                .ok_or_else(|| Unsupported::new("argument count"))?;
            if param.is_state {
                let handle = typed_state_handle_name(&args[*index])
                    .ok_or_else(|| Unsupported::new("a computed state handle"))?;
                handles.insert(param.name.clone(), state.durable_name(&handle));
            } else {
                value_slots.push(*index);
            }
        }
        let exprs: Vec<&TypedExpr> = value_slots.iter().map(|index| &args[*index]).collect();
        let mut out = Vec::new();
        for (state, values) in self.eval_all(state, &exprs)? {
            let mut locals = BTreeMap::new();
            for (slot, value) in value_slots.iter().zip(values) {
                locals.insert(function.param_types[*slot].name.clone(), value);
            }
            if self
                .private
                .as_ref()
                .is_some_and(|inv| inv.helper.name == name)
            {
                // Argument evaluation above follows source order. The key
                // follows the ABI, including calls with reordered labels.
                let inputs = function
                    .param_types
                    .iter()
                    .map(|p| {
                        locals
                            .get(&p.name)
                            .cloned()
                            .ok_or_else(|| Unsupported::new("missing private argument"))
                    })
                    .collect::<Modelled<Vec<_>>>()?;
                let mut state = state;
                let result = self.source_private(&mut state, &inputs)?;
                out.push((state, result));
                continue;
            }
            let saved_locals = state.locals.clone();
            let saved_handles = state.handles.clone();
            let mut inner = state;
            inner.locals = locals;
            inner.handles.clone_from(&handles);
            // A callee without its own fault obligations is unfolded when the caller needs them.
            let specified = (!function.spec.requires.is_empty()
                || !function.spec.ensures.is_empty())
                && !self.exact
                && (self.level == Level::Contracts || (function.spec.verified && !self.migrating));
            let outcomes = if specified {
                self.contract_call(inner, function)?
            } else {
                if !self.exact {
                    self.preconditions(&mut inner, function)?;
                }
                self.unfold(inner, function)?
            };
            for (mut state, value) in outcomes {
                state.locals = saved_locals.clone();
                state.handles = saved_handles.clone();
                out.push((state, value));
            }
        }
        Self::limit(out)
    }

    /// Execute a private function's body at the call.
    fn unfold(&mut self, state: State, function: &'p TypedFunction) -> Modelled<Outcomes> {
        // `old` in the body is the callee's entry state, as where the callee is verified.
        let caller_entry = self.entry.replace(state.clone());
        let result = self.unfold_inner(state, function);
        self.entry = caller_entry;
        result
    }

    fn unfold_inner(&mut self, state: State, function: &'p TypedFunction) -> Modelled<Outcomes> {
        self.call_depth += 1;
        self.returns.push(Vec::new());
        self.return_types
            .push(function.ret_ty.clone().unwrap_or(Type::Unit));
        let tail = self.block_from(state, &function.body, 0);
        self.return_types.pop();
        let mut outcomes = self.returns.pop().unwrap_or_default();
        self.call_depth -= 1;
        outcomes.extend(tail?);
        // A private scalar selector can return early from one arm and
        // fall through the other. Collapse exactly complementary final
        // decisions only when *all* remaining state agrees, including
        // commit conditions and pending effects. Fault checks already
        // carry their own prefixes and are not combined here.
        if self.exact
            && let [(a, Value::Scalar(x)), (b, Value::Scalar(y))] = outcomes.as_slice()
            && let (Some((&yes, left)), Some((&no, right))) =
                (a.path.split_last(), b.path.split_last())
            && self.arena.not(yes) == no
            && left == right
        {
            let mut a = a.clone();
            let mut b = b.clone();
            a.path.pop();
            b.path.pop();
            if a == b {
                let selected = self.arena.ite(yes, x.clone(), y.clone());
                return Ok(vec![(a, Value::Scalar(selected))]);
            }
        }
        if self.exact && self.join_exits && outcomes.len() <= 32 {
            self.join_private_exits(&mut outcomes);
        }
        Self::limit(outcomes)
    }

    /// Replace disjoint outcomes by their guarded union. A common prefix
    /// alone is insufficient: the first different facts must be opposites.
    /// Suffix constraints still apply on their own arms, and fault checks
    /// retain their original prefixes. Prefer the last (deepest) exits.
    fn join_private_exits(&mut self, outcomes: &mut Outcomes) {
        'again: while outcomes.len() > 1 {
            // Return order need not follow nesting order. A shallow join
            // can hide the shared guard of two exits with different queues.
            let deepest = if self.join_effects && !self.private_lists {
                outcomes
                    .iter()
                    .enumerate()
                    .flat_map(|(i, (a, _))| outcomes[i + 1..].iter().map(move |(b, _)| (a, b)))
                    .filter_map(|(a, b)| {
                        let pos = a.path.iter().zip(&b.path).position(|(p, q)| p != q)?;
                        (self.arena.not(a.path[pos]) == b.path[pos]).then_some(pos)
                    })
                    .max()
                    .unwrap_or(0)
            } else {
                0
            };
            for i in (0..outcomes.len() - 1).rev() {
                let (a, x) = &outcomes[i];
                for j in (i + 1..outcomes.len()).rev() {
                    let (b, y) = &outcomes[j];
                    let Some(pos) = a.path.iter().zip(&b.path).position(|(p, q)| p != q) else {
                        continue;
                    };
                    let guard = a.path[pos];
                    if pos < deepest
                        || self.arena.not(guard) != b.path[pos]
                        || (self.guarded_returns
                            && !matches!(x, Value::Unit)
                            && a.durable != b.durable)
                        || a.handles != b.handles
                    {
                        continue;
                    }
                    let ledger_differs = a.durable.ledger != b.durable.ledger;
                    if !self.join_effects && (a.commit != b.commit || ledger_differs) {
                        self.split_ledger |= ledger_differs;
                        continue;
                    }
                    // Commit predicates are distinct from the path. Only
                    // their identical prefix may remain unconditional.
                    let common = a
                        .commit
                        .iter()
                        .zip(&b.commit)
                        .take_while(|(p, q)| p == q)
                        .count();
                    if let Ok(value) = Value::ite(&mut self.arena, guard, x, y)
                        && let Ok(state) = State::merge(&mut self.arena, guard, (pos, common), a, b)
                    {
                        outcomes.remove(j);
                        outcomes[i] = (state, value);
                        continue 'again;
                    }
                }
            }
            break;
        }
    }

    /// Use a private function through its clauses.
    fn contract_call(&mut self, state: State, function: &'p TypedFunction) -> Modelled<Outcomes> {
        let caller_entry = self.entry.replace(state.clone());
        let result = self.contract_call_inner(state, function);
        self.entry = caller_entry;
        result
    }

    /// The caller proves what a private callee requires.
    fn preconditions(&mut self, state: &mut State, function: &'p TypedFunction) -> Modelled<()> {
        for clause in &function.spec.requires {
            let entry = state.clone();
            let mut context = SpecContext::new(&entry, &entry, None);
            let goal = self.spec(&clause.condition, &mut context)?.boolean()?;
            let mut assumptions = state.path.clone();
            assumptions.extend(context.into_facts());
            self.pending.push(Pending {
                kind: ObligationKind::Precondition,
                title: format!("{}: {}", function.name, clause.text),
                source: clause.source,
                assumptions,
                goal,
                conclusive: true,
                iteration: None,
            });
            state.path.push(goal);
        }
        Ok(())
    }

    fn contract_call_inner(
        &mut self,
        mut state: State,
        function: &'p TypedFunction,
    ) -> Modelled<Outcomes> {
        self.preconditions(&mut state, function)?;
        let before = state.clone();
        let mark = self.fresh.mark();
        if self.effectful.contains(&function.name) {
            let mut facts = Vec::new();
            state.durable = Durable::arbitrary(
                &mut self.arena,
                &mut self.fresh,
                self.program,
                &mut facts,
                Ledger::unrestricted,
            )?;
            state.durable.ledger = if self.storage_only.contains(&function.name) {
                // Keep the caller's projected ledger, including all earlier queued operations.
                before.durable.ledger.clone()
            } else {
                // The callee's effects can leave the projected ledger below zero.
                Ledger::unrestricted(&mut self.arena, &mut self.fresh)
            };
            self.post_state_facts.extend(facts.iter().copied());
            state.path.extend(facts);
        }
        // The callee reaches only the lists its arguments reach.
        let reached = self.changeable_lists(&state, None);
        if self.list_mutators.contains(&function.name) {
            self.forget_lists(&mut state, &reached)?;
        }
        let ret = function.ret_ty.clone().unwrap_or(Type::Unit);
        if lists::contains_list(&ret) && !reached.is_empty() {
            return Err(Unsupported::new(format!(
                "`{}` returns a List and receives one; whether it returns a list it received is not \
                 stated by its clauses",
                function.name
            )));
        }
        let value = self.unknown(&mut state, &ret, &function.name)?;
        self.fresh.abstracted_since(mark);
        for clause in &function.spec.ensures {
            let mut context = SpecContext::new(&state, &before, Some(&value));
            context.assuming(&clause.condition);
            let formula = self.spec(&clause.condition, &mut context)?.boolean()?;
            let mut parts = context.into_facts();
            parts.push(formula);
            let fact = self.arena.and(parts);
            if self.effectful.contains(&function.name) {
                state.commit.push(fact);
            } else {
                state.path.push(fact);
            }
        }
        Ok(vec![(state, value)])
    }

    fn intrinsic(
        &mut self,
        state: State,
        intrinsic: CompilerIntrinsic,
        args: &[TypedExpr],
        order: &[usize],
        expr: &TypedExpr,
    ) -> Modelled<Outcomes> {
        use CompilerIntrinsic as I;
        match intrinsic {
            I::Expect | I::OptionOkOr | I::ResultOrErr => {
                let mut out = Vec::new();
                for (state, value) in self.eval(state, &args[0])? {
                    let (cond, payload) = match &value {
                        Value::Option { some, payload } => (*some, (**payload).clone()),
                        Value::Result { ok, value, .. } => (*ok, (**value).clone()),
                        _ => return Err(Unsupported::new("a sum operation on a non-sum value")),
                    };
                    if intrinsic == I::Expect {
                        // The failing branch rejects the invocation.
                        let mut state = state;
                        let failure = self.late_rejection(&state, cond, args.get(1))?;
                        self.condition(&mut state, cond, failure);
                        if cond != self.arena.falsity() {
                            out.push((state, payload));
                        }
                        continue;
                    }
                    let Type::Result(_, error_ty) = resolve_struct_type(&expr.ty) else {
                        return Err(Unsupported::new("a Result bridge without a Result type"));
                    };
                    let inactive = placeholder(&mut self.arena, &error_ty)?;
                    let truth = self.arena.truth();
                    let falsity = self.arena.falsity();
                    let success = Value::Result {
                        ok: truth,
                        value: Box::new(payload.clone()),
                        error: Box::new(inactive),
                    };
                    out.extend(self.choose(
                        state,
                        cond,
                        |_, state| Ok(vec![(state, success)]),
                        |machine, state| {
                            Ok(machine
                                .eval(state, &args[1])?
                                .into_iter()
                                .map(|(state, error)| {
                                    (
                                        state,
                                        Value::Result {
                                            ok: falsity,
                                            value: Box::new(payload.clone()),
                                            error: Box::new(error),
                                        },
                                    )
                                })
                                .collect())
                        },
                    )?);
                }
                Ok(out)
            }
            I::UnwrapOr | I::UnwrapErrOr => {
                // The fallback is evaluated eagerly.
                let mut out = Vec::new();
                for (state, values) in self.eval_all(state, &[&args[0], &args[1]])? {
                    let (cond, payload) = match (&values[0], intrinsic) {
                        (Value::Option { some, payload }, I::UnwrapOr) => {
                            (*some, (**payload).clone())
                        }
                        (Value::Result { ok, value, .. }, I::UnwrapOr) => (*ok, (**value).clone()),
                        (Value::Result { ok, error, .. }, I::UnwrapErrOr) => {
                            (self.arena.not(*ok), (**error).clone())
                        }
                        _ => return Err(Unsupported::new("an unwrap of a non-sum value")),
                    };
                    let value = match self.known(&state.path, cond) {
                        Some(true) => payload,
                        Some(false) => values[1].clone(),
                        None => match Value::ite(&mut self.arena, cond, &payload, &values[1]) {
                            Ok(value) => value,
                            Err(_) => {
                                // Different List handles: one outcome per case.
                                let mut present = state.clone();
                                present.path.push(cond);
                                out.push((present, payload));
                                let mut absent = state;
                                let negated = self.arena.not(cond);
                                absent.path.push(negated);
                                out.push((absent, values[1].clone()));
                                continue;
                            }
                        },
                    };
                    out.push((state, value));
                }
                Ok(out)
            }
            I::IsSome | I::IsOk | I::IsNone | I::IsErr => {
                let mut out = Vec::new();
                for (state, value) in self.eval(state, &args[0])? {
                    let cond = match &value {
                        Value::Option { some, .. } => *some,
                        Value::Result { ok, .. } => *ok,
                        _ => return Err(Unsupported::new("a tag test on a non-sum value")),
                    };
                    let cond = if matches!(intrinsic, I::IsNone | I::IsErr) {
                        self.arena.not(cond)
                    } else {
                        cond
                    };
                    out.push((state, Value::Bool(cond)));
                }
                Ok(out)
            }
            I::StateMapGet => {
                let name = typed_state_handle_name(&args[0])
                    .ok_or_else(|| Unsupported::new("a computed StateMap"))?;
                let mut out = Vec::new();
                for (mut state, key) in self.eval(state, &args[1])? {
                    let mut parts = Vec::new();
                    key.key(&mut self.arena, &mut parts)?;
                    let mut facts = Vec::new();
                    let (some, payload) =
                        state.map(&name)?.get(&mut self.arena, &parts, &mut facts)?;
                    state.path.extend(facts);
                    // A read has lists of its own.
                    let ty = state.map(&name)?.value.clone();
                    let payload = self.materialize(&mut state, &ty, payload)?;
                    out.push((
                        state,
                        Value::Option {
                            some,
                            payload: Box::new(payload),
                        },
                    ));
                }
                Ok(out)
            }
            I::EmitEvent if self.exact => {
                let mut out = Vec::new();
                for (mut state, values) in self.eval_declared(state, args, order)? {
                    let mut leaves = Vec::new();
                    for value in &values {
                        // An event holds the contents of its lists.
                        Self::contents(&state, value)?.leaves(&mut self.arena, &mut leaves)?;
                    }
                    state
                        .durable
                        .ledger
                        .queue(&mut self.arena, "event", &leaves);
                    out.push((state, Value::Unit));
                }
                Ok(out)
            }
            I::EmitEvent => {
                let exprs: Vec<&TypedExpr> = order.iter().map(|index| &args[*index]).collect();
                Ok(self
                    .eval_all(state, &exprs)?
                    .into_iter()
                    .map(|(state, _)| (state, Value::Unit))
                    .collect())
            }
            // The receiver is its address. The authenticated call binding
            // carries the type and ordinal independently of the address.
            I::ContractAt if self.exact && args.len() == 1 => self.eval(state, &args[0]),
            I::ContractAt => {
                let exprs: Vec<&TypedExpr> = args.iter().collect();
                self.opaque_call(state, "contract_at", &exprs, &expr.ty)
            }
            I::ListLen
            | I::ListGet
            | I::ListContains
            | I::ListWiden
            | I::ListTake
            | I::ListEnumerate
            | I::ListSet
            | I::ListPush
            | I::ListTrySet
            | I::ListTryPush
            | I::ListPop => self.list_intrinsic(state, intrinsic, args, expr),
            I::StatePage | I::StateTake if self.exact => {
                // The host's page of the map's positions, the continuation and the limit
                // (`exec/pages.rs`); the bytecode reads the same one.
                let name = typed_state_handle_name(&args[0])
                    .ok_or_else(|| Unsupported::new("a scan of a computed StateMap"))?;
                let take = intrinsic == I::StateTake;
                let mut out = Vec::new();
                for (state, values) in self.eval_all(state, &[&args[1], &args[2]])? {
                    let Value::Option { some, payload } = &values[0] else {
                        return Err(Unsupported::new(
                            "a page continuation that is not an Option",
                        ));
                    };
                    let limit = values[1]
                        .scalar()?
                        .as_constant()
                        .filter(|limit| limit.is_integer())
                        .and_then(|limit| u8::try_from(limit.numer()).ok())
                        .ok_or_else(|| Unsupported::new("a page limit that is not constant"))?;
                    let cursor = payload.scalar().ok().cloned();
                    let ty = &expr.ty;
                    out.extend(self.choose(
                        state,
                        *some,
                        |machine, mut state| {
                            let cursor = cursor.as_ref().ok_or_else(|| {
                                Unsupported::new("a page continuation that is not a cursor")
                            })?;
                            let page =
                                machine.page(&mut state, &name, (Some(cursor), limit), take, ty)?;
                            Ok(vec![(state, page)])
                        },
                        |machine, mut state| {
                            let page = machine.page(&mut state, &name, (None, limit), take, ty)?;
                            Ok(vec![(state, page)])
                        },
                    )?);
                }
                Ok(out)
            }
            I::StatePage | I::StateTake => {
                // A bounded scan returns some of the current entries; which ones and in which
                // order are not modelled, except that a page from the first key without a
                // continuation holds all of them.
                let mut out = Vec::new();
                for (mut state, values) in self.eval_all(state, &[&args[1], &args[2]])? {
                    let mark = self.fresh.mark();
                    let value = self.unknown(&mut state, &expr.ty, "page")?;
                    self.fresh.abstracted_since(mark);
                    let limit = values[1].scalar()?.clone();
                    let take = intrinsic == I::StateTake;
                    self.page_said(&mut state, &args[0], (&values[0], &limit), &value, take)?;
                    out.push((state, value));
                }
                Ok(out)
            }
            I::DecimalMulDivRound
            | I::QuantityMulDivRound
            | I::DecimalDivRound
            | I::QuantityDivRound
            | I::QuantityRatioRound
            | I::DecimalToIntTrunc
            | I::DecimalToIntRound => {
                let mut out = Vec::new();
                for (mut state, values) in self.eval_declared(state, args, order)? {
                    let value = builtins::rounded(self, &mut state, intrinsic, &values, &expr.ty)?;
                    out.push((state, value));
                }
                Ok(out)
            }
        }
    }

    /// Evaluate arguments in evaluation order; the values are in declaration order.
    fn eval_declared(
        &mut self,
        state: State,
        args: &[TypedExpr],
        order: &[usize],
    ) -> Modelled<Vec<(State, Vec<Value>)>> {
        let exprs: Vec<&TypedExpr> = order.iter().map(|index| &args[*index]).collect();
        Ok(self
            .eval_all(state, &exprs)?
            .into_iter()
            .map(|(state, values)| {
                let mut declared = vec![Value::Unit; args.len()];
                for (index, value) in order.iter().zip(values) {
                    declared[*index] = value;
                }
                (state, declared)
            })
            .collect())
    }

    /// Rejection whose error is evaluated only when the condition fails.
    fn late_rejection(
        &mut self,
        state: &State,
        condition: FormulaId,
        error: Option<&TypedExpr>,
    ) -> Modelled<Failure> {
        let Some(error) = error.filter(|_| condition != self.arena.truth()) else {
            return Ok(Failure::Reject {
                identity: None,
                code: None,
            });
        };
        // The error can also leave the function early, or fault.
        let mut failed = state.clone();
        failed.path.push(self.arena.not(condition));
        let outcomes = self.eval(failed, error)?;
        let code = match outcomes.as_slice() {
            [(_, value)] => value.scalar().ok().cloned(),
            _ => None,
        };
        Ok(Failure::Reject {
            identity: error_identity(error),
            code,
        })
    }

    fn builtin(
        &mut self,
        state: State,
        builtin: Builtin,
        args: &[TypedExpr],
        order: &[usize],
        expr: &TypedExpr,
    ) -> Modelled<Outcomes> {
        match builtin {
            Builtin::Require => {
                // The error expression is evaluated even when the condition holds.
                let mut out = Vec::new();
                for (mut state, values) in self.eval_declared(state, args, order)? {
                    let cond = values
                        .first()
                        .ok_or_else(|| Unsupported::new("`require` without a condition"))?
                        .boolean()?;
                    let failure = Failure::Reject {
                        identity: args.get(1).and_then(error_identity),
                        code: values.get(1).and_then(|error| error.scalar().ok()).cloned(),
                    };
                    self.condition(&mut state, cond, failure);
                    if cond != self.arena.falsity() {
                        out.push((state, Value::Unit));
                    }
                }
                Ok(out)
            }
            Builtin::Contains => {
                let name = typed_state_handle_name(&args[0])
                    .ok_or_else(|| Unsupported::new("a computed StateMap"))?;
                let mut out = Vec::new();
                for (mut state, key) in self.eval(state, &args[1])? {
                    let mut parts = Vec::new();
                    key.key(&mut self.arena, &mut parts)?;
                    let mut facts = Vec::new();
                    let present = state
                        .map(&name)?
                        .contains(&mut self.arena, &parts, &mut facts);
                    state.path.extend(facts);
                    out.push((state, Value::Bool(present)));
                }
                Ok(out)
            }
            Builtin::GetOrInsert => {
                let name = typed_state_handle_name(&args[0])
                    .ok_or_else(|| Unsupported::new("a computed StateMap"))?;
                let mut out = Vec::new();
                for (mut state, key) in self.eval(state, &args[1])? {
                    let mut parts = Vec::new();
                    key.key(&mut self.arena, &mut parts)?;
                    let mut facts = Vec::new();
                    let (present, value) =
                        state.map(&name)?.get(&mut self.arena, &parts, &mut facts)?;
                    state.path.extend(facts);
                    let ty = state.map(&name)?.value.clone();
                    let value = self.materialize(&mut state, &ty, value)?;
                    out.extend(self.choose(
                        state,
                        present,
                        |_, state| Ok(vec![(state, value)]),
                        |machine, state| {
                            let mut out = Vec::new();
                            for (mut state, value) in machine.eval(state, &args[2])? {
                                let stored = Self::contents(&state, &value)?;
                                let updated =
                                    state.map(&name)?.set(&mut machine.arena, &parts, &stored)?;
                                let durable = state.durable_name(&name);
                                state.durable.maps.insert(durable, updated);
                                out.push((state, value));
                            }
                            Ok(out)
                        },
                    )?);
                }
                Ok(out)
            }
            Builtin::StateMapRemove => {
                let name = typed_state_handle_name(&args[0])
                    .ok_or_else(|| Unsupported::new("a computed StateMap"))?;
                let mut out = Vec::new();
                for (mut state, key) in self.eval(state, &args[1])? {
                    let mut parts = Vec::new();
                    key.key(&mut self.arena, &mut parts)?;
                    let mut facts = Vec::new();
                    let map = state.map(&name)?.clone();
                    let (some, payload) = map.get(&mut self.arena, &parts, &mut facts)?;
                    state.path.extend(facts);
                    // An absent key already has zero presence and zero
                    // payload. Keep the original map as well as its scan
                    // positions when the current path decides absence.
                    let removed = match self.known(&state.path, some) {
                        Some(false) => map.clone(),
                        Some(true) => map.remove(&mut self.arena, &parts),
                        // The compiler issues a delete only on membership.
                        // Select the entire map, including the scan position,
                        // so later reads see precisely that branch's state.
                        None if self.exact => {
                            let removed = map.remove(&mut self.arena, &parts);
                            super::state::SymMap::ite(&mut self.arena, some, &removed, &map)
                        }
                        None => {
                            let mut removed = map.remove(&mut self.arena, &parts);
                            removed.positions =
                                self.arena
                                    .ite(some, removed.positions, map.positions.clone());
                            removed
                        }
                    };
                    let durable = state.durable_name(&name);
                    state.durable.maps.insert(durable, removed);
                    let payload = self.materialize(&mut state, &map.value, payload)?;
                    out.push((
                        state,
                        Value::Option {
                            some,
                            payload: Box::new(payload),
                        },
                    ));
                }
                Ok(out)
            }
            _ => {
                let mut out = Vec::new();
                for (state, declared) in self.eval_declared(state, args, order)? {
                    out.push(builtins::apply(
                        self, state, builtin, args, &declared, expr,
                    )?);
                }
                Ok(out)
            }
        }
    }
}

/// Marker of a durable scalar the executing block has written; no source name contains a space.
fn written(durable: &str) -> String {
    format!("written {durable}")
}

/// Truth of a formula under path facts, if they decide it.
pub(super) fn decided(arena: &Arena, path: &[FormulaId], formula: FormulaId) -> Option<bool> {
    decide_path(arena, path, formula, false)
}

fn decide_path(
    arena: &Arena,
    path: &[FormulaId],
    formula: FormulaId,
    chains: bool,
) -> Option<bool> {
    let mut decisions = Decisions::new();
    let mut pending: Vec<FormulaId> = path.to_vec();
    while let Some(fact) = pending.pop() {
        if fact == formula {
            return Some(true);
        }
        match arena.formula(fact) {
            FormulaNode::And(parts) => {
                pending.extend(parts.iter().copied());
                // ite(g, b, false) is (¬g ∨ b) ∧ g. After deciding g,
                // short-circuit evaluation may ask for b alone. Both
                // premises must be present in this very conjunction.
                // Longer chains flatten the guard into the remaining
                // conjuncts. Demand the exact suffix, never just a common
                // term. All premises are from this single positive fact.
                if chains || parts.len() == 2 {
                    for (i, clause) in parts.iter().enumerate() {
                        if let FormulaNode::Or(terms) = arena.formula(*clause)
                            && let [negative, consequent] = terms.as_slice()
                            && let FormulaNode::Not(guard) = arena.formula(*negative)
                            && (parts[i + 1..] == [*guard]
                                || (chains
                                    && matches!(arena.formula(*guard), FormulaNode::And(rest) if **rest == parts[i+1..])))
                        {
                            pending.push(*consequent);
                        }
                    }
                }
            }
            FormulaNode::Not(inner) if *inner == formula => return Some(false),
            FormulaNode::Not(inner) if is_atom(arena, *inner) => {
                decisions.insert(*inner, false);
            }
            _ if is_atom(arena, fact) => {
                decisions.insert(fact, true);
            }
            _ => {}
        }
    }
    evaluate(arena, &decisions, formula)
}

/// Nominal identity of an error expression.
fn error_identity(expr: &TypedExpr) -> Option<String> {
    match resolve_struct_type(&expr.ty) {
        Type::ErrorEnum(descriptor) => Some(descriptor.identity.clone()),
        _ => None,
    }
}

/// Position of a field in its product.
pub(super) fn field_index(object: &TypedExpr, field: &str) -> Modelled<usize> {
    if let Ok(index) = field.parse::<usize>() {
        return Ok(index);
    }
    if let Type::Struct { fields, .. } = resolve_struct_type(&object.ty)
        && let Some(index) = fields.iter().position(|(name, _)| name == field)
    {
        return Ok(index);
    }
    Err(Unsupported::new(format!("unknown field `{field}`")))
}

/// Project one field of a product.
pub(super) fn project(value: Value, index: usize) -> Modelled<Value> {
    match value {
        Value::Product(mut fields) if index < fields.len() => Ok(fields.swap_remove(index)),
        _ => Err(Unsupported::new("projection of a value without that field")),
    }
}

/// Nonnegative integer upper bound by structural induction. Accept
/// nonnegative literals, a conditional and a conditional plus one. Cache
/// both arms of shared subexpressions and reject overly deep expressions.
pub(super) fn upper_len(arena: &Arena, len: &Poly) -> Option<usize> {
    fn high(
        arena: &Arena,
        len: &Poly,
        memo: &mut BTreeMap<kotodama_verify::term::TermId, usize>,
        depth: usize,
    ) -> Option<usize> {
        if depth > 512 {
            return None;
        }
        if let Some(n) = len.as_constant() {
            return n
                .is_integer()
                .then(|| usize::try_from(n.numer()).ok())
                .flatten();
        }
        let (id, inc) = if let Some(id) = len.as_term() {
            (id, 0)
        } else {
            (len.sub(&Poly::int(1)).as_term()?, 1)
        };
        if let Some(k) = memo.get(&id) {
            return k.checked_add(inc);
        }
        let kotodama_verify::term::TermNode::Ite { then, els, .. } = arena.term(id) else {
            return None;
        };
        let k = high(arena, then, memo, depth + 1)?.max(high(arena, els, memo, depth + 1)?);
        memo.insert(id, k);
        k.checked_add(inc)
    }
    high(arena, len, &mut BTreeMap::new(), 0)
}

#[cfg(test)]
mod chain_tests {
    use super::{Arena, decide_path, decided};

    #[test]
    fn only_the_complete_positive_suffix_exposes_a_short_circuit_value() {
        let mut arena = Arena::new();
        let a = arena.bool_var("mark");
        let b = arena.bool_var("index");
        let c = arena.bool_var("recent");
        let extra = arena.bool_var("earlier");
        let ab = arena.implies(a, b);
        let guard = arena.and(vec![ab, a]);
        let rule = arena.implies(guard, c);
        let whole = arena.and(vec![extra, rule, guard]);
        let partial = arena.and(vec![extra, rule, a]);
        let wrong = arena.and(vec![rule, extra, ab]);
        let denied = arena.not(whole);
        assert_eq!(decide_path(&arena, &[whole], c, true), Some(true));
        assert_eq!(decide_path(&arena, &[whole], b, true), Some(true));
        assert_eq!(decided(&arena, &[whole], c), None);
        for fact in [partial, wrong, denied] {
            assert_eq!(decide_path(&arena, &[fact], c, true), None);
        }
    }
}
