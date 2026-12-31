//! Native verification of Kotodama specifications (`specs/kotodama_verification.md`).
//!
//! [`verify`] generates the source obligations of a specified typed program and discharges them with
//! the proof kernel of [`kotodama_verify`]. Nothing here runs on a node: an artifact is unaffected
//! by its specification except for the runtime checks a public `requires` names.

mod builtins;
mod bytecode;
mod exec;
mod report;
mod spec;
mod state;
mod value;

pub use exec::ObligationKind;
/// First lines of a file with exported Lean theorems.
pub use kotodama_verify::lean::HEADER as LEAN_HEADER;
pub(crate) use report::diagnostics;
pub use report::{
    BytecodeCoverage, CertificateSummary, EntryCoverage, InvariantScope, ObligationReport,
    ObligationStatus, PROOF_REPORT_SCHEMA, ReturnFeasibility, SourcePosition, UnitReport,
    VerificationReport,
};

use crate::{
    ast::FunctionKind,
    semantic::{
        CallTarget, ExprKind, TypedExpr, TypedFunction, TypedItem, TypedProgram, visit_expressions,
    },
};
use exec::{Machine, Pending};
use kotodama_verify::{
    Verdict,
    kernel::{self, Certificate, Obligation},
    model::Model,
    prove,
    search::Limits,
    term::{Arena, FormulaId, FormulaNode, MapNode, TermNode},
};
use std::{collections::BTreeSet, sync::Arc};
use value::Unsupported;

/// The proved specification of a seiyaku this one calls, bound to the code hash of the artifact
/// its source compiles to. Keep the original specifications (or their clones) of its
/// dependencies in order when reusing this proof.
#[derive(Clone)]
pub struct CalleeSpecification {
    /// Name of the callee seiyaku.
    pub(crate) name: String,
    /// Code hash of the artifact its source compiles to. A call uses its clauses only when the
    /// imported artifact has this hash, which the host checks before it enters the callee.
    pub(crate) code_hash: iroha_crypto::Hash,
    /// Complete linked source inventory and compiled image, including non-code sections.
    pub(crate) source_hash: iroha_crypto::Hash,
    pub(crate) image_hash: iroha_crypto::Hash,
    pub(crate) policy: iroha_crypto::Hash,
    pub(crate) full_coverage: bool,
    /// Each verification owns a fresh typed program. Clones share this proof identity.
    pub(crate) program: Arc<TypedProgram>,
    /// The exact ordered proof inputs, including transitive dependencies. Different
    /// specifications can compile to the same artifact, so hashes alone cannot bind them.
    pub(crate) dependencies: Arc<[Arc<TypedProgram>]>,
    /// Whether every obligation of its source was proved. Clauses of a callee that is not proved
    /// are never used.
    pub(crate) proved: bool,
    /// Whether public methods were proved for arbitrary projected balances and totals.
    pub(crate) queued_ledger: bool,
    /// Whether its bytecode was compared and every public function implements its source.
    pub(crate) bytecode: bool,
}

impl CalleeSpecification {
    /// Code hash checked by the host when entering this seiyaku.
    #[must_use]
    pub fn code_hash(&self) -> iroha_crypto::Hash {
        self.code_hash
    }

    /// Whether every obligation was proved with the recorded dependencies.
    #[must_use]
    pub fn is_proved(&self) -> bool {
        self.proved
    }

    /// Exact dependency identity for a release report, including specification-only edits.
    #[must_use]
    pub fn identity(&self) -> norito::json::Value {
        use norito::json::Value;
        Value::Object(
            [
                ("name", Value::String(self.name.clone())),
                ("source_hash", Value::String(self.source_hash.to_string())),
                ("code_hash", Value::String(self.code_hash.to_string())),
                ("image_hash", Value::String(self.image_hash.to_string())),
                ("compiler_policy", Value::String(self.policy.to_string())),
                ("proved", Value::Bool(self.proved)),
                ("queued_ledger", Value::Bool(self.queued_ledger)),
                ("bytecode", Value::Bool(self.bytecode)),
                ("require_coverage", Value::Bool(self.full_coverage)),
            ]
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
        )
    }

