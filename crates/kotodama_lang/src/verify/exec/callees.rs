//! Clauses of another seiyaku at the calls to it.
//!
//! The host enters an imported seiyaku only when the destination's active code hash equals the
//! imported artifact's (`specs/kotodama_grammar.md`, imported contract interfaces). A callee source
//! that compiles to exactly that artifact and whose specification is proved therefore describes
//! every call that returns. Its `ensures` become commit facts of the caller after the call when
//! they speak only about parameters, `result` and the ledger:
//!
//! - A list parameter is a copy the callee may change, so it is used only under `old`, where it is
//!   the caller's argument. A returned list is the caller's decoded copy.
//! - A queued-ledger proof allows arbitrary prior balances and totals. Otherwise
//!   the callee's proof starts from a ledger whose balances and totals are nonnegative. A clause
//!   about the ledger therefore holds after the call when the caller's ledger before it was
//!   nonnegative; `old` reads that ledger. At an outer `Err` the callee's own specification
//!   already sees the ledger its rollback restores. Code reads balances only from the
//!   invocation's snapshot, which the model keeps apart from the projected ledger, so the callee's
//!   proof cannot tie a read to its entry ledger.
//! - The frontend enforces purity of both arguments of every public entry check. This model
//!   independently restricts clauses with `old` to checks it recognizes as effect-free.
//!
//! The caller assumes neither the callee's public `requires` nor its private durable state.

use super::{Machine, Outcomes};
use crate::{
    ast::{FunctionKind, SpecOp},
    semantic::{
        CallTarget, CompilerIntrinsic, ContractMethod, ExprKind, Type, TypedExpr, TypedFunction,
        TypedItem, typed_state_handle_name,
    },
};
use std::collections::BTreeMap;

use super::super::{
    CalleeSpecification,
    spec::SpecContext,
    state::{Durable, Ledger, State},
    value::{Modelled, SCALAR_SORT, Value},
};
use super::lists::contains_list;
use kotodama_verify::term::{FormulaId, Poly};

impl Machine<'_> {
    /// The proved callee whose artifact this call enters, and the function it calls.
    fn callee_function(&self, method: &ContractMethod) -> Option<(CalleeSpecification, String)> {
        let callee = self
            .callees
            .iter()
            .find(|callee| callee.proved && callee.code_hash == method.contract.code_hash)?;
        Some((callee.clone(), method.descriptor().name.clone()))
    }

    /// Add the clauses of the callee that hold after the call returned `result`.
    ///
    /// `values` are the evaluated arguments in evaluation order: `order[k]` is the argument slot of
    /// `values[k]`; slot zero is the receiver and slot `j + 1` the callee's `j`th parameter.
    /// `priors` are the caller's ledgers before each call.
    pub(super) fn callee_clauses(
        &mut self,
        outcomes: Outcomes,
        method: &ContractMethod,
        order: &[usize],
        values: &[Vec<Value>],
        priors: &[Ledger],
    ) -> Modelled<Outcomes> {
        let Some((callee, name)) = self.callee_function(method) else {
            return Ok(outcomes);
        };
        let Some(function) = public_function(&callee, &name) else {
            return Ok(outcomes);
        };
        let checks = function
            .body
            .statements
            .get(..function.spec.entry_checks)
            .unwrap_or(&[]);
        let entry_effects = super::super::builtins::entry_checks_may_have_effects(checks);
        let mut out = Vec::with_capacity(outcomes.len());
        for (((mut state, result), arguments), prior) in
            outcomes.into_iter().zip(values).zip(priors)
        {
            let mut locals = BTreeMap::new();
            let mut types = BTreeMap::new();
            for (value, slot) in arguments.iter().zip(order) {
                let Some(param) = slot
                    .checked_sub(1)
                    .and_then(|at| function.param_types.get(at))
                else {
                    continue;
                };
                locals.insert(param.name.clone(), value.clone());
                types.insert(param.name.clone(), param.ty.clone());
            }
            // The caller's lists hold the arguments, which the call copied, and the decoded result.
            let view = State {
                locals,
                handles: BTreeMap::new(),
                durable: Durable {
                    scalars: BTreeMap::new(),
                    maps: BTreeMap::new(),
                    ledger: state.durable.ledger.clone(),
                },
                lists: state.lists.clone(),
                path: Vec::new(),
                commit: Vec::new(),
            };
            let mut entry = view.clone();
            entry.durable.ledger = prior.clone();
            let mut guard = None;
            for clause in &function.spec.ensures {
                let mut shape = Shape::default();
                if !usable(&clause.condition, &types, &mut Vec::new(), &mut shape)
                    || (shape.old && entry_effects)
                {
                    continue;
                }
                let mut context = SpecContext::new(&view, &entry, Some(&result));
                let Ok(formula) = self
                    .spec(&clause.condition, &mut context)
                    .and_then(|value| value.boolean())
                else {
                    continue;
                };
                let mut parts = context.into_facts();
                parts.push(formula);
                // A callee's postcondition may rest on its own commit facts.
                let mut fact = self.arena.and(parts);
                if shape.ledger && !callee.queued_ledger {
                    let guard = match guard {
                        Some(guard) => guard,
                        None => {
                            let made = self.nonnegative(prior);
                            guard = Some(made);
                            made
                        }
                    };
                    fact = self.arena.implies(guard, fact);
                }
                state.commit.push(fact);
            }
            out.push((state, result));
        }
        Ok(out)
    }
}

