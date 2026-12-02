//! Clauses of another seiyaku at the calls to it.
//!
//! The host enters an imported seiyaku only when the destination's active code hash equals the
//! imported artifact's (`specs/kotodama_grammar.md`, imported contract interfaces). A callee source
//! that compiles to exactly that artifact and whose specification is proved therefore describes
//! every call that returns. Its `ensures` that speak only about parameters and `result`, none of
//! them a list, become commit facts of the caller after the call; they say nothing about the
//! callee's durable state, which the caller cannot read, or about the ledger. Its public `requires`
//! are not used: evaluating the error argument of a check can return before the check.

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
    state::{Durable, State},
    value::{Modelled, Value},
};
use super::lists::contains_list;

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
    pub(super) fn callee_clauses(
        &mut self,
        outcomes: Outcomes,
        method: &ContractMethod,
        order: &[usize],
        values: &[Vec<Value>],
    ) -> Modelled<Outcomes> {
        let Some((callee, name)) = self.callee_function(method) else {
            return Ok(outcomes);
        };
        let Some(function) = public_function(&callee, &name) else {
            return Ok(outcomes);
        };
        let mut out = Vec::with_capacity(outcomes.len());
        for ((mut state, result), arguments) in outcomes.into_iter().zip(values) {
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
            let result_usable = !contains_list(function.ret_ty.as_ref().unwrap_or(&Type::Unit));
            let view = State {
                locals,
                handles: BTreeMap::new(),
                durable: Durable {
                    scalars: BTreeMap::new(),
                    maps: BTreeMap::new(),
                    ledger: state.durable.ledger.clone(),
                },
                lists: BTreeMap::new(),
                path: Vec::new(),
                commit: Vec::new(),
            };
            for clause in &function.spec.ensures {
                if !usable(&clause.condition, &types, result_usable, &mut Vec::new()) {
                    continue;
                }
                let mut context = SpecContext::new(&view, &view, Some(&result));
                let Ok(formula) = self
                    .spec(&clause.condition, &mut context)
                    .and_then(|value| value.boolean())
                else {
                    continue;
                };
                let mut parts = context.into_facts();
                parts.push(formula);
                // A callee's postcondition may rest on its own commit facts.
                let fact = self.arena.and(parts);
                state.commit.push(fact);
            }
            out.push((state, result));
        }
        Ok(out)
    }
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

/// Whether a callee clause mentions only list-free parameters, `result` when it is list-free,
/// bound variables, literals and pure operations on them.
fn usable(
    expr: &TypedExpr,
    params: &BTreeMap<String, Type>,
    result: bool,
    bound: &mut Vec<String>,
) -> bool {
    let all = |items: &[TypedExpr], bound: &mut Vec<String>| {
        items.iter().all(|item| usable(item, params, result, bound))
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
            bound.contains(name) || params.get(name).is_some_and(|ty| !contains_list(ty))
        }
        ExprKind::SpecResult => result,
        ExprKind::Binary { left, right, .. } => {
            usable(left, params, result, bound) && usable(right, params, result, bound)
        }
        ExprKind::Unary { expr: inner, .. } | ExprKind::NumericCast { expr: inner } => {
            usable(inner, params, result, bound)
        }
        ExprKind::Conditional {
            cond,
            then_expr,
            else_expr,
        } => {
            usable(cond, params, result, bound)
                && usable(then_expr, params, result, bound)
                && usable(else_expr, params, result, bound)
        }
        ExprKind::OptionSome { value }
        | ExprKind::ResultOk { value }
        | ExprKind::ResultErr { error: value } => usable(value, params, result, bound),
        ExprKind::Tuple(items) => all(items, bound),
        ExprKind::StructLiteral { fields, .. } => fields
            .iter()
            .all(|(_, value)| usable(value, params, result, bound)),
        ExprKind::Member { object, .. } => {
            typed_state_handle_name(expr).is_none() && usable(object, params, result, bound)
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
            ) && all(args, bound)
        }
        ExprKind::Spec {
            op: SpecOp::Implies,
            args,
        } => all(args, bound),
        ExprKind::Quantified { binders, body, .. } => {
            let depth = bound.len();
            bound.extend(binders.iter().map(|(name, _)| name.clone()));
            let usable = usable(body, params, result, bound);
            bound.truncate(depth);
            usable
        }
        _ => false,
    }
}