    fn matches_dependencies(&self, earlier: &[Self]) -> bool {
        // Apply the same reachability filter as when constructing the proof. An
        // unrelated sibling can occur anywhere in the prefix.
        let called = called_artifacts(&self.program, earlier);
        let mut expected = self.dependencies.iter();
        earlier
            .iter()
            .filter(|other| called.contains(&other.code_hash))
            .all(|other| {
                expected
                    .next()
                    .is_some_and(|program| Arc::ptr_eq(program, &other.program))
            })
            && expected.next().is_none()
    }
}

impl core::fmt::Debug for CalleeSpecification {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("CalleeSpecification")
            .field("name", &self.name)
            .field("code_hash", &self.code_hash)
            .field("proved", &self.proved)
            .field("queued_ledger", &self.queued_ledger)
            .field("bytecode", &self.bytecode)
            .finish_non_exhaustive()
    }
}

/// How obligations are discharged.
#[derive(Clone, Debug)]
pub struct VerificationOptions {
    /// Deterministic search limits.
    pub limits: Limits,
    /// Also render every proved obligation with its certificate as a Lean theorem.
    pub emit_lean: bool,
    /// Also compile the program and compare the emitted bytecode with it (Level 3).
    /// This requires a compiler session. The typed [`verify`] API reports it as unsupported.
    pub bytecode: bool,
    /// Prove public method contracts from any queued ledger prefix. The separate
    /// snapshot used for executable ledger reads is still nonnegative.
    pub queued_ledger: bool,
    /// Also establish invariants on retained state if the root has no migration hook.
    /// Artifact layout compatibility is checked separately against the predecessor.
    pub upgrade: bool,
    /// Require explicit postconditions, fault coverage and a return model on each entry.
    pub require_coverage: bool,
    /// Proved specifications of seiyaku this one imports, in dependency order.
    pub callees: Vec<CalleeSpecification>,
}

impl Default for VerificationOptions {
    fn default() -> Self {
        // Accounting for several conditional payments repeats the same
        // map-read and decimal axioms on separate branches. Allow more
        // instances, keeping the decision and nesting budgets unchanged.
        // Bytecode comparisons still cap each implication independently.
        Self {
            limits: Limits {
                lemmas: 32_000,
                ..Limits::default()
            },
            emit_lean: false,
            bytecode: false,
            queued_ledger: false,
            upgrade: false,
            require_coverage: false,
            callees: Vec::new(),
        }
    }
}

/// Whether the program carries any specification.
#[must_use]
pub fn is_specified(program: &TypedProgram) -> bool {
    !program.invariants.is_empty()
        || program.items.iter().any(|TypedItem::Function(function)| {
            function.spec.verified
                || !function.spec.requires.is_empty()
                || !function.spec.ensures.is_empty()
                || builtins::has_local_specification(&function.body)
        })
}

/// Private functions that may, transitively, change durable state or queue ledger effects.
fn effectful_functions(program: &TypedProgram) -> BTreeSet<String> {
    transitive_effects(program, |function, effects| {
        builtins::may_change_state(&function.body, effects) || assigns_durable(program, function)
    })
}

fn transitive_effects(
    program: &TypedProgram,
    has_effect: impl Fn(&TypedFunction, &BTreeSet<String>) -> bool,
) -> BTreeSet<String> {
    let mut effectful = BTreeSet::new();
    loop {
        let before = effectful.len();
        for TypedItem::Function(function) in &program.items {
            if !effectful.contains(&function.name) && has_effect(function, &effectful) {
                effectful.insert(function.name.clone());
            }
        }
        if effectful.len() == before {
            return effectful;
        }
    }
}

fn assigns_durable(program: &TypedProgram, function: &TypedFunction) -> bool {
    let mut names = BTreeSet::new();
    builtins::assigned_names(&function.body, &mut names);
    names.iter().any(|name| {
        let root = name.split('#').next().unwrap_or(name);
        program.states.iter().any(|state| state.name == root)
    })
}