impl Machine<'_> {
    /// The caller's ledger before the call has no negative balance or total, as the callee's proof
    /// assumed of its entry ledger.
    fn nonnegative(&mut self, prior: &Ledger) -> FormulaId {
        let zero = Poly::zero();
        let account = self.arena.bound(SCALAR_SORT);
        let definition = self.arena.bound(SCALAR_SORT);
        let held = self.arena.select(
            prior.balance,
            vec![Poly::term(account), Poly::term(definition)],
        );
        let held = self.arena.le(&zero, &held);
        let balances = self.arena.forall(vec![account, definition], held);
        let account = self.arena.bound(SCALAR_SORT);
        let definition = self.arena.bound(SCALAR_SORT);
        let space = self.arena.bound(SCALAR_SORT);
        let held = self.arena.select(
            prior.partition,
            vec![
                Poly::term(account),
                Poly::term(definition),
                Poly::term(space),
            ],
        );
        let held = self.arena.le(&zero, &held);
        let partitions = self.arena.forall(vec![account, definition, space], held);
        let total = self.arena.bound(SCALAR_SORT);
        let issued = self.arena.select(prior.supply, vec![Poly::term(total)]);
        let issued = self.arena.le(&zero, &issued);
        let supplies = self.arena.forall(vec![total], issued);
        self.arena.and(vec![balances, partitions, supplies])
    }
}

/// What a usable clause mentions.
#[derive(Default)]
struct Shape {
    /// The clause reads the ledger.
    ledger: bool,
    /// The clause reads the entry state through `old`.
    old: bool,
}

/// The public function of a callee with this name.
fn public_function<'c>(callee: &'c CalleeSpecification, name: &str) -> Option<&'c TypedFunction> {
    callee
        .program
        .items
        .iter()
        .map(|TypedItem::Function(function)| function)
        .find(|function| {
            function.name == name
                && matches!(
                    function.modifiers.kind,
                    FunctionKind::Kotoage | FunctionKind::View
                )
        })
}

/// Whether a callee clause mentions only parameters (a list one only under `old`), `result`, the
/// ledger, bound variables, literals and pure operations on them.
fn usable(
    expr: &TypedExpr,
    params: &BTreeMap<String, Type>,
    bound: &mut Vec<String>,
    shape: &mut Shape,
) -> bool {
    clause(expr, params, bound, shape, false)
}

