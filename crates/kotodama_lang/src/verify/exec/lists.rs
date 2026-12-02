//! Bounded lists as shared handles.
//!
//! The engine keeps a `List` on the heap and passes a pointer to it: a `let`, a field, a payload,
//! an element or an argument of exact capacity copies the pointer, so a mutation through one copy
//! is visible through every other. Executable code here holds a list the same way, as a handle
//! (`Value::ListRef`) to a cell of `State::lists`, one heap per path. Contents (`Value::List`) are
//! what durable state, encoded arguments and results, and inactive slots hold: reading contents
//! into executable code allocates cells, and storing or encoding a handle copies its contents.
//!
//! A literal, a comprehension, `take`, `enumerate` and a widening allocate a new outer list whose
//! elements keep their own handles. Reads of a slot at a symbolic position whose candidates are
//! different handles, and writes of a handle at such a position, are split into one outcome per
//! position, so a handle is always a known cell on every path.

use super::{Failure, Flow, Level, Machine, ObligationKind, Outcomes, Pending};
use crate::semantic::{
    CallTarget, CompilerIntrinsic, ExprKind, Type, TypedBlock, TypedExpr, TypedItem, TypedProgram,
    resolve_struct_type,
};
use std::collections::BTreeSet;

use super::super::{
    builtins,
    state::{ListCell, State, fresh_value},
    value::{Modelled, Unsupported, Value, placeholder},
};
use kotodama_verify::term::{Arena, FormulaId, Poly};

use CompilerIntrinsic as I;

/// Whether the intrinsic changes the list it is called on.
pub(super) const fn mutates_receiver(intrinsic: CompilerIntrinsic) -> bool {
    matches!(
        intrinsic,
        I::ListSet | I::ListPush | I::ListTrySet | I::ListTryPush | I::ListPop
    )
}

/// Functions that may call an intrinsic `wanted` accepts, directly or through other functions.
pub(super) fn functions_calling(
    program: &TypedProgram,
    wanted: &dyn Fn(CompilerIntrinsic) -> bool,
) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    loop {
        let before = found.len();
        for TypedItem::Function(function) in &program.items {
            if !found.contains(&function.name)
                && builtins::may_call_intrinsic(&function.body, &found, wanted)
            {
                found.insert(function.name.clone());
            }
        }
        if found.len() == before {
            return found;
        }
    }
}

/// Whether values of the type can hold a list.
pub(super) fn contains_list(ty: &Type) -> bool {
    match resolve_struct_type(ty) {
        Type::List(..) => true,
        Type::Option(inner) | Type::Secret(inner) => contains_list(&inner),
        Type::Result(ok, error) => contains_list(&ok) || contains_list(&error),
        Type::Tuple(items) => items.iter().any(contains_list),
        Type::Struct { fields, .. } => fields.iter().any(|(_, ty)| contains_list(ty)),
        _ => false,
    }
}

/// The value with every handle replaced by the contents of its cell.
pub(super) fn contents(state: &State, value: &Value) -> Modelled<Value> {
    Ok(match value {
        Value::ListRef(id) => {
            let cell = cell(state, *id)?;
            Value::List {
                len: cell.len.clone(),
                items: cell
                    .items
                    .iter()
                    .map(|item| contents(state, item))
                    .collect::<Modelled<_>>()?,
            }
        }
        Value::List { len, items } => Value::List {
            len: len.clone(),
            items: items
                .iter()
                .map(|item| contents(state, item))
                .collect::<Modelled<_>>()?,
        },
        Value::Product(fields) => Value::Product(
            fields
                .iter()
                .map(|field| contents(state, field))
                .collect::<Modelled<_>>()?,
        ),
        Value::Option { some, payload } => Value::Option {
            some: *some,
            payload: Box::new(contents(state, payload)?),
        },
        Value::Result { ok, value, error } => Value::Result {
            ok: *ok,
            value: Box::new(contents(state, value)?),
            error: Box::new(contents(state, error)?),
        },
        Value::Unit | Value::Scalar(_) | Value::Bool(_) => value.clone(),
    })
}