fn production_functions(program: &TypedProgram) -> impl Iterator<Item = &TypedFunction> {
    program
        .items
        .iter()
        .map(|TypedItem::Function(function)| function)
        .filter(|function| !function.modifiers.is_test)
}

/// Functions at which the preconditions of private functions are proved although they carry no
/// specification themselves: every call of a function with a `requires` is reached from one of
/// them, from a specified function, or through functions that are unfolded in either.
fn precondition_callers(program: &TypedProgram) -> BTreeSet<&str> {
    let has_clauses = |function: &TypedFunction| {
        !function.spec.requires.is_empty() || !function.spec.ensures.is_empty()
    };
    let demanding: BTreeSet<&str> = production_functions(program)
        .filter(|function| !function.spec.requires.is_empty())
        .map(|function| function.name.as_str())
        .collect();
    let mut reaching = BTreeSet::new();
    loop {
        let before = reaching.len();
        for function in production_functions(program).filter(|function| !has_clauses(function)) {
            if builtins::calls(&function.body, &|name| {
                demanding.contains(name) || reaching.contains(name)
            }) {
                reaching.insert(function.name.as_str());
            }
        }
        if reaching.len() == before {
            break;
        }
    }
    let called = |wanted: &str| {
        production_functions(program)
            .any(|function| builtins::calls(&function.body, &|name| name == wanted))
    };
    production_functions(program)
        .filter(|function| reaching.contains(function.name.as_str()))
        .filter(|function| {
            function.modifiers.kind != FunctionKind::Private || !called(&function.name)
        })
        .map(|function| function.name.as_str())
        .collect()
}

/// A seiyaku invariant that depends on a live account alias, which can be bound to another account
/// while the seiyaku is not executing.
fn alias_invariant(program: &TypedProgram) -> Option<&str> {
    fn note(expr: &TypedExpr, found: &mut bool, calls: &mut Vec<String>) {
        *found |= builtins::may_resolve_alias(expr);
        if let ExprKind::Call {
            target: CallTarget::User(name),
            ..
        }
        | ExprKind::NamedCall {
            target: CallTarget::User(name),
            ..
        } = expr.kind()
        {
            calls.push(name.clone());
        }
    }
    program
        .invariants
        .iter()
        .find(|invariant| {
            let (mut found, mut calls, mut seen) = (false, Vec::new(), BTreeSet::new());
            visit_expressions(&invariant.clause.condition, &mut |expr| {
                note(expr, &mut found, &mut calls);
            });
            while let Some(name) = calls.pop() {
                if seen.insert(name.clone()) {
                    for function in production_functions(program).filter(|item| item.name == name) {
                        builtins::for_each_in_body(&function.body, &mut |expr| {
                            note(expr, &mut found, &mut calls);
                        });
                    }
                }
            }
            found
        })
        .map(|invariant| invariant.name.as_str())
}

/// Whether a function has obligations of its own.
fn needs_verification(
    program: &TypedProgram,
    callers: &BTreeSet<&str>,
    function: &TypedFunction,
) -> bool {
    let preserves = match function.modifiers.kind {
        FunctionKind::Kotoage => !program.invariants.is_empty(),
        FunctionKind::Hajimari | FunctionKind::Kaizen => {
            program.invariants.iter().any(|i| !i.transition)
        }
        _ => false,
    };
    preserves
        || callers.contains(function.name.as_str())
        || function.spec.verified
        || !function.spec.requires.is_empty()
        || !function.spec.ensures.is_empty()
        || builtins::has_local_specification(&function.body)
}

