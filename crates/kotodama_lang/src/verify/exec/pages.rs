//! Pages of a `StateMap` scan: which page the host returns, and what a page says about the entries
//! it did not return.
//!
//! The host examines the map's current positions in increasing key order, from the first one or
//! from the one after a cursor's, removed keys included, and stops after `limit` present keys or 64
//! positions; only then does the page carry a continuation, which records the last position it
//! examined (`ivm::state_scan`, `SYSCALL_STATE_SCAN`). Keys are ordered by their canonical
//! encodings, which the model leaves uninterpreted: a rank per map (`order:<map>`). A page
//! therefore lists, in increasing order, every present key above where it started and up to the
//! position its continuation records, or to the end of the map when it has none; then it has fewer
//! than `limit` items, and a page that started at the first key holds every present key.
//!
//! Executed exactly, a page's keys, length and continuation are functions of the map's positions
//! (`SymMap::positions`), the continuation and the limit, so the source and its bytecode meet the
//! same keys wherever the map has the same positions. Positions do not record values, so an item's
//! value is the one the executor's own map holds at its key: a fact that equated a shared term
//! with one executor's values would contradict the other's after a different write and make every
//! comparison on that path vacuous. Presence is safe to relate: equal positions come from the same
//! writes and removals, which leave the same keys present. A continuation is accepted only by
//! scans of the map that made it; which other ones the host accepts is not modelled.

use super::{Failure, Machine};
use crate::semantic::{Type, TypedExpr, resolve_struct_type, typed_state_handle_name};

use super::super::{
    state::{State, SymMap},
    value::{Modelled, SCALAR_SORT, Shaper, Unsupported, Value},
};
use kotodama_verify::term::{Arena, FormulaId, Poly};

