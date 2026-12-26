//! Evaluation of specification expressions.
//!
//! Specifications are pure and total: arithmetic is mathematical, nothing faults, and evaluation
//! never forks. Reads of admitted state contribute the facts that every admitted value satisfies.

use super::{
    builtins,
    exec::{Machine, field_index, project},
    state::State,
    value::{Modelled, Shaper, Unsupported, Value, code_fact, placeholder, units_per_one},
};
use crate::{
    ast::{BinaryOp, PatternBinding, UnaryOp},
    semantic::{
        CallTarget, CompilerIntrinsic, ExprKind, SpecOp, Type, TypedBlock, TypedExpr,
        TypedStatement, resolve_struct_type, type_name, typed_state_handle_name,
    },
};
use kotodama_surface::builtins::Builtin;
use kotodama_verify::{
    rational::Rational,
    term::{FormulaId, Poly},
};
use std::collections::BTreeMap;

/// Where a specification expression is evaluated.
pub(super) struct SpecContext<'a> {
    now: &'a State,
    entry: &'a State,
    result: Option<&'a Value>,
    old: bool,
    /// Bound variables and unfolded parameters, innermost last.
    scopes: Vec<BTreeMap<String, Value>>,
    /// Facts about reads, one frame per open quantifier.
    facts: Vec<Vec<FormulaId>>,
    depth: usize,
    assume_outer: bool,
    /// A settlement scenario includes rejection. It cannot assume queued effects applied.
    pub(super) settlement: bool,
}

impl<'a> SpecContext<'a> {
    pub(super) fn new(now: &'a State, entry: &'a State, result: Option<&'a Value>) -> Self {
        Self {
            now,
            entry,
            result,
            old: false,
            scopes: Vec::new(),
            facts: vec![Vec::new()],
            depth: 0,
            assume_outer: false,
            settlement: false,
        }
    }

    /// Only the outermost universal in a positive assumption can carry
    /// its own admitted-read facts. Goals and nested binders keep their guards.
    pub(super) fn assuming(&mut self, expr: &TypedExpr) {
        self.assume_outer = matches!(
            expr.kind(),
            ExprKind::Quantified {
                universal: true,
                ..
            }
        );
    }

    /// Facts about the reads outside every quantifier.
    pub(super) fn into_facts(mut self) -> Vec<FormulaId> {
        self.facts.pop().unwrap_or_default()
    }

    const fn state(&self) -> &'a State {
        if self.old { self.entry } else { self.now }
    }

    fn note(&mut self, facts: Vec<FormulaId>) {
        if let Some(frame) = self.facts.last_mut() {
            frame.extend(facts);
        }
    }

    fn lookup(&self, name: &str) -> Option<Value> {
        self.scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name).cloned())
    }

    /// The contents of the lists a value holds. Under `old`, a list that existed at entry has its
    /// entry contents.
    fn contents(&self, value: &Value) -> Modelled<Value> {
        Ok(match value {
            Value::ListRef(id) => {
                let cell = self
                    .old
                    .then(|| self.entry.lists.get(id))
                    .flatten()
                    .or_else(|| self.now.lists.get(id))
                    .ok_or_else(|| Unsupported::new("a List handle without its list"))?;
                Value::List {
                    len: cell.len.clone(),
                    items: cell
                        .items
                        .iter()
                        .map(|item| self.contents(item))
                        .collect::<Modelled<_>>()?,
                }
            }
            Value::List { len, items } => Value::List {
                len: len.clone(),
                items: items
                    .iter()
                    .map(|item| self.contents(item))
                    .collect::<Modelled<_>>()?,
            },
            Value::Product(fields) => Value::Product(
                fields
                    .iter()
                    .map(|field| self.contents(field))
                    .collect::<Modelled<_>>()?,
            ),
            Value::Option { some, payload } => Value::Option {
                some: *some,
                payload: Box::new(self.contents(payload)?),
            },
            Value::Result { ok, value, error } => Value::Result {
                ok: *ok,
                value: Box::new(self.contents(value)?),
                error: Box::new(self.contents(error)?),
            },
            Value::Unit | Value::Scalar(_) | Value::Bool(_) => value.clone(),
        })
    }
}