/// Search for a model of a return path by testing whether the path entails false.
/// Only a checked contradiction can reject a contract. A failed search says nothing
/// about actual reachability. Keep this secondary search bounded on large proofs.
fn return_feasibility(machine: &mut Machine<'_>, mut limits: Limits) -> ReturnFeasibility {
    limits.steps = limits.steps.min(2_000);
    limits.lemmas = limits.lemmas.min(512);
    limits.depth = limits.depth.min(96);
    let possible = |arena: &mut Arena, paths: &[FormulaId]| {
        let goal = arena.falsity();
        let assumptions = vec![arena.or(paths.to_vec())];
        prove(arena, &Obligation { assumptions, goal }, limits)
    };
    match possible(&mut machine.arena, &machine.success_paths) {
        Verdict::Refuted(model) if abstract_model(machine, &model, None).is_none() => {
            ReturnFeasibility::Model
        }
        Verdict::Refuted(_) => ReturnFeasibility::Unknown,
        Verdict::Unknown(_) => ReturnFeasibility::Unknown,
        Verdict::Proved(_) => match possible(&mut machine.arena, &machine.rollback_paths) {
            Verdict::Proved(_) => ReturnFeasibility::Unreachable,
            Verdict::Refuted(_) => ReturnFeasibility::RollbackOnly,
            Verdict::Unknown(_) => ReturnFeasibility::Unknown,
        },
    }
}

/// Discharge source obligations for an already typed program.
///
/// A typed program carries no compiler policy or emitted image. For bytecode comparison or
/// full coverage, use [`CompilerSession::verify`](crate::session::CompilerSession::verify) or
/// [`CompilerSession::verify_source_bundle`](crate::session::CompilerSession::verify_source_bundle).
#[must_use]
pub fn verify(program: &TypedProgram, options: &VerificationOptions) -> VerificationReport {
    if options.bytecode {
        let mut report = VerificationReport::new(program, options.upgrade);
        let mut unit = UnitReport::new(&report.subject, "coverage");
        unit.push(report::unsupported(&Unsupported::new(
            "bytecode comparison requires CompilerSession::verify or CompilerSession::verify_source_bundle",
        )));
        report.push(unit);
        return report;
    }
    verify_source_obligations(program, options)
}