/// Handles reachable from a value, through cells.
pub(super) fn reachable(state: &State, value: &Value, out: &mut BTreeSet<u32>) {
    match value {
        Value::ListRef(id) => {
            if out.insert(*id)
                && let Some(cell) = state.lists.get(id)
            {
                for item in &cell.items {
                    reachable(state, item, out);
                }
            }
        }
        Value::List { items, .. } | Value::Product(items) => {
            for item in items {
                reachable(state, item, out);
            }
        }
        Value::Option { payload, .. } => reachable(state, payload, out),
        Value::Result { value, error, .. } => {
            reachable(state, value, out);
            reachable(state, error, out);
        }
        Value::Unit | Value::Scalar(_) | Value::Bool(_) => {}
    }
}

fn cell(state: &State, id: u32) -> Modelled<&ListCell> {
    state
        .lists
        .get(&id)
        .ok_or_else(|| Unsupported::new("a List handle without its list"))
}

fn handle(value: &Value) -> Modelled<u32> {
    match value {
        Value::ListRef(id) => Ok(*id),
        _ => Err(Unsupported::new("a List receiver that is not a local list")),
    }
}

/// Length, slots and handle of a list value.
fn view(state: &State, value: &Value) -> Modelled<(Poly, Vec<Value>, Option<u32>)> {
    match value {
        Value::ListRef(id) => {
            let cell = cell(state, *id)?;
            Ok((cell.len.clone(), cell.items.clone(), Some(*id)))
        }
        Value::List { len, items } => Ok((len.clone(), items.clone(), None)),
        _ => Err(Unsupported::new(
            "a List operation on a value that is not a List",
        )),
    }
}

fn position(index: usize) -> Modelled<Poly> {
    i64::try_from(index)
        .map(Poly::int)
        .map_err(|_| Unsupported::new("list capacity is too large"))
}