const MAX_UNFOLDING: usize = 32;

impl Machine<'_> {
    /// Evaluate a specification expression.
    pub(super) fn spec(&mut self, expr: &TypedExpr, cx: &mut SpecContext<'_>) -> Modelled<Value> {
        Ok(match expr.kind() {
            ExprKind::VariantCode(code) => Value::Scalar(Poly::int(i64::from(*code))),
            ExprKind::IntLiteral(_)
            | ExprKind::DecimalLiteral { .. }
            | ExprKind::Bool(_)
            | ExprKind::String(_)
            | ExprKind::Bytes(_) => {
                let value = builtins::literal(&mut self.arena, expr)?;
                cx.note(
                    code_fact(&mut self.arena, &expr.ty, &value)
                        .into_iter()
                        .collect(),
                );
                value
            }
            ExprKind::Ident(name) => self.spec_ident(name, &expr.ty, cx)?,
            ExprKind::Member { object, field } => {
                if let Some(name) = typed_state_handle_name(expr) {
                    let state = cx.state();
                    let durable = state.durable_name(&name);
                    if cx.lookup(name.split('#').next().unwrap_or(&name)).is_none()
                        && let Some(value) = state.durable.scalars.get(&durable)
                    {
                        return Ok(value.clone());
                    }
                }
                let index = field_index(object, field)?;
                let value = self.spec(object, cx)?;
                project(value, index)?
            }
            ExprKind::Old(inner) => {
                let outer = cx.old;
                cx.old = true;
                let value = self.spec(inner, cx);
                cx.old = outer;
                value?
            }
            ExprKind::SpecResult => {
                let result = cx
                    .result
                    .ok_or_else(|| Unsupported::new("`result` outside a postcondition"))?;
                cx.contents(result)?
            }
            ExprKind::Quantified {
                universal,
                binders,
                body,
            } => self.quantified(*universal, binders, body, cx)?,
            ExprKind::Spec { op, args } => self.spec_operation(*op, args, cx)?,
            ExprKind::Binary { op, left, right } => {
                self.spec_binary(*op, left, right, &expr.ty, cx)?
            }
            ExprKind::Unary { op, expr: inner } => {
                let value = self.spec(inner, cx)?;
                match op {
                    UnaryOp::Not => Value::Bool(self.arena.not(value.boolean()?)),
                    UnaryOp::Neg => Value::Scalar(value.scalar()?.neg()),
                }
            }
            ExprKind::NumericCast { expr: inner } => {
                let value = self.spec(inner, cx)?;
                let poly = value.scalar()?;
                match (&inner.ty, &expr.ty) {
                    (Type::Int, Type::Decimal | Type::Quantity) => {
                        Value::Scalar(poly.scale(&units_per_one()))
                    }
                    (Type::Quantity | Type::Decimal, Type::Decimal | Type::Quantity) => value,
                    (a, b) if a == b => value,
                    (a, b) => {
                        return Err(Unsupported::new(format!(
                            "conversion from `{}` to `{}` in a specification",
                            type_name(a),
                            type_name(b)
                        )));
                    }
                }
            }
            ExprKind::Conditional {
                cond,
                then_expr,
                else_expr,
            } => {
                let cond = self.spec(cond, cx)?.boolean()?;
                let then = self.spec(then_expr, cx)?;
                let els = self.spec(else_expr, cx)?;
                Value::ite(&mut self.arena, cond, &then, &els)?
            }
            ExprKind::If {
                condition,
                then_branch,
                else_branch,
            } => {
                let cond = self.spec(condition, cx)?.boolean()?;
                let then = self.spec_block(then_branch, cx)?;
                let els = self.spec_block(else_branch, cx)?;
                Value::ite(&mut self.arena, cond, &then, &els)?
            }
            ExprKind::IfLet {
                pattern,
                value,
                then_branch,
                else_branch,
            } => {
                let value = self.spec(value, cx)?;
                let (cond, payload) = builtins::match_pattern(&mut self.arena, pattern, &value)?;
                let scope = binding_scope(&pattern.pattern.binding, payload);
                cx.scopes.push(scope);
                let then = self.spec_block(then_branch, cx);
                cx.scopes.pop();
                let els = self.spec_block(else_branch, cx)?;
                Value::ite(&mut self.arena, cond, &then?, &els)?
            }
            ExprKind::Match { value, arms } => {
                let value = self.spec(value, cx)?;
                let mut result: Option<Value> = None;
                for arm in arms.iter().rev() {
                    let (cond, payload) =
                        builtins::match_pattern(&mut self.arena, &arm.pattern, &value)?;
                    let scope = binding_scope(&arm.pattern.pattern.binding, payload);
                    cx.scopes.push(scope);
                    let body = self.spec_block(&arm.body, cx);
                    cx.scopes.pop();
                    let body = body?;
                    result = Some(match result {
                        None => body,
                        Some(rest) => Value::ite(&mut self.arena, cond, &body, &rest)?,
                    });
                }
                result.ok_or_else(|| Unsupported::new("a match without arms"))?
            }
            ExprKind::OptionSome { value } => Value::Option {
                some: self.arena.truth(),
                payload: Box::new(self.spec(value, cx)?),
            },
            ExprKind::OptionNone => {
                let Type::Option(inner) = resolve_struct_type(&expr.ty) else {
                    return Err(Unsupported::new("Option::none without an Option type"));
                };
                Value::Option {
                    some: self.arena.falsity(),
                    payload: Box::new(placeholder(&mut self.arena, &inner)?),
                }
            }
            ExprKind::ResultOk { value } => {
                let Type::Result(_, error) = resolve_struct_type(&expr.ty) else {
                    return Err(Unsupported::new("Result::ok without a Result type"));
                };
                Value::Result {
                    ok: self.arena.truth(),
                    value: Box::new(self.spec(value, cx)?),
                    error: Box::new(placeholder(&mut self.arena, &error)?),
                }
            }
            ExprKind::ResultErr { error } => {
                let Type::Result(value, _) = resolve_struct_type(&expr.ty) else {
                    return Err(Unsupported::new("Result::err without a Result type"));
                };
                Value::Result {
                    ok: self.arena.falsity(),
                    value: Box::new(placeholder(&mut self.arena, &value)?),
                    error: Box::new(self.spec(error, cx)?),
                }
            }
            ExprKind::Tuple(items) => Value::Product(
                items
                    .iter()
                    .map(|item| self.spec(item, cx))
                    .collect::<Modelled<_>>()?,
            ),
            ExprKind::StructLiteral { name, fields } => {
                let Type::Struct {
                    fields: declared, ..
                } = resolve_struct_type(&expr.ty)
                else {
                    return Err(Unsupported::new(format!("`{name}` is not a struct")));
                };
                let mut out = Vec::new();
                for (wanted, _) in declared.iter() {
                    let (_, value) = fields
                        .iter()
                        .find(|(name, _)| name == wanted)
                        .ok_or_else(|| Unsupported::new(format!("field `{wanted}` is missing")))?;
                    out.push(self.spec(value, cx)?);
                }
                Value::Product(out)
            }
            ExprKind::Call { target, args } | ExprKind::NamedCall { target, args, .. } => {
                self.spec_call(target, args, expr, cx)?
            }
            ExprKind::NumericTryCast { .. }
            | ExprKind::Propagate { .. }
            | ExprKind::List(_)
            | ExprKind::ListComprehension { .. }
            | ExprKind::JsonObject(_)
            | ExprKind::JsonArray(_)
            | ExprKind::Index { .. } => {
                return Err(Unsupported::new(
                    "this expression form is not available in specifications",
                ));
            }
        })
    }

    fn spec_ident(&mut self, name: &str, ty: &Type, cx: &SpecContext<'_>) -> Modelled<Value> {
        if let Some(value) = cx.lookup(name) {
            return Ok(value);
        }
        // `old` moves state, ledger reads and the contents of lists that existed at entry;
        // parameters and locals keep their value.
        if let Some(value) = cx.now.locals.get(name) {
            return cx.contents(value);
        }
        let state = cx.state();
        let durable = state.durable_name(name);
        if let Some(value) = state.durable.scalars.get(&durable) {
            return Ok(value.clone());
        }
        Err(Unsupported::new(format!(
            "`{name}` of type `{}` is not a modelled value",
            type_name(ty)
        )))
    }

    /// The value of a block inside an expression.
    fn spec_block(&mut self, block: &TypedBlock, cx: &mut SpecContext<'_>) -> Modelled<Value> {
        cx.scopes.push(BTreeMap::new());
        let result = self.spec_block_inner(block, false, cx);
        cx.scopes.pop();
        result
    }

    /// The value a function returns; its parameters are the innermost scope.
    fn spec_body(&mut self, block: &TypedBlock, cx: &mut SpecContext<'_>) -> Modelled<Value> {
        self.spec_block_inner(block, true, cx)
    }

    fn spec_block_inner(
        &mut self,
        block: &TypedBlock,
        body: bool,
        cx: &mut SpecContext<'_>,
    ) -> Modelled<Value> {
        for statement in &block.statements {
            match statement {
                TypedStatement::Let { name, value } => {
                    let value = self.spec(value, cx)?;
                    let Some((scope, outer)) = cx.scopes.split_last_mut() else {
                        return Err(Unsupported::new("a binding outside a block"));
                    };
                    // Names are never shadowed, so this assigns a variable of an outer block,
                    // which an expression does not model.
                    if name != "_" && outer.iter().any(|scope| scope.contains_key(name)) {
                        return Err(Unsupported::new(format!(
                            "a function used in a specification assigns `{name}` inside a branch"
                        )));
                    }
                    scope.insert(name.clone(), value);
                }
                TypedStatement::Return(Some(value)) if body => return self.spec(value, cx),
                _ => {
                    return Err(Unsupported::new(
                        "a function used in a specification must be a plain expression",
                    ));
                }
            }
        }
        match &block.tail {
            Some(tail) => self.spec(tail, cx),
            None => Ok(Value::Unit),
        }
    }

    fn quantified(
        &mut self,
        universal: bool,
        binders: &[(String, Type)],
        body: &TypedExpr,
        cx: &mut SpecContext<'_>,
    ) -> Modelled<Value> {
        let mut bound = Vec::new();
        let mut scope = BTreeMap::new();
        let mut domain = Vec::new();
        for (name, ty) in binders {
            // Shaper recognizes each fresh bound leaf and adds exact decimal
            // representability to this binder's domain, even in a nested payload.
            let value = Shaper {
                arena: &mut self.arena,
                facts: &mut domain,
            }
            .build(ty, &mut |arena, _| {
                let term = arena.bound(super::value::SCALAR_SORT);
                bound.push(term);
                Poly::term(term)
            })?;
            scope.insert(name.clone(), value);
        }
        cx.scopes.push(scope);
        cx.facts.push(Vec::new());
        let value = self.spec(body, cx);
        let facts = cx.facts.pop().unwrap_or_default();
        cx.scopes.pop();
        let body = value?.boolean()?;
        // Just as in Machine::clause, admitted reads hold in the state to
        // which an assumed clause refers. Keep them below the typed binder.
        // A guard alone would lose them for the intermediate state of two
        // calls: a later goal generally mentions only the endpoints.
        let assumed_reads =
            universal && cx.assume_outer && cx.facts.len() == 1 && !facts.is_empty();
        self.has_quantified_reads |= assumed_reads;
        if self.project_reads && assumed_reads {
            let mut terms = facts;
            terms.push(body);
            let admitted = self.arena.and(terms);
            let domain = self.arena.and(domain);
            let body = self.arena.implies(domain, admitted);
            return Ok(Value::Bool(self.arena.forall(bound, body)));
        }
        domain.extend(facts);
        let domain = self.arena.and(domain);
        Ok(Value::Bool(if universal {
            let body = self.arena.implies(domain, body);
            self.arena.forall(bound, body)
        } else {
            let body = self.arena.and(vec![domain, body]);
            self.arena.exists(bound, body)
        }))
    }

    fn spec_operation(
        &mut self,
        op: SpecOp,
        args: &[TypedExpr],
        cx: &mut SpecContext<'_>,
    ) -> Modelled<Value> {
        match op {
            SpecOp::Unchanged | SpecOp::UnchangedExcept => {
                Err(Unsupported::new("unexpanded state frame"))
            }
            SpecOp::Implies => {
                let a = self.spec(&args[0], cx)?.boolean()?;
                let b = self.spec(&args[1], cx)?.boolean()?;
                Ok(Value::Bool(self.arena.implies(a, b)))
            }
            SpecOp::Sum => {
                let name = typed_state_handle_name(&args[0])
                    .ok_or_else(|| Unsupported::new("`sum` of a computed map"))?;
                let map = cx.state().map(&name)?;
                let [leaf] = map.leaves.as_slice() else {
                    return Err(Unsupported::new("`sum` of a map without one numeric value"));
                };
                let total = self.arena.sum(*leaf);
                if let Some(keys) = finite_keys(&map.key) {
                    // A map with finitely many possible keys has no other entries.
                    let mut entries = Poly::zero();
                    for key in keys {
                        entries = entries.add(&self.arena.select(*leaf, key));
                    }
                    let complete = self.arena.eq(&total, &entries);
                    cx.note(vec![complete]);
                }
                Ok(Value::Scalar(total))
            }
            SpecOp::LedgerBalance => {
                let account = self.spec(&args[0], cx)?.scalar()?.clone();
                let definition = self.spec(&args[1], cx)?.scalar()?.clone();
                let ledger = &cx.state().durable.ledger;
                let global = self
                    .arena
                    .select(ledger.balance, vec![account.clone(), definition.clone()]);
                let Some(space) = args.get(2) else {
                    return Ok(Value::Scalar(global));
                };
                let space = self.spec(space, cx)?.scalar()?.clone();
                let ledger = &cx.state().durable.ledger;
                let restricted = ledger.restricted(&mut self.arena, &definition);
                let partition = self
                    .arena
                    .select(ledger.partition, vec![account, definition, space]);
                Ok(Value::Scalar(self.arena.ite(restricted, partition, global)))
            }
            SpecOp::SettlementBalance | SpecOp::SettlementSupply => {
                cx.settlement = true;
                let (first, account) = if op == SpecOp::SettlementBalance {
                    let who = self.spec(&args[0], cx)?.scalar()?.clone();
                    let payer = self.spec(&args[1], cx)?.scalar()?.clone();
                    (2, Some((who, payer)))
                } else {
                    (0, None)
                };
                let asset = self.spec(&args[first], cx)?.scalar()?.clone();
                let fee_asset = self.spec(&args[first + 1], cx)?.scalar()?.clone();
                let applied = self.spec(&args[first + 2], cx)?.boolean()?;
                let charge = self.spec(&args[first + 3], cx)?.scalar()?.clone();
                let charged = self.arena.eq(&asset, &fee_asset);
                let prior = &cx.entry.durable.ledger;
                let current = &cx.now.durable.ledger;
                let (before, after, key, charged) = if let Some((who, payer)) = account {
                    let same = self.arena.eq(&who, &payer);
                    (
                        prior.balance,
                        current.balance,
                        vec![who, asset],
                        self.arena.and(vec![same, charged]),
                    )
                } else {
                    (prior.supply, current.supply, vec![asset], charged)
                };
                // An outer Result::err already restored the entry ledger. A business
                // rejection can still burn a fee in the separate settlement overlay.
                let prior = self.arena.select(before, key.clone());
                let projected = self.arena.select(after, key);
                let principal = self.arena.ite(applied, projected, prior);
                let debit = self.arena.ite(charged, charge, Poly::zero());
                Ok(Value::Scalar(principal.sub(&debit)))
            }
            SpecOp::LedgerTotalSupply => {
                let definition = self.spec(&args[0], cx)?.scalar()?.clone();
                let supply = cx.state().durable.ledger.supply;
                Ok(Value::Scalar(self.arena.select(supply, vec![definition])))
            }
            SpecOp::LedgerNftOwner => {
                let nft = self.spec(&args[0], cx)?.scalar()?.clone();
                let owners = cx.state().durable.ledger.nft_owner;
                Ok(Value::Scalar(self.arena.select(owners, vec![nft])))
            }
        }
    }

    fn spec_binary(
        &mut self,
        op: BinaryOp,
        left: &TypedExpr,
        right: &TypedExpr,
        ty: &Type,
        cx: &mut SpecContext<'_>,
    ) -> Modelled<Value> {
        let a = self.spec(left, cx)?;
        let b = self.spec(right, cx)?;
        Ok(match op {
            BinaryOp::And => {
                let (a, b) = (a.boolean()?, b.boolean()?);
                Value::Bool(self.arena.and(vec![a, b]))
            }
            BinaryOp::Or => {
                let (a, b) = (a.boolean()?, b.boolean()?);
                Value::Bool(self.arena.or(vec![a, b]))
            }
            BinaryOp::Eq => Value::Bool(Value::equal(&mut self.arena, &a, &b)?),
            BinaryOp::Ne => {
                let same = Value::equal(&mut self.arena, &a, &b)?;
                Value::Bool(self.arena.not(same))
            }
            BinaryOp::Lt => Value::Bool(self.arena.lt(a.scalar()?, b.scalar()?)),
            BinaryOp::Le => Value::Bool(self.arena.le(a.scalar()?, b.scalar()?)),
            BinaryOp::Gt => Value::Bool(self.arena.lt(b.scalar()?, a.scalar()?)),
            BinaryOp::Ge => Value::Bool(self.arena.le(b.scalar()?, a.scalar()?)),
            BinaryOp::Add => Value::Scalar(a.scalar()?.add(b.scalar()?)),
            BinaryOp::Sub => Value::Scalar(a.scalar()?.sub(b.scalar()?)),
            BinaryOp::Mul => {
                let product = a.scalar()?.mul(b.scalar()?);
                Value::Scalar(if *ty == Type::Int {
                    product
                } else {
                    let inverse = units_per_one().recip().unwrap_or_else(Rational::one);
                    product.scale(&inverse)
                })
            }
            BinaryOp::Div | BinaryOp::Mod => {
                return Err(Unsupported::new(
                    "division is not available in specifications",
                ));
            }
        })
    }

    fn spec_call(
        &mut self,
        target: &CallTarget,
        args: &[TypedExpr],
        expr: &TypedExpr,
        cx: &mut SpecContext<'_>,
    ) -> Modelled<Value> {
        use CompilerIntrinsic as I;
        match target {
            CallTarget::User(name) => {
                let function = self
                    .function(name)
                    .ok_or_else(|| Unsupported::new(format!("`{name}` has no body here")))?;
                if cx.depth >= MAX_UNFOLDING {
                    return Err(Unsupported::new(
                        "specification calls are nested too deeply",
                    ));
                }
                let mut scope = BTreeMap::new();
                for (param, arg) in function.param_types.iter().zip(args) {
                    if param.is_state {
                        return Err(Unsupported::new(
                            "state handles are not passed in specifications",
                        ));
                    }
                    scope.insert(param.name.clone(), self.spec(arg, cx)?);
                }
                // The callee sees its parameters and durable state, not the caller's locals.
                let outer = core::mem::take(&mut cx.scopes);
                cx.scopes.push(scope);
                cx.depth += 1;
                let value = self.spec_body(&function.body, cx);
                cx.depth -= 1;
                cx.scopes = outer;
                value
            }
            CallTarget::Intrinsic(I::StateMapGet) => {
                let name = typed_state_handle_name(&args[0])
                    .ok_or_else(|| Unsupported::new("a computed StateMap"))?;
                let key = self.spec(&args[1], cx)?;
                let mut parts = Vec::new();
                key.key(&mut self.arena, &mut parts)?;
                let mut facts = Vec::new();
                let map = cx.state().map(&name)?.clone();
                let (some, payload) = map.get(&mut self.arena, &parts, &mut facts)?;
                cx.note(facts);
                Ok(Value::Option {
                    some,
                    payload: Box::new(payload),
                })
            }
            CallTarget::Builtin(Builtin::Contains) => {
                let name = typed_state_handle_name(&args[0])
                    .ok_or_else(|| Unsupported::new("a computed StateMap"))?;
                let key = self.spec(&args[1], cx)?;
                let mut parts = Vec::new();
                key.key(&mut self.arena, &mut parts)?;
                let mut facts = Vec::new();
                let map = cx.state().map(&name)?.clone();
                let present = map.contains(&mut self.arena, &parts, &mut facts);
                cx.note(facts);
                Ok(Value::Bool(present))
            }
            CallTarget::Intrinsic(I::IsSome | I::IsOk | I::IsNone | I::IsErr) => {
                let value = self.spec(&args[0], cx)?;
                let cond = match &value {
                    Value::Option { some, .. } => *some,
                    Value::Result { ok, .. } => *ok,
                    _ => return Err(Unsupported::new("a tag test on a non-sum value")),
                };
                let negate = matches!(target, CallTarget::Intrinsic(I::IsNone | I::IsErr));
                Ok(Value::Bool(if negate {
                    self.arena.not(cond)
                } else {
                    cond
                }))
            }
            CallTarget::Intrinsic(intrinsic @ (I::UnwrapOr | I::UnwrapErrOr)) => {
                // SymMap stores zero in the numeric leaf of an absent row.
                // Under a binder, read that same leaf directly for a literal
                // zero default. This avoids a presence split at every key
                // and uses the same representation as a sum of this map.
                if self.project_reads
                    && cx.facts.len() > 1
                    && matches!(intrinsic, I::UnwrapOr)
                    && matches!(expr.ty, Type::Int | Type::Quantity | Type::Decimal)
                    && let ExprKind::Call {
                        target,
                        args: inner,
                    }
                    | ExprKind::NamedCall {
                        target,
                        args: inner,
                        ..
                    } = args[0].kind()
                    && matches!(target, CallTarget::Intrinsic(I::StateMapGet))
                    && let Some(name) = typed_state_handle_name(&inner[0])
                    && let [leaf] = cx.state().map(&name)?.leaves.as_slice()
                    && matches!(
                        args[1].kind(),
                        ExprKind::IntLiteral(_) | ExprKind::DecimalLiteral { .. }
                    )
                    && let Value::Scalar(zero) = builtins::literal(&mut self.arena, &args[1])?
                    && zero == Poly::zero()
                {
                    let mut parts = Vec::new();
                    self.spec(&inner[1], cx)?.key(&mut self.arena, &mut parts)?;
                    return Ok(Value::Scalar(self.arena.select(*leaf, parts)));
                }
                let value = self.spec(&args[0], cx)?;
                let fallback = self.spec(&args[1], cx)?;
                let (cond, payload) = match (value, intrinsic) {
                    (Value::Option { some, payload }, I::UnwrapOr) => (some, *payload),
                    (Value::Result { ok, value, .. }, I::UnwrapOr) => (ok, *value),
                    (Value::Result { ok, error, .. }, I::UnwrapErrOr) => {
                        (self.arena.not(ok), *error)
                    }
                    _ => return Err(Unsupported::new("an unwrap of a non-sum value")),
                };
                Value::ite(&mut self.arena, cond, &payload, &fallback)
            }
            CallTarget::Intrinsic(I::ListLen) => {
                let Value::List { len, .. } = self.spec(&args[0], cx)? else {
                    return Err(Unsupported::new("the length of a non-list"));
                };
                Ok(Value::Scalar(len))
            }
            CallTarget::Intrinsic(I::ListGet) => {
                let Value::List { len, items } = self.spec(&args[0], cx)? else {
                    return Err(Unsupported::new("an element of a non-list"));
                };
                let index = self.spec(&args[1], cx)?.scalar()?.clone();
                let low = self.arena.le(&Poly::zero(), &index);
                let high = self.arena.lt(&index, &len);
                let some = self.arena.and(vec![low, high]);
                let Some((last, rest)) = items.split_last() else {
                    return Err(Unsupported::new("a list without capacity"));
                };
                let mut payload = last.clone();
                for (position, item) in rest.iter().enumerate().rev() {
                    let position = i64::try_from(position)
                        .map_err(|_| Unsupported::new("list capacity is too large"))?;
                    let here = self.arena.eq(&index, &Poly::int(position));
                    payload = Value::ite(&mut self.arena, here, item, &payload)?;
                }
                Ok(Value::Option {
                    some,
                    payload: Box::new(payload),
                })
            }
            CallTarget::Intrinsic(I::ListContains) => {
                let Value::List { len, items } = self.spec(&args[0], cx)? else {
                    return Err(Unsupported::new("membership in a non-list"));
                };
                let needle = self.spec(&args[1], cx)?;
                let mut cases = Vec::new();
                for (position, item) in items.iter().enumerate() {
                    let position = i64::try_from(position)
                        .map_err(|_| Unsupported::new("list capacity is too large"))?;
                    let active = self.arena.lt(&Poly::int(position), &len);
                    let same = Value::equal(&mut self.arena, item, &needle)?;
                    cases.push(self.arena.and(vec![active, same]));
                }
                Ok(Value::Bool(self.arena.or(cases)))
            }
            CallTarget::Intrinsic(other) => Err(Unsupported::new(format!(
                "`{}` is not available in specifications",
                other.name().trim_start_matches("__kotodama_")
            ))),
            CallTarget::Contract(_) => Err(Unsupported::new(
                "another seiyaku cannot be called in a specification",
            )),
            CallTarget::Builtin(builtin) => {
                let mut values = Vec::new();
                for arg in args {
                    values.push(self.spec(arg, cx)?);
                }
                let mut facts = Vec::new();
                let value =
                    builtins::pure_in_spec(self, *builtin, args, &values, &expr.ty, &mut facts)?;
                cx.note(facts);
                Ok(value)
            }
        }
    }
}

/// Every key of a type with few values: tuples of at most four Booleans.
fn finite_keys(ty: &Type) -> Option<Vec<Vec<Poly>>> {
    fn booleans(ty: &Type) -> Option<usize> {
        match resolve_struct_type(ty) {
            Type::Bool => Some(1),
            Type::Tuple(items) => items.iter().map(booleans).sum(),
            _ => None,
        }
    }
    let leaves = booleans(ty).filter(|leaves| *leaves <= 4)?;
    let mut keys: Vec<Vec<Poly>> = vec![Vec::new()];
    for _ in 0..leaves {
        keys = keys
            .iter()
            .flat_map(|key| {
                [0, 1].map(|leaf| {
                    let mut key = key.clone();
                    key.push(Poly::int(leaf));
                    key
                })
            })
            .collect();
    }
    Some(keys)
}

fn binding_scope(
    binding: &Option<PatternBinding>,
    payload: Option<Value>,
) -> BTreeMap<String, Value> {
    match (binding, payload) {
        (Some(PatternBinding::Name(name)), Some(payload)) => {
            BTreeMap::from([(name.clone(), payload)])
        }
        _ => BTreeMap::new(),
    }
}