/// First phase for compiler sessions that check their own emitted image before returning.
#[must_use]
pub(crate) fn verify_source_obligations(
    program: &TypedProgram,
    options: &VerificationOptions,
) -> VerificationReport {
    let mut report = VerificationReport::new(program, options.upgrade);
    // Library callers can rearrange or replace proofs after verifying a callee.
    // Check the entire chain before any machine can assume an imported clause.
    for (index, callee) in options.callees.iter().enumerate() {
        if !callee.proved {
            continue;
        }
        let problem = if callee.queued_ledger != options.queued_ledger {
            "was proved with a different ledger entry rule"
        } else if options.require_coverage && (!callee.full_coverage || !callee.bytecode) {
            "lacks required entry or bytecode coverage"
        } else if !callee.matches_dependencies(&options.callees[..index]) {
            "requires its original proof dependencies in order"
        } else {
            continue;
        };
        let mut unit = UnitReport::new(&callee.name, "callee");
        unit.push(report::unsupported(&Unsupported::new(format!(
            "callee `{}` {problem}",
            callee.name
        ))));
        report.push(unit);
        return report;
    }
    let effectful = effectful_functions(program);
    // Only the source summary rule can use this frame. The bytecode
    // comparison still checks the emitted instructions independently.
    let may_queue = transitive_effects(program, |function, effects| {
        builtins::calls_with_effects(&function.body, effects)
    });
    let storage_only: BTreeSet<_> = effectful.difference(&may_queue).cloned().collect();
    let callers = precondition_callers(program);
    let declares_hajimari = program
        .items
        .iter()
        .any(|TypedItem::Function(function)| function.modifiers.kind == FunctionKind::Hajimari);
    if let Some(name) = alias_invariant(program) {
        let mut unit = UnitReport::new(name, "invariant");
        unit.push(report::unsupported(&Unsupported::new(format!(
            "invariant `{name}` depends on an account alias, which can be rebound between invocations"
        ))));
        report.push(unit);
    }
    if program.invariants.iter().any(|i| i.transition)
        && !production_functions(program).any(|f| f.modifiers.kind == FunctionKind::Kotoage)
    {
        let mut unit = UnitReport::new(&report.subject, "transition");
        unit.push(report::unsupported(&Unsupported::new(
            "a transition property requires at least one kotoage",
        )));
        report.push(unit);
    }
    if report.invariant_scope != InvariantScope::None && !declares_hajimari {
        let mut machine = Machine::new(program, effectful.clone());
        machine.storage_only.clone_from(&storage_only);
        machine.callees.clone_from(&options.callees);
        let outcome = machine.verify_activation_invariants(false);
        let unit = discharge(
            program,
            &mut machine,
            "initial state",
            "hajimari",
            outcome,
            options,
        );
        report.push(unit);
    }
    if report.invariant_scope == InvariantScope::RetainedState {
        // The previous artifact authenticates types, never a source predicate.
        // A no-op replacement must work without assuming the new invariant.
        let mut machine = Machine::new(program, effectful.clone());
        let outcome = machine.verify_activation_invariants(true);
        let unit = discharge(
            program,
            &mut machine,
            "retained state without kaizen",
            "upgrade",
            outcome,
            options,
        );
        report.push(unit);
    }
    // A successful path model is existential. Progress also needs to show that
    // every pending state admits the driver, without assuming its runtime guards.
    for rule in &program.invariants {
        let Some(driver) = rule.progress_driver.as_deref() else {
            continue;
        };
        let mut machine = Machine::new(program, effectful.clone());
        machine.queued_ledger = options.queued_ledger;
        let outcome = machine.verify_progress_driver(rule, driver);
        let unit = discharge(
            program,
            &mut machine,
            &rule.name,
            "progress",
            outcome,
            options,
        );
        report.push(unit);
        report.assumptions.push(format!(
            "progress `{}` for rank `{}` assumes a fixed active code selection. While work remains, \
             authorized `{driver}` submissions must eventually be scheduled with enough resources \
             and their effects must eventually settle. Rejections and rollbacks do not count. \
             Under these assumptions the rank reaches zero within its starting value in settled \
             driver calls and stays zero",
            rule.name, rule.clause.text
        ));
    }
    for TypedItem::Function(function) in &program.items {
        if function.modifiers.is_test || !needs_verification(program, &callers, function) {
            continue;
        }
        let check = |project_reads| {
            let mut machine = Machine::new(program, effectful.clone());
            machine.storage_only.clone_from(&storage_only);
            machine.callees.clone_from(&options.callees);
            machine.queued_ledger = options.queued_ledger;
            machine.project_reads = project_reads;
            let outcome = machine.verify(function);
            let success = if project_reads || function.modifiers.kind == FunctionKind::Private {
                ReturnFeasibility::NotChecked
            } else if outcome.is_err() {
                ReturnFeasibility::Unknown
            } else {
                return_feasibility(&mut machine, options.limits)
            };
            let unit = discharge(
                program,
                &mut machine,
                &function.name,
                report::kind_name(function.modifiers.kind),
                outcome,
                options,
            );
            (unit, machine.has_quantified_reads, success)
        };
        let (mut unit, reads, success) = check(false);
        if let Some(entry) = report
            .entries
            .iter_mut()
            .find(|entry| entry.name == function.name)
        {
            entry.success = success;
        }
        if success == ReturnFeasibility::Unreachable {
            unit.push(report::unsupported(&Unsupported::new(
                "vacuous specification: no return path is possible under the entry conditions",
            )));
        } else if success == ReturnFeasibility::RollbackOnly
            && report.invariant_scope != InvariantScope::None
            && matches!(
                function.modifiers.kind,
                FunctionKind::Kaizen | FunctionKind::Hajimari
            )
        {
            unit.push(report::unsupported(&Unsupported::new(
                "a lifecycle hook that always rolls back cannot establish the invariants",
            )));
        }
        // The ordinary encoding is more precise for presence and range queries.
        // Only fill unknowns, never replace a proof, refutation or diagnostic
        // with a verdict from the coarser zero-default projection.
        if reads
            && unit
                .obligations
                .iter()
                .any(|o| o.status == ObligationStatus::Unknown)
        {
            let (retry, _, _) = check(true);
            for (item, alternative) in unit.obligations.iter_mut().zip(retry.obligations) {
                if item.status == ObligationStatus::Unknown
                    && alternative.status == ObligationStatus::Proved
                    && item.id == alternative.id
                    && item.kind == alternative.kind
                    && item.title == alternative.title
                    && item.location == alternative.location
                {
                    *item = alternative;
                }
            }
        }
        report.push(unit);
    }
    if options.require_coverage {
        if report.entries.is_empty() || !options.bytecode {
            let mut unit = UnitReport::new(&report.subject, "coverage");
            unit.push(report::unsupported(&Unsupported::new(
                "full coverage requires public entries and bytecode comparison",
            )));
            report.push(unit);
        }
        for entry in report.entries.clone() {
            if entry.nontrivial_ensures == 0
                || !entry.no_faults
                || entry.success != ReturnFeasibility::Model
            {
                let mut unit = UnitReport::new(&entry.name, "coverage");
                unit.push(report::unsupported(&Unsupported::new(format!(
                    "full coverage requires a nontrivial ensures clause, #[verified] and a successful source return model (ensures {}, implicit faults {}, return {})",
                    entry.ensures, entry.no_faults, entry.success.name()
                ))));
                report.push(unit);
            }
        }
    }
    report.note_assumptions();
    note_callees(program, options, &mut report);
    report
}