fn clause(
    expr: &TypedExpr,
    params: &BTreeMap<String, Type>,
    bound: &mut Vec<String>,
    shape: &mut Shape,
    old: bool,
) -> bool {
    let each = |items: &[TypedExpr], bound: &mut Vec<String>, shape: &mut Shape| {
        items
            .iter()
            .all(|item| clause(item, params, bound, shape, old))
    };
    match expr.kind() {
        ExprKind::VariantCode(_)
        | ExprKind::IntLiteral(_)
        | ExprKind::DecimalLiteral { .. }
        | ExprKind::Bool(_)
        | ExprKind::String(_)
        | ExprKind::Bytes(_)
        | ExprKind::OptionNone => true,
        ExprKind::Ident(name) => {
            bound.contains(name) || params.get(name).is_some_and(|ty| old || !contains_list(ty))
        }
        ExprKind::SpecResult => true,
        ExprKind::Old(inner) => {
            shape.old = true;
            clause(inner, params, bound, shape, true)
        }
        ExprKind::Binary { left, right, .. } => {
            clause(left, params, bound, shape, old) && clause(right, params, bound, shape, old)
        }
        ExprKind::Unary { expr: inner, .. } | ExprKind::NumericCast { expr: inner } => {
            clause(inner, params, bound, shape, old)
        }
        ExprKind::Conditional {
            cond,
            then_expr,
            else_expr,
        } => {
            clause(cond, params, bound, shape, old)
                && clause(then_expr, params, bound, shape, old)
                && clause(else_expr, params, bound, shape, old)
        }
        ExprKind::OptionSome { value }
        | ExprKind::ResultOk { value }
        | ExprKind::ResultErr { error: value } => clause(value, params, bound, shape, old),
        ExprKind::Tuple(items) => each(items, bound, shape),
        ExprKind::StructLiteral { fields, .. } => fields
            .iter()
            .all(|(_, value)| clause(value, params, bound, shape, old)),
        ExprKind::Member { object, .. } => {
            typed_state_handle_name(expr).is_none() && clause(object, params, bound, shape, old)
        }
        ExprKind::Call {
            target: CallTarget::Intrinsic(intrinsic),
            args,
        } => {
            matches!(
                intrinsic,
                CompilerIntrinsic::IsSome
                    | CompilerIntrinsic::IsOk
                    | CompilerIntrinsic::IsNone
                    | CompilerIntrinsic::IsErr
                    | CompilerIntrinsic::UnwrapOr
                    | CompilerIntrinsic::UnwrapErrOr
                    | CompilerIntrinsic::ListLen
                    | CompilerIntrinsic::ListGet
                    | CompilerIntrinsic::ListContains
            ) && each(args, bound, shape)
        }
        ExprKind::Spec {
            op: SpecOp::Implies,
            args,
        } => each(args, bound, shape),
        ExprKind::Spec {
            op: SpecOp::LedgerBalance | SpecOp::LedgerTotalSupply | SpecOp::LedgerNftOwner,
            args,
        } => {
            shape.ledger = true;
            each(args, bound, shape)
        }
        ExprKind::Quantified { binders, body, .. } => {
            let depth = bound.len();
            bound.extend(binders.iter().map(|(name, _)| name.clone()));
            let usable = clause(body, params, bound, shape, old);
            bound.truncate(depth);
            usable
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::{Ledger, Machine, Poly};
    use crate::{
        compiler::CompilerOptions,
        session::{CompileRequest, CompilerSession},
    };
    use kotodama_verify::{Verdict, kernel::Obligation, prove};

    #[test]
    fn a_partition_deficit_blocks_the_fresh_ledger_premise() {
        let session = CompilerSession::new(CompilerOptions::default());
        let parsed = session
            .parse_compilation_unit(CompileRequest {
                source: "seiyaku Empty { view fn one() authorize(anyone) -> int { 1 } }",
                source_name: None,
            })
            .expect("parses");
        let resolved = session.resolve_compilation_unit(parsed).expect("resolves");
        let program = session
            .type_effect_compilation_unit(resolved)
            .expect("checks");
        let mut machine = Machine::new(&program, Default::default());
        let mut ledger = Ledger::arbitrary(&mut machine.arena, &mut machine.fresh);
        for deficit in [false, true] {
            if deficit {
                ledger.partition =
                    machine
                        .arena
                        .store(ledger.partition, vec![Poly::zero(); 3], Poly::int(-1));
            }
            let guard = machine.nonnegative(&ledger);
            let goal = if deficit {
                machine.arena.not(guard)
            } else {
                guard
            };
            let obligation = Obligation {
                assumptions: Vec::new(),
                goal,
            };
            assert!(matches!(
                prove(&mut machine.arena, &obligation, Default::default()),
                Verdict::Proved(_)
            ));
        }
    }
}