impl Machine<'_> {
    /// Facts about a page from `map.page(after:, limit:)` or `map.take(limit:)` whose value the
    /// model does not determine; `take` has no continuation.
    pub(super) fn page_said(
        &mut self,
        state: &mut State,
        map: &TypedExpr,
        (after, limit): (&Value, &Poly),
        page: &Value,
        take: bool,
    ) -> Modelled<()> {
        let name = typed_state_handle_name(map)
            .ok_or_else(|| Unsupported::new("a scan of a computed StateMap"))?;
        if !matches!(resolve_struct_type(&map.ty), Type::StateMap(..)) {
            return Err(Unsupported::new(
                "a scan of something that is not a StateMap",
            ));
        }
        let symbolic = state.map(&name)?.clone();
        let durable = state.durable_name(&name);
        let Value::Option {
            some: started,
            payload: cursor,
        } = after
        else {
            return Err(Unsupported::new(
                "a page continuation that is not an Option",
            ));
        };
        let (items, next) = if take {
            (page, None)
        } else {
            let Value::Product(fields) = page else {
                return Err(Unsupported::new("a page that is not a product"));
            };
            let [items, next] = fields.as_slice() else {
                return Err(Unsupported::new("a page without items and a continuation"));
            };
            let Value::Option {
                some: continues,
                payload,
            } = next
            else {
                return Err(Unsupported::new(
                    "a page continuation that is not an Option",
                ));
            };
            (items, Some((*continues, payload.scalar()?)))
        };
        let Value::ListRef(id) = items else {
            return Err(Unsupported::new("page items that are not a list"));
        };
        let cell = state
            .lists
            .get(id)
            .ok_or_else(|| Unsupported::new("page items without their list"))?
            .clone();
        let ends = Ends {
            started: *started,
            after: cursor.scalar().ok(),
            next,
        };
        let facts = page_facts(
            &mut self.arena,
            (&symbolic, &durable),
            limit,
            &ends,
            (&cell.len, &cell.items),
        )?;
        state.path.extend(facts);
        Ok(())
    }

    /// The page a scan of the map `name` returns, executed exactly: the continuation must be one
    /// this map's scans accept, and the page is the host's function of the map's positions, the
    /// continuation and the limit. `take` keeps only the items. `ty` is the type of the result.
    pub(super) fn page(
        &mut self,
        state: &mut State,
        name: &str,
        (after, limit): (Option<&Poly>, u8),
        take: bool,
        ty: &Type,
    ) -> Modelled<Value> {
        let durable = state.durable_name(name);
        let map = state.map(name)?.clone();
        if let Some(cursor) = after {
            self.accept_continuation(state, &durable, cursor);
        }
        let (page, facts) = self.scan(&map, &durable, after, limit)?;
        state.path.extend(facts);
        let value = match page {
            Value::Product(mut fields) if take && fields.len() == 2 => fields.swap_remove(0),
            page => page,
        };
        self.materialize(state, ty, value)
    }

    /// The page a scan of the map `name` returns, as contents `(items, next)`, and the facts it
    /// satisfies. Its keys, length and continuation are functions of the map's positions, the
    /// continuation (or none) and the limit, which is the capacity of the items; each value is the
    /// one `map` holds at its key. Nothing about the state changes, so both executors call it
    /// wherever the host scans.
    pub(in crate::verify) fn scan(
        &mut self,
        map: &SymMap,
        name: &str,
        after: Option<&Poly>,
        limit: u8,
    ) -> Modelled<(Value, Vec<FormulaId>)> {
        let capacity = Poly::int(i64::from(limit));
        let mut inputs = vec![map.positions.clone()];
        inputs.extend(after.cloned());
        inputs.push(capacity.clone());
        let from = if after.is_some() { "after" } else { "first" };
        let arity = inputs.len();
        let keys_ty = Type::List(Box::new(map.key.clone()), limit);
        let next_ty = Type::Option(Box::new(Type::StateCursor(Box::new(map.key.clone()))));
        let mut facts = Vec::new();
        let mut index = 0_usize;
        let mut leaf = |arena: &mut Arena, _| {
            let function =
                arena.function(&format!("scan:{name}:{from}.{index}/{arity}"), SCALAR_SORT);
            index += 1;
            arena.app(function, inputs.clone())
        };
        let mut shaper = Shaper {
            arena: &mut self.arena,
            facts: &mut facts,
        };
        let keys = shaper.build(&keys_ty, &mut leaf)?;
        let next = shaper.build(&next_ty, &mut leaf)?;
        let (
            Value::List { len, items: keys },
            Value::Option {
                some: continues,
                payload: cursor,
            },
        ) = (keys, &next)
        else {
            return Err(Unsupported::new("a page of unexpected shape"));
        };
        // Each value is read from this executor's map, never shared between executors.
        let mut entries = Vec::with_capacity(keys.len());
        for key in keys {
            let mut parts = Vec::new();
            key.key(&mut self.arena, &mut parts)?;
            let (_, stored) = map.get(&mut self.arena, &parts, &mut facts)?;
            entries.push(Value::Product(vec![key, stored]));
        }
        let ends = Ends {
            started: self.arena.boolean(after.is_some()),
            after,
            next: Some((*continues, cursor.scalar()?)),
        };
        let said = page_facts(
            &mut self.arena,
            (map, name),
            &capacity,
            &ends,
            (&len, &entries),
        )?;
        facts.extend(said);
        // A continuation names the map that made it, whose scans accept it.
        let accepted = self.scan_accepts(name, cursor.scalar()?);
        facts.push(self.arena.implies(*continues, accepted));
        let items = Value::List {
            len,
            items: entries,
        };
        Ok((Value::Product(vec![items, next]), facts))
    }

    /// The host's check of the continuation of a scan of the map `name`, made before it scans.
    pub(in crate::verify) fn accept_continuation(
        &mut self,
        state: &mut State,
        name: &str,
        cursor: &Poly,
    ) {
        let accepted = self.scan_accepts(name, cursor);
        let failure = Failure::Fault("the continuation is one this map's scans accept".to_owned());
        self.condition(state, accepted, failure);
    }

    /// Whether the scans of the map `name` accept a continuation: one the host made for this map
    /// at this contract (`StateScanRequest::decode`).
    fn scan_accepts(&mut self, name: &str, cursor: &Poly) -> FormulaId {
        let predicate = self.arena.predicate(&format!("accepts:scan:{name}/1"));
        self.arena.pred(predicate, vec![cursor.clone()])
    }
}

/// Where a scan of a map started and where it stopped, as far as they are known.
struct Ends<'a> {
    /// Whether the scan started after a cursor.
    started: FormulaId,
    /// The cursor it started after, when there is one.
    after: Option<&'a Poly>,
    /// Whether it continues, and its continuation; unknown for `take`, which drops it.
    next: Option<(FormulaId, &'a Poly)>,
}

/// The host's key order of a map, as an uninterpreted rank: positions are scanned in increasing
/// rank, and keys are ordered by their canonical encodings, whatever their values.
fn rank(arena: &mut Arena, name: &str, key: &Value) -> Modelled<Poly> {
    let mut parts = Vec::new();
    key.key(arena, &mut parts)?;
    let function = arena.function(&format!("order:{name}/{}", parts.len()), SCALAR_SORT);
    Ok(arena.app(function, parts))
}