/// Reachable proof dependencies. The driver verifies sources in dependency order,
/// so every proof can depend only on earlier entries. Walk that order backwards,
/// following actual calls by artifact hash, including imports of proved callees.
pub(crate) fn called_artifacts(
    program: &TypedProgram,
    callees: &[CalleeSpecification],
) -> BTreeSet<iroha_crypto::Hash> {
    fn extend(program: &TypedProgram, imported: &mut BTreeSet<iroha_crypto::Hash>) {
        for TypedItem::Function(function) in &program.items {
            builtins::visit_calls(&function.body, &mut |target, _| {
                if let CallTarget::Contract(method) = target {
                    imported.insert(method.contract.code_hash);
                }
            });
        }
    }

    let mut imported = BTreeSet::new();
    extend(program, &mut imported);
    for callee in callees.iter().rev() {
        if callee.proved && imported.contains(&callee.code_hash) {
            extend(&callee.program, &mut imported);
        }
    }
    imported
}

/// What the use of each callee rests on, and the callees that cannot be used.
fn note_callees(
    program: &TypedProgram,
    options: &VerificationOptions,
    report: &mut VerificationReport,
) {
    let imported = called_artifacts(program, &options.callees);
    if options.require_coverage {
        for hash in &imported {
            if !options
                .callees
                .iter()
                .any(|callee| callee.code_hash == *hash && callee.proved)
            {
                let mut unit = UnitReport::new(&hash.to_string(), "callee");
                unit.push(report::unsupported(&Unsupported::new(
                    "full coverage requires a proved --callee source for every called artifact",
                )));
                report.push(unit);
            }
        }
    }
    if options.queued_ledger {
        report.assumptions.push(
            "public method proofs allow arbitrary queued balances and totals at entry; executable reads use the nonnegative invocation snapshot".to_owned(),
        );
    }
    if options.bytecode && !imported.is_empty() {
        report.assumptions.push(
            "a compared nested call assumes deterministic authenticated dispatch with isolated caller storage, no reentry and the same context, ordered effect history, binding, receiver and arguments. Prior mutations determine the provisional child state. The callee result and effects are opaque. Views roll back".to_owned(),
        );
    }
    for callee in &options.callees {
        let problem = if !imported.contains(&callee.code_hash) {
            Some("does not compile to an artifact this seiyaku calls")
        } else if !callee.proved {
            Some("has a specification that is not proved, so its clauses are not used")
        } else {
            None
        };
        if let Some(problem) = problem {
            let mut unit = UnitReport::new(&callee.name, "callee");
            unit.push(report::unsupported(&Unsupported::new(format!(
                "callee `{}` {problem}",
                callee.name
            ))));
            report.push(unit);
            continue;
        }
        let compiler = if callee.bytecode {
            ""
        } else {
            ", and that its compiled bytecode implements its source (its bytecode was not \
             compared)"
        };
        report.assumptions.push(format!(
            "calls enter `{}` only as the artifact {} that its proved source compiles to; its \
             instances were deployed with that code or upgraded by a proved kaizen{compiler}",
            callee.name, callee.code_hash
        ));
    }
}

