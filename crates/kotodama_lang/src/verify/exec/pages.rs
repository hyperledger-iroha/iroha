//! What a `StateMap` page says about the entries it did not return.
//!
//! The host examines the map's current positions in increasing key order, deleted entries
//! included, and stops after `limit` present keys or 64 positions; only then does the page carry a
//! continuation (`ivm::state_scan`, `SYSCALL_STATE_SCAN`). A page without one therefore ended
//! because no position was left, so it has fewer than `limit` items, and a page that started at the
//! first key holds every present key.

use super::Machine;
use crate::semantic::{Type, TypedExpr, resolve_struct_type, typed_state_handle_name};

use super::super::{
    state::State,
    value::{Modelled, SCALAR_SORT, Shaper, Unsupported, Value},
};
use kotodama_verify::term::{FormulaId, Poly};

impl Machine<'_> {
    /// Facts about a page from `map.page(after:, limit:)` that rest on its continuation: without one
    /// it is shorter than `limit`, and when it also started at the first key it holds every key
    /// present in the map.
    pub(super) fn page_completeness(
        &mut self,
        state: &mut State,
        map: &TypedExpr,
        (after, limit): (&Value, &Poly),
        page: &Value,
    ) -> Modelled<()> {
        let Value::Product(fields) = page else {
            return Err(Unsupported::new("a page that is not a product"));
        };
        let [items, next] = fields.as_slice() else {
            return Err(Unsupported::new("a page without items and a continuation"));
        };
        let (
            Value::Option { some: started, .. },
            Value::Option {
                some: continues, ..
            },
        ) = (after, next)
        else {
            return Err(Unsupported::new(
                "a page continuation that is not an Option",
            ));
        };
        let Value::ListRef(id) = items else {
            return Err(Unsupported::new("page items that are not a list"));
        };
        let cell = state
            .lists
            .get(id)
            .ok_or_else(|| Unsupported::new("page items without their list"))?
            .clone();
        let name = typed_state_handle_name(map)
            .ok_or_else(|| Unsupported::new("a scan of a computed StateMap"))?;
        let symbolic = state.map(&name)?.clone();
        let Type::StateMap(key_ty, _) = resolve_struct_type(&map.ty) else {
            return Err(Unsupported::new(
                "a scan of something that is not a StateMap",
            ));
        };

        let ended = self.arena.not(*continues);
        let shorter = self.arena.lt(&cell.len, limit);
        let short = self.arena.implies(ended, shorter);

        // Every present key equals an active item.
        let mut bound = Vec::new();
        let mut domain = Vec::new();
        let key = Shaper {
            arena: &mut self.arena,
            facts: &mut domain,
        }
        .build(&key_ty, &mut |arena, _| {
            let term = arena.bound(SCALAR_SORT);
            bound.push(term);
            Poly::term(term)
        })?;
        let mut parts = Vec::new();
        key.key(&mut self.arena, &mut parts)?;
        let code = self.arena.select(symbolic.present, parts);
        let present = self.arena.eq(&code, &Poly::int(1));
        let mut listed = Vec::with_capacity(cell.items.len());
        for (at, item) in cell.items.iter().enumerate() {
            let Value::Product(pair) = item else {
                return Err(Unsupported::new(
                    "a page item that is not a key and a value",
                ));
            };
            let Some(item_key) = pair.first() else {
                return Err(Unsupported::new("a page item without a key"));
            };
            let position =
                i64::try_from(at).map_err(|_| Unsupported::new("page capacity is too large"))?;
            let active = self.arena.lt(&Poly::int(position), &cell.len);
            let same = Value::equal(&mut self.arena, item_key, &key)?;
            listed.push(self.arena.and(vec![active, same]));
        }
        domain.push(present);
        let antecedent = self.arena.and(domain);
        let listed = self.arena.or(listed);
        let body = self.arena.implies(antecedent, listed);
        let every = self.arena.forall(bound, body);
        let first = self.arena.not(*started);
        let whole: FormulaId = self.arena.and(vec![first, ended]);
        let complete = self.arena.implies(whole, every);

        state.path.extend([short, complete]);
        Ok(())
    }
}