/// The rank of the last position a continuation records.
fn cursor_rank(arena: &mut Arena, name: &str, cursor: &Poly) -> Poly {
    let function = arena.function(&format!("order:{name}:cursor/1"), SCALAR_SORT);
    arena.app(function, vec![cursor.clone()])
}

/// What one page of the map `name` satisfies. At most `limit` items, each a distinct present key
/// with its current value, in increasing key order, and above the cursor the scan started after.
/// The scan examined every position from there up to the last position its continuation records,
/// or to the end of the map when it has none, so every present key in that range is an item; then
/// a page without a continuation has fewer than `limit` items, and one with a continuation ends at
/// or before it, which is above where it started.
fn page_facts(
    arena: &mut Arena,
    (map, name): (&SymMap, &str),
    limit: &Poly,
    ends: &Ends<'_>,
    (len, items): (&Poly, &[Value]),
) -> Modelled<Vec<FormulaId>> {
    let mut facts = vec![arena.le(len, limit)];
    let start = ends.after.map(|cursor| cursor_rank(arena, name, cursor));
    let stop = ends
        .next
        .map(|(continues, cursor)| (continues, cursor_rank(arena, name, cursor)));
    let mut keys = Vec::with_capacity(items.len());
    let mut active = Vec::with_capacity(items.len());
    let mut previous: Option<Poly> = None;
    for (at, item) in items.iter().enumerate() {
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
        let position =
            i64::try_from(at).map_err(|_| Unsupported::new("page capacity is too large"))?;
        let here = arena.lt(&Poly::int(position), len);
        let mut parts = Vec::new();
        key.key(arena, &mut parts)?;
        let mut read = Vec::new();
        let (present, stored) = map.get(arena, &parts, &mut read)?;
        // Executed exactly, the value is the stored one already.
        let same = if *value == stored {
            arena.truth()
        } else {
            Value::equal(arena, value, &stored)?
        };
        facts.extend(read);
        let entry = arena.and(vec![present, same]);
        facts.push(arena.implies(here, entry));
        for earlier in &keys {
            // A later active item implies the earlier ones are active.
            let equal = Value::equal(arena, earlier, key)?;
            let distinct = arena.not(equal);
            facts.push(arena.implies(here, distinct));
        }
        let ranked = rank(arena, name, key)?;
        if let Some(previous) = &previous {
            let increasing = arena.lt(previous, &ranked);
            facts.push(arena.implies(here, increasing));
        }
        if let Some(start) = &start {
            let above = arena.lt(start, &ranked);
            let condition = arena.and(vec![here, ends.started]);
            facts.push(arena.implies(condition, above));
        }
        if let Some((continues, stop)) = &stop {
            let within = arena.le(&ranked, stop);
            let condition = arena.and(vec![here, *continues]);
            facts.push(arena.implies(condition, within));
        }
        previous = Some(ranked);
        keys.push(key.clone());
        active.push(here);
    }
    let Some((continues, stop)) = stop else {
        return Ok(facts);
    };
    let ended = arena.not(continues);
    let shorter = arena.lt(len, limit);
    facts.push(arena.implies(ended, shorter));
    if let Some(start) = &start {
        // A continuation records a position the scan examined.
        let progress = arena.lt(start, &stop);
        let condition = arena.and(vec![ends.started, continues]);
        facts.push(arena.implies(condition, progress));
    }

    // Every present key in the examined range equals an active item.
    let mut bound = Vec::new();
    let mut domain = Vec::new();
    let key = Shaper {
        arena: &mut *arena,
        facts: &mut domain,
    }
    .build(&map.key, &mut |arena, _| {
        let term = arena.bound(SCALAR_SORT);
        bound.push(term);
        Poly::term(term)
    })?;
    let mut parts = Vec::new();
    key.key(arena, &mut parts)?;
    let code = arena.select(map.present, parts);
    domain.push(arena.eq(&code, &Poly::int(1)));
    let ranked = rank(arena, name, &key)?;
    domain.push(match &start {
        Some(start) => {
            let above = arena.lt(start, &ranked);
            arena.implies(ends.started, above)
        }
        // Where an unknown cursor leaves off is not known.
        None => arena.not(ends.started),
    });
    let within = arena.le(&ranked, &stop);
    domain.push(arena.implies(continues, within));
    let mut listed = Vec::with_capacity(keys.len());
    for (item_key, here) in keys.iter().zip(active) {
        let same = Value::equal(arena, item_key, &key)?;
        listed.push(arena.and(vec![here, same]));
    }
    let antecedent = arena.and(domain);
    let listed = arena.or(listed);
    let body = arena.implies(antecedent, listed);
    facts.push(arena.forall(bound, body));
    Ok(facts)
}