/// Compare the bytecode of an artifact with the program it was compiled from and add the result to
/// the report.
pub(crate) fn validate_bytecode(
    program: &TypedProgram,
    artifact: &[u8],
    options: &VerificationOptions,
    report: &mut VerificationReport,
) {
    let effectful = effectful_functions(program);
    let validation = bytecode::validate(program, artifact, &effectful, options);
    for unit in validation.units {
        report.push(unit);
    }
    report.bytecode = Some(BytecodeCoverage {
        validated: validation.validated,
        total: validation.total,
    });
    report.note_bytecode();
}

/// Why a counterexample of an obligation need not be one of the program, if it need not.
fn abstraction(machine: &Machine<'_>, pending: &Pending, model: &Model) -> Option<String> {
    if !pending.conclusive {
        return Some("the logic cannot express when this operation succeeds".to_owned());
    }
    abstract_model(machine, model, pending.iteration.as_ref())
}

/// Do not advertise a candidate relying on a known abstraction as an example
/// of a successful return or as a concrete counterexample.
fn abstract_model(
    machine: &Machine<'_>,
    model: &Model,
    own: Option<&std::ops::Range<u64>>,
) -> Option<String> {
    // Ledger contents and references to other contracts are inputs, not computations.
    let inputs = ["restricted_balance.", "contract_at."];
    if let Some(function) = model
        .applied_functions(&machine.arena)
        .find(|name| !inputs.iter().any(|input| name.starts_with(input)))
    {
        // A symbol is an operation, its argument types and the position of a result leaf.
        let function = function.split(['<', '.']).next().unwrap_or(function);
        return Some(format!(
            "no proof found, and a counterexample would depend on the value of `{function}`"
        ));
    }
    // Free numeric inputs use a wider interval during proof search. Check
    // candidate values only after refutation, without adding branches to a
    // proof. Map keys are opaque and `elsewhere` is a sum across other keys.
    let decimal = |name: &str| {
        matches!(
            machine.fresh.kind(name),
            Some(value::Leaf::Decimal | value::Leaf::Quantity)
        )
    };
    let invalid = |units: &kotodama_verify::rational::Rational| {
        !units.is_zero() && !value::representable(units)
    };
    if model.constants.iter().any(|(term, units)| {
        matches!(machine.arena.term(*term), TermNode::Var { name, .. } if decimal(name) && invalid(units))
    }) || model.maps.iter().any(|(map, contents)| {
        matches!(machine.arena.map(*map), MapNode::Var { name, .. }
            if decimal(name) && contents.entries.values().any(invalid))
    }) {
        return Some(
            "the candidate counterexample needs an unrepresentable decimal or quantity".to_owned(),
        );
    }
    let abstracted = |name: &str| machine.fresh.is_abstracted(name, own);
    let uses_abstraction = model.constants.keys().any(|term| {
        matches!(machine.arena.term(*term), TermNode::Var { name, .. } if abstracted(name))
    }) || model.maps.keys().any(|map| {
        matches!(machine.arena.map(*map), MapNode::Var { name, .. } if abstracted(name))
    }) || model.booleans.keys().any(|formula| {
        matches!(machine.arena.formula(*formula), FormulaNode::Bool(name) if abstracted(name))
    });
    uses_abstraction.then(|| {
        "not implied by the loop invariants and the clauses of the functions it calls".to_owned()
    })
}