impl Machine<'_> {
    /// The value with every handle replaced by the contents of its cell, for the other checkers
    /// of the verifier: an encoded argument or result, or a value compared with bytecode.
    pub(in crate::verify) fn contents(state: &State, value: &Value) -> Modelled<Value> {
        contents(state, value)
    }

    /// A new list.
    pub(super) fn allocate(
        &mut self,
        state: &mut State,
        element: Type,
        len: Poly,
        items: Vec<Value>,
    ) -> Value {
        let id = self.next_list;
        self.next_list += 1;
        state.lists.insert(
            id,
            ListCell {
                element,
                len,
                items,
            },
        );
        Value::ListRef(id)
    }

    /// An executable value of contents: every list in it gets a cell of its own.
    pub(super) fn materialize(
        &mut self,
        state: &mut State,
        ty: &Type,
        value: Value,
    ) -> Modelled<Value> {
        if !contains_list(ty) {
            return Ok(value);
        }
        Ok(match (resolve_struct_type(ty), value) {
            (Type::List(element, _), Value::List { len, items }) => {
                let items = items
                    .into_iter()
                    .map(|item| self.materialize(state, &element, item))
                    .collect::<Modelled<Vec<_>>>()?;
                self.allocate(state, *element, len, items)
            }
            (Type::Struct { fields, .. }, Value::Product(values)) => Value::Product(
                fields
                    .iter()
                    .zip(values)
                    .map(|((_, ty), value)| self.materialize(state, ty, value))
                    .collect::<Modelled<_>>()?,
            ),
            (Type::Tuple(types), Value::Product(values)) => Value::Product(
                types
                    .iter()
                    .zip(values)
                    .map(|(ty, value)| self.materialize(state, ty, value))
                    .collect::<Modelled<_>>()?,
            ),
            (Type::Option(inner), Value::Option { some, payload }) => Value::Option {
                some,
                payload: Box::new(self.materialize(state, &inner, *payload)?),
            },
            (Type::Result(ok_ty, error_ty), Value::Result { ok, value, error }) => Value::Result {
                ok,
                value: Box::new(self.materialize(state, &ok_ty, *value)?),
                error: Box::new(self.materialize(state, &error_ty, *error)?),
            },
            (_, value) => value,
        })
    }

    /// Give the lists arbitrary admitted contents of their capacity, keeping their handles.
    pub(super) fn forget_lists(&mut self, state: &mut State, ids: &BTreeSet<u32>) -> Modelled<()> {
        for id in ids {
            let Some(old) = state.lists.get(id) else {
                continue;
            };
            let element = old.element.clone();
            if contains_list(&element) {
                // Which handles the slots hold afterwards is not known.
                return Err(Unsupported::new(
                    "a List of Lists that may change here is not modelled",
                ));
            }
            let capacity = old.items.len();
            let mut facts = Vec::new();
            let len = fresh_value(
                &mut self.arena,
                &mut self.fresh,
                &Type::Int,
                "list_len",
                &mut facts,
            )?
            .scalar()?
            .clone();
            let low = self.arena.le(&Poly::zero(), &len);
            let high = self.arena.le(&len, &position(capacity)?);
            facts.extend([low, high]);
            let items = (0..capacity)
                .map(|_| {
                    fresh_value(
                        &mut self.arena,
                        &mut self.fresh,
                        &element,
                        "list_item",
                        &mut facts,
                    )
                })
                .collect::<Modelled<Vec<_>>>()?;
            state.path.extend(facts);
            state.lists.insert(
                *id,
                ListCell {
                    element,
                    len,
                    items,
                },
            );
        }
        Ok(())
    }

    /// The slot at a symbolic index: one joined value, or one value per position when the slots
    /// cannot be joined, each with the condition that selects it.
    fn select(
        &mut self,
        items: &[Value],
        index: &Poly,
    ) -> Modelled<Vec<(Option<FormulaId>, Value)>> {
        let Some((last, rest)) = items.split_last() else {
            return Err(Unsupported::new("a list without capacity"));
        };
        let mut joined = Some(last.clone());
        for (at, item) in rest.iter().enumerate().rev() {
            let here = self.arena.eq(index, &position(at)?);
            joined =
                joined.and_then(|payload| Value::ite(&mut self.arena, here, item, &payload).ok());
        }
        if let Some(value) = joined {
            return Ok(vec![(None, value)]);
        }
        let mut out = Vec::new();
        for (at, item) in items.iter().enumerate() {
            let here = self.arena.eq(index, &position(at)?);
            if here != self.arena.falsity() {
                out.push((Some(here), item.clone()));
            }
        }
        // An index outside the capacity selects no slot; its value is never active.
        let below = self.arena.lt(index, &Poly::zero());
        let above = self.arena.le(&position(items.len())?, index);
        let outside = self.arena.or(vec![below, above]);
        if outside != self.arena.falsity() {
            out.push((Some(outside), last.clone()));
        }
        Ok(out)
    }

    /// Write `value` into every slot `k` of list `id` where `at(k)` holds.
    fn write(
        &mut self,
        state: State,
        id: u32,
        at: &dyn Fn(&mut Arena, Poly) -> FormulaId,
        value: &Value,
    ) -> Modelled<Vec<State>> {
        let items = cell(&state, id)?.items.clone();
        let mut conditions = Vec::with_capacity(items.len());
        for slot in 0..items.len() {
            conditions.push(at(&mut self.arena, position(slot)?));
        }
        let joined: Option<Vec<Value>> = items
            .iter()
            .zip(&conditions)
            .map(|(item, here)| Value::ite(&mut self.arena, *here, value, item).ok())
            .collect();
        if let Some(items) = joined {
            let mut state = state;
            if let Some(cell) = state.lists.get_mut(&id) {
                cell.items = items;
            }
            return Ok(vec![state]);
        }
        let mut out = Vec::new();
        for (slot, here) in conditions.iter().enumerate() {
            if *here == self.arena.falsity() {
                continue;
            }
            let mut written = state.clone();
            written.path.push(*here);
            if let Some(cell) = written.lists.get_mut(&id) {
                cell.items[slot] = value.clone();
            }
            out.push(written);
        }
        let negated = conditions
            .iter()
            .map(|here| self.arena.not(*here))
            .collect();
        let nowhere = self.arena.and(negated);
        if nowhere != self.arena.falsity() {
            let mut unchanged = state;
            unchanged.path.push(nowhere);
            out.push(unchanged);
        }
        Ok(out)
    }

    /// A checked list operation that rejects with a `ListError` when `condition` fails. Under
    /// `#[verified]` it is a Level 1 bounds obligation.
    fn list_check(&mut self, state: &mut State, title: &str, condition: FormulaId, code: i64) {
        if self.level == Level::NoFaults {
            self.pending.push(Pending {
                kind: ObligationKind::Bounds,
                title: title.to_owned(),
                source: None,
                assumptions: state.path.clone(),
                goal: condition,
                conclusive: true,
                iteration: None,
            });
        }
        self.condition(
            state,
            condition,
            Failure::Reject {
                identity: Some(ivm_abi::error_types::list_error_type().identity),
                code: Some(Poly::int(code)),
            },
        );
    }

    /// `Result<(), ListError>` of a fallible list operation.
    fn list_result(ok: FormulaId, code: i64) -> Value {
        Value::Result {
            ok,
            value: Box::new(Value::Unit),
            error: Box::new(Value::Scalar(Poly::int(code))),
        }
    }

    /// Execute a `List` intrinsic.
    pub(super) fn list_intrinsic(
        &mut self,
        state: State,
        intrinsic: CompilerIntrinsic,
        args: &[TypedExpr],
        expr: &TypedExpr,
    ) -> Modelled<Outcomes> {
        match intrinsic {
            I::ListLen => {
                let mut out = Vec::new();
                for (state, list) in self.eval(state, &args[0])? {
                    let (len, _, _) = view(&state, &list)?;
                    out.push((state, Value::Scalar(len)));
                }
                Ok(out)
            }
            I::ListGet => {
                let mut out = Vec::new();
                for (state, values) in self.eval_all(state, &[&args[0], &args[1]])? {
                    let (len, items, _) = view(&state, &values[0])?;
                    let index = values[1].scalar()?.clone();
                    let low = self.arena.le(&Poly::zero(), &index);
                    let high = self.arena.lt(&index, &len);
                    let some = self.arena.and(vec![low, high]);
                    for (guard, payload) in self.select(&items, &index)? {
                        let mut state = state.clone();
                        state.path.extend(guard);
                        out.push((
                            state,
                            Value::Option {
                                some,
                                payload: Box::new(payload),
                            },
                        ));
                    }
                }
                Self::limit(out)
            }
            I::ListContains => {
                let mut out = Vec::new();
                for (state, values) in self.eval_all(state, &[&args[0], &args[1]])? {
                    let Value::List { len, items } = contents(&state, &values[0])? else {
                        return Err(Unsupported::new("membership in a non-list"));
                    };
                    let needle = contents(&state, &values[1])?;
                    let mut cases = Vec::new();
                    for (at, item) in items.iter().enumerate() {
                        let active = self.arena.lt(&position(at)?, &len);
                        let same = Value::equal(&mut self.arena, item, &needle)?;
                        cases.push(self.arena.and(vec![active, same]));
                    }
                    let any = self.arena.or(cases);
                    out.push((state, Value::Bool(any)));
                }
                Ok(out)
            }
            I::ListWiden | I::ListTake | I::ListEnumerate => {
                self.list_copy(state, intrinsic, args, expr)
            }
            I::ListSet | I::ListTrySet => self.list_set(state, intrinsic == I::ListSet, args),
            I::ListPush | I::ListTryPush => self.list_push(state, intrinsic == I::ListPush, args),
            I::ListPop => self.list_pop(state, args),
            other => Err(Unsupported::new(format!(
                "`{}` is not a List operation",
                other.name()
            ))),
        }
    }

    /// `take`, `enumerate` and widening: a new outer list of the active elements.
    fn list_copy(
        &mut self,
        state: State,
        intrinsic: CompilerIntrinsic,
        args: &[TypedExpr],
        expr: &TypedExpr,
    ) -> Modelled<Outcomes> {
        let Type::List(element, capacity) = resolve_struct_type(&expr.ty) else {
            return Err(Unsupported::new("a List copy without a List type"));
        };
        let exprs: Vec<&TypedExpr> = args.iter().collect();
        let mut out = Vec::new();
        for (mut state, values) in self.eval_all(state, &exprs)? {
            let (len, items, _) = view(&state, &values[0])?;
            let len = match values.get(1) {
                // `take(limit)`: the first `min(len, limit)` elements.
                Some(limit) if intrinsic == I::ListTake => {
                    let limit = limit.scalar()?.clone();
                    let shorter = self.arena.le(&len, &limit);
                    self.arena.ite(shorter, len, limit)
                }
                _ => len,
            };
            let mut copied = Vec::with_capacity(usize::from(capacity));
            for at in 0..usize::from(capacity) {
                copied.push(match items.get(at) {
                    Some(item) if intrinsic == I::ListEnumerate => {
                        Value::Product(vec![Value::Scalar(position(at)?), item.clone()])
                    }
                    Some(item) => item.clone(),
                    None => placeholder(&mut self.arena, &element)?,
                });
            }
            let value = self.allocate(&mut state, (*element).clone(), len, copied);
            out.push((state, value));
        }
        Ok(out)
    }

    /// `set` and `try_set`: replace one active element.
    fn list_set(&mut self, state: State, checked: bool, args: &[TypedExpr]) -> Modelled<Outcomes> {
        let mut out = Vec::new();
        for (mut state, values) in self.eval_all(state, &[&args[0], &args[1], &args[2]])? {
            let id = handle(&values[0])?;
            let len = cell(&state, id)?.len.clone();
            let index = values[1].scalar()?.clone();
            let low = self.arena.le(&Poly::zero(), &index);
            let high = self.arena.lt(&index, &len);
            let ok = self.arena.and(vec![low, high]);
            if checked {
                self.list_check(&mut state, "the index is inside the list", ok, 1);
                if ok == self.arena.falsity() {
                    continue;
                }
                let at = |arena: &mut Arena, slot: Poly| arena.eq(&index, &slot);
                for state in self.write(state, id, &at, &values[2])? {
                    out.push((state, Value::Unit));
                }
            } else {
                let at = |arena: &mut Arena, slot: Poly| {
                    let here = arena.eq(&index, &slot);
                    arena.and(vec![ok, here])
                };
                for state in self.write(state, id, &at, &values[2])? {
                    out.push((state, Self::list_result(ok, 1)));
                }
            }
        }
        Self::limit(out)
    }

    /// `push` and `try_push`: append one element.
    fn list_push(&mut self, state: State, checked: bool, args: &[TypedExpr]) -> Modelled<Outcomes> {
        let mut out = Vec::new();
        for (mut state, values) in self.eval_all(state, &[&args[0], &args[1]])? {
            let id = handle(&values[0])?;
            let cell = cell(&state, id)?;
            let len = cell.len.clone();
            let capacity = position(cell.items.len())?;
            let ok = self.arena.lt(&len, &capacity);
            if checked {
                self.list_check(&mut state, "the list has room", ok, 2);
                if ok == self.arena.falsity() {
                    continue;
                }
            }
            let guard = if checked { self.arena.truth() } else { ok };
            let at = |arena: &mut Arena, slot: Poly| {
                let here = arena.eq(&len, &slot);
                arena.and(vec![guard, here])
            };
            let longer = len.add(&Poly::int(1));
            let new_len = self.arena.ite(guard, longer, len.clone());
            for mut state in self.write(state, id, &at, &values[1])? {
                if let Some(cell) = state.lists.get_mut(&id) {
                    cell.len = new_len.clone();
                }
                let result = if checked {
                    Value::Unit
                } else {
                    Self::list_result(ok, 2)
                };
                out.push((state, result));
            }
        }
        Self::limit(out)
    }

    /// `pop`: remove the last active element. Its slot becomes inactive.
    fn list_pop(&mut self, state: State, args: &[TypedExpr]) -> Modelled<Outcomes> {
        let mut out = Vec::new();
        for (state, list) in self.eval(state, &args[0])? {
            let id = handle(&list)?;
            let cell = cell(&state, id)?;
            let len = cell.len.clone();
            let items = cell.items.clone();
            let some = self.arena.lt(&Poly::zero(), &len);
            let last = len.sub(&Poly::int(1));
            let new_len = self.arena.ite(some, last.clone(), len.clone());
            for (guard, payload) in self.select(&items, &last)? {
                let mut state = state.clone();
                state.path.extend(guard);
                if let Some(cell) = state.lists.get_mut(&id) {
                    cell.len = new_len.clone();
                }
                out.push((
                    state,
                    Value::Option {
                        some,
                        payload: Box::new(payload),
                    },
                ));
            }
        }
        Self::limit(out)
    }

    /// Traversal of a list: its handle and length are taken once, and each element is read from
    /// the list when the iteration reaches it.
    pub(super) fn list_traversal(
        &mut self,
        state: State,
        key: &str,
        list: &TypedExpr,
        body: &TypedBlock,
    ) -> Modelled<Flow> {
        if builtins::may_call_intrinsic(body, &self.list_poppers, &|i| i == I::ListPop) {
            // A removed slot holds zero words, which need not be a value of the element type.
            return Err(Unsupported::new(
                "a traversal whose body may `pop` from a list",
            ));
        }
        let outer: BTreeSet<String> = self.local_names(&state);
        let mut done = Vec::new();
        for (state, list) in self.eval(state, list)? {
            let (len, items, id) = view(&state, &list)?;
            let mut running = vec![state];
            for (at, initial) in items.iter().enumerate() {
                let active = self.arena.lt(&position(at)?, &len);
                let mut next = Vec::new();
                for state in running {
                    let mut finished = state.clone();
                    let over = self.arena.not(active);
                    finished.path.push(over);
                    if over != self.arena.falsity() {
                        done.push(finished);
                    }
                    if active == self.arena.falsity() {
                        continue;
                    }
                    let mut inside = state;
                    inside.path.push(active);
                    let item = match id {
                        Some(id) => cell(&inside, id)?.items[at].clone(),
                        None => initial.clone(),
                    };
                    inside.locals.insert(key.to_owned(), item);
                    let mut flow = self.scoped(inside, body)?;
                    done.append(&mut flow.breaks);
                    next.append(&mut flow.normal);
                    next.append(&mut flow.continues);
                }
                running = Self::limit(next)?;
            }
            done.extend(running);
        }
        for state in &mut done {
            state.locals.retain(|name, _| outer.contains(name));
        }
        Ok(Flow::normal(Self::limit(done)?))
    }

    /// `[expression for item in source if condition]`.
    pub(super) fn list_comprehension(
        &mut self,
        state: State,
        expression: &TypedExpr,
        item: &str,
        source: &TypedExpr,
        condition: Option<&TypedExpr>,
        ty: &Type,
    ) -> Modelled<Outcomes> {
        let pops = |expr: &TypedExpr, poppers: &BTreeSet<String>| {
            builtins::expr_may_call_intrinsic(expr, poppers, &|i| i == I::ListPop)
        };
        if pops(expression, &self.list_poppers)
            || condition.is_some_and(|condition| pops(condition, &self.list_poppers))
        {
            return Err(Unsupported::new(
                "a comprehension that may `pop` from a list",
            ));
        }
        let Type::List(element, capacity) = resolve_struct_type(ty) else {
            return Err(Unsupported::new("a comprehension without a List type"));
        };
        let mut out = Vec::new();
        for (mut state, list) in self.eval(state, source)? {
            let (len, items, id) = view(&state, &list)?;
            let shadowed = state.locals.get(item).cloned();
            let slots = (0..capacity)
                .map(|_| placeholder(&mut self.arena, &element))
                .collect::<Modelled<Vec<_>>>()?;
            let result = self.allocate(&mut state, (*element).clone(), Poly::zero(), slots);
            let result_id = handle(&result)?;
            let mut running = vec![state];
            let mut done = Vec::new();
            for (at, initial) in items.iter().enumerate() {
                let active = self.arena.lt(&position(at)?, &len);
                let mut next = Vec::new();
                for state in running {
                    let over = self.arena.not(active);
                    if over != self.arena.falsity() {
                        let mut finished = state.clone();
                        finished.path.push(over);
                        done.push(finished);
                    }
                    if active == self.arena.falsity() {
                        continue;
                    }
                    let mut inside = state;
                    inside.path.push(active);
                    let value = match id {
                        Some(id) => cell(&inside, id)?.items[at].clone(),
                        None => initial.clone(),
                    };
                    inside.locals.insert(item.to_owned(), value);
                    let append = |machine: &mut Self, state: State| -> Modelled<Flow> {
                        let mut appended = Vec::new();
                        for (state, value) in machine.eval(state, expression)? {
                            // The capacity is the source's, so the append always has room.
                            let len = cell(&state, result_id)?.len.clone();
                            let at = |arena: &mut Arena, slot: Poly| arena.eq(&len, &slot);
                            for mut state in machine.write(state, result_id, &at, &value)? {
                                if let Some(cell) = state.lists.get_mut(&result_id) {
                                    cell.len = len.add(&Poly::int(1));
                                }
                                appended.push(state);
                            }
                        }
                        Ok(Flow::normal(appended))
                    };
                    match condition {
                        Some(condition) => {
                            for (state, keep) in self.eval(inside, condition)? {
                                let keep = keep.boolean()?;
                                let flow = self.branch(state, keep, append, |_, state| {
                                    Ok(Flow::normal(vec![state]))
                                })?;
                                next.extend(flow.normal);
                            }
                        }
                        None => next.extend(append(self, inside)?.normal),
                    }
                }
                running = Self::limit(next)?;
            }
            done.extend(running);
            for mut state in done {
                match &shadowed {
                    Some(value) => {
                        state.locals.insert(item.to_owned(), value.clone());
                    }
                    None => {
                        state.locals.remove(item);
                    }
                }
                out.push((state, result.clone()));
            }
        }
        Self::limit(out)
    }

    /// What every page of a `StateMap` scan satisfies: at most `limit` items, each a distinct
    /// present key with its current value.
    pub(super) fn page_entries(
        &mut self,
        state: &mut State,
        map: &TypedExpr,
        limit: &Poly,
        items: &Value,
    ) -> Modelled<()> {
        let name = crate::semantic::typed_state_handle_name(map)
            .ok_or_else(|| Unsupported::new("a scan of a computed StateMap"))?;
        let symbolic = state.map(&name)?.clone();
        let id = handle(items)?;
        let cell = cell(state, id)?.clone();
        let mut facts = vec![self.arena.le(&cell.len, limit)];
        let mut keys = Vec::with_capacity(cell.items.len());
        for (at, item) in cell.items.iter().enumerate() {
            let Value::Product(pair) = item else {
                return Err(Unsupported::new(
                    "a page item that is not a key and a value",
                ));
            };
            let [key, value] = pair.as_slice() else {
                return Err(Unsupported::new(
                    "a page item that is not a key and a value",
                ));
            };
            let active = self.arena.lt(&position(at)?, &cell.len);
            let mut parts = Vec::new();
            key.key(&mut self.arena, &mut parts)?;
            let mut read = Vec::new();
            let (present, stored) = symbolic.get(&mut self.arena, &parts, &mut read)?;
            let same = Value::equal(&mut self.arena, value, &stored)?;
            for fact in read {
                facts.push(fact);
            }
            let entry = self.arena.and(vec![present, same]);
            facts.push(self.arena.implies(active, entry));
            for earlier in &keys {
                // A later active item implies the earlier ones are active.
                let equal = Value::equal(&mut self.arena, earlier, key)?;
                let distinct = self.arena.not(equal);
                facts.push(self.arena.implies(active, distinct));
            }
            keys.push(key.clone());
        }
        state.path.extend(facts);
        Ok(())
    }

    /// Names of the current locals.
    fn local_names(&self, state: &State) -> BTreeSet<String> {
        state.locals.keys().cloned().collect()
    }

    /// Lists a loop body or a callee may change, as handles reachable at its start, or every
    /// reachable handle when the changed lists cannot be named.
    pub(super) fn changeable_lists(
        &self,
        state: &State,
        roots: Option<&BTreeSet<String>>,
    ) -> BTreeSet<u32> {
        let mut out = BTreeSet::new();
        let values: Vec<&Value> = match roots {
            Some(roots) => state
                .locals
                .iter()
                .filter(|(name, _)| roots.contains(name.split('#').next().unwrap_or(name)))
                .map(|(_, value)| value)
                .collect(),
            None => state.locals.values().collect(),
        };
        for value in values {
            reachable(state, value, &mut out);
        }
        out
    }
}

/// Receiver roots of the list mutations in a block, when every mutation is through a receiver
/// rooted in a binding and no call may change a list; `None` otherwise.
pub(super) fn mutated_roots(
    block: &TypedBlock,
    mutators: &BTreeSet<String>,
) -> Option<BTreeSet<String>> {
    let mut roots = BTreeSet::new();
    let mut named = true;
    builtins::visit_calls(block, &mut |target, args| match target {
        CallTarget::Intrinsic(intrinsic) if mutates_receiver(*intrinsic) => {
            match args.first().and_then(receiver_root) {
                Some(root) => {
                    roots.insert(root);
                }
                None => named = false,
            }
        }
        CallTarget::User(name) if mutators.contains(name) => named = false,
        _ => {}
    });
    named.then_some(roots)
}

fn receiver_root(expr: &TypedExpr) -> Option<String> {
    match expr.kind() {
        ExprKind::Ident(name) => Some(name.clone()),
        ExprKind::Member { object, .. } => receiver_root(object),
        _ => None,
    }
}