/// Export a stronger implication when the certificate does not use the whole
/// path. Only conflict leaves read the scope of assumptions. Recheck the same
/// certificate with the reduced context before using it, even for Lean replay.
fn replay_obligation(arena: &mut Arena, original: Obligation, proof: &Certificate) -> Obligation {
    let mut pending = vec![proof];
    let mut used = BTreeSet::new();
    while let Some(node) = pending.pop() {
        match node {
            Certificate::Split { yes, no, .. } => pending.extend([yes.as_ref(), no.as_ref()]),
            Certificate::Use { then, .. } => pending.push(then),
            Certificate::Conflict { formula } => {
                used.insert(*formula);
            }
            Certificate::Farkas { .. } => {}
        }
    }
    let reduced = Obligation {
        assumptions: original
            .assumptions
            .iter()
            .copied()
            .filter(|id| used.contains(id))
            .collect(),
        goal: original.goal,
    };
    if reduced != original && kernel::check(arena, &reduced, proof).is_ok() {
        reduced
    } else {
        original
    }
}

/// Repeated effectful calls introduce bounds on every fresh storage field,
/// even when the postcondition uses only a local value. Unit propagation on
/// these bounds alone can exhaust the case depth before reaching the goal.
/// First try the stronger implication without those facts on long paths.
/// Only accept a certificate that also checks in the original scope. All
/// other outcomes, including apparent counterexamples, need full search.
fn prove_source(
    arena: &mut Arena,
    obligation: &Obligation,
    post_state_facts: &BTreeSet<FormulaId>,
    limits: Limits,
) -> Verdict {
    if obligation.assumptions.len() >= limits.depth / 2 && !post_state_facts.is_empty() {
        let focused = Obligation {
            assumptions: obligation
                .assumptions
                .iter()
                .copied()
                .filter(|fact| !post_state_facts.contains(fact))
                .collect(),
            goal: obligation.goal,
        };
        if focused.assumptions.len() < obligation.assumptions.len()
            && let Verdict::Proved(certificate) = prove(arena, &focused, limits)
            && kernel::check(arena, obligation, &certificate).is_ok()
        {
            return Verdict::Proved(certificate);
        }
    }
    prove(arena, obligation, limits)
}

fn discharge(
    program: &TypedProgram,
    machine: &mut Machine<'_>,
    name: &str,
    kind: &'static str,
    outcome: value::Modelled<()>,
    options: &VerificationOptions,
) -> UnitReport {
    let mut unit = UnitReport::new(name, kind);
    let pending: Vec<Pending> = core::mem::take(&mut machine.pending);
    for item in pending {
        let obligation = Obligation {
            assumptions: item.assumptions.clone(),
            goal: item.goal,
        };
        let verdict = match prove_source(
            &mut machine.arena,
            &obligation,
            &machine.post_state_facts,
            options.limits,
        ) {
            Verdict::Refuted(model) => match abstraction(machine, &item, &model) {
                Some(reason) => Verdict::Unknown(reason),
                None => Verdict::Refuted(model),
            },
            verdict => verdict,
        };
        // A caller and a nested contract can quantify over the same ledger row.
        // Try that row before branching if on-demand instantiation was inconclusive.
        let verdict = if options.queued_ledger
            && !options.callees.is_empty()
            && matches!(verdict, Verdict::Unknown(_))
            && let Some(proof) = kotodama_verify::search::prove_at_witnesses(
                &mut machine.arena,
                &obligation,
                options.limits,
            ) {
            Verdict::Proved(proof)
        } else {
            verdict
        };
        let lean = match (&verdict, options.emit_lean) {
            (Verdict::Proved(certificate), true) => Some((
                format!("{}_{name}_{}", program.unit.name, unit.obligations.len()),
                replay_obligation(&mut machine.arena, obligation, certificate),
                certificate.clone(),
            )),
            _ => None,
        };
        unit.push(report::summarize(program, machine, &item, verdict, lean));
    }
    if let Err(unsupported) = outcome {
        unit.push(report::unsupported(&unsupported));
    }
    unit
}

#[cfg(test)]
mod tests;
