//! Symbolic machine state.

use super::value::{
    Leaf, Modelled, SCALAR_SORT, Shaper, Unsupported, Value, leaf_is_nonnegative, leaf_kinds,
};
use crate::semantic::{Type, TypedProgram, resolve_struct_type};
use kotodama_verify::term::{Arena, FormulaId, MapId, Poly};
use std::{collections::BTreeMap, ops::Range};

/// Fresh names for free constants, and the scalar kinds of those that come from the source.
#[derive(Debug, Default)]
pub(super) struct Fresh {
    count: u64,
    kinds: BTreeMap<String, Leaf>,
    /// Numbers of the names that stand for any value a clause or loop invariant allows, not only
    /// for the ones the program produces.
    abstracted: Vec<Range<u64>>,
}

impl Fresh {
    pub(super) fn name(&mut self, hint: &str) -> String {
        self.count += 1;
        format!("{hint}!{}", self.count)
    }

    fn typed(&mut self, hint: &str, kind: Leaf) -> String {
        let name = self.name(hint);
        self.kinds.insert(name.clone(), kind);
        name
    }

    /// Number of names so far.
    pub(super) const fn mark(&self) -> u64 {
        self.count
    }

    /// Every name made since the mark abstracts from what the program does.
    pub(super) fn abstracted_since(&mut self, mark: u64) -> Range<u64> {
        let range = mark + 1..self.count + 1;
        self.abstracted.push(range.clone());
        range
    }

    /// Whether the name abstracts from what the program does, except inside `own`.
    pub(super) fn is_abstracted(&self, name: &str, own: Option<&Range<u64>>) -> bool {
        let Some(number) = name
            .rsplit_once('!')
            .and_then(|(_, number)| number.parse().ok())
        else {
            return false;
        };
        !own.is_some_and(|own| own.contains(&number))
            && self.abstracted.iter().any(|range| range.contains(&number))
    }

    /// Scalar kind of a constant that stands for a source value.
    pub(super) fn kind(&self, name: &str) -> Option<Leaf> {
        self.kinds.get(name).copied()
    }
}

/// One durable `StateMap`: which keys are present, and one integer map per scalar leaf of the
/// value. An absent key reads as zero in every leaf map.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SymMap {
    pub(super) key: Type,
    pub(super) value: Type,
    pub(super) present: MapId,
    pub(super) leaves: Vec<MapId>,
    pub(super) kinds: Vec<Leaf>,
    /// The positions a bounded scan examines: those at entry, then every key this invocation wrote
    /// or deleted, in order. A deleted key keeps its position until the block ends, and a scan
    /// counts it (`ivm::state_scan`), so pages depend on this and not only on the present keys.
    /// Values are not part of it; a scan returns keys.
    pub(super) positions: Poly,
}

impl SymMap {
    /// One leaf map per scalar leaf of the value; a list has its length and every slot.
    fn kinds(value: &Type) -> Modelled<Vec<Leaf>> {
        leaf_kinds(value)
    }

    /// Arbitrary contents.
    pub(super) fn arbitrary(
        arena: &mut Arena,
        fresh: &mut Fresh,
        name: &str,
        key: &Type,
        value: &Type,
    ) -> Modelled<Self> {
        let kinds = Self::kinds(value)?;
        let present = arena.map_var(&fresh.name(&format!("{name}.present")), SCALAR_SORT, true);
        let positions =
            Poly::term(arena.var(&fresh.name(&format!("{name}.positions")), SCALAR_SORT));
        let leaves = kinds
            .iter()
            .enumerate()
            .map(|(index, kind)| {
                arena.map_var(
                    &fresh.typed(&format!("{name}.{index}"), *kind),
                    SCALAR_SORT,
                    leaf_is_nonnegative(*kind),
                )
            })
            .collect();
        Ok(Self {
            key: key.clone(),
            value: value.clone(),
            present,
            leaves,
            kinds,
            positions,
        })
    }

    /// No entries.
    pub(super) fn empty(arena: &mut Arena, key: &Type, value: &Type) -> Modelled<Self> {
        let kinds = Self::kinds(value)?;
        let empty = arena.map_empty(SCALAR_SORT);
        Ok(Self {
            key: key.clone(),
            value: value.clone(),
            present: empty,
            leaves: vec![empty; kinds.len()],
            kinds,
            positions: Poly::zero(),
        })
    }

    /// Presence of a key.
    pub(super) fn contains(
        &self,
        arena: &mut Arena,
        key: &[Poly],
        facts: &mut Vec<FormulaId>,
    ) -> FormulaId {
        let code = arena.select(self.present, key.to_vec());
        let zero = arena.eq_zero(&code);
        let one = arena.eq(&code, &Poly::int(1));
        let fact = arena.or(vec![zero, one]);
        facts.push(fact);
        one
    }

    /// Presence and value of a key.
    pub(super) fn get(
        &self,
        arena: &mut Arena,
        key: &[Poly],
        facts: &mut Vec<FormulaId>,
    ) -> Modelled<(FormulaId, Value)> {
        let present = self.contains(arena, key, facts);
        let leaves: Vec<Poly> = self
            .leaves
            .iter()
            .map(|leaf| arena.select(*leaf, key.to_vec()))
            .collect();
        // An absent key reads as zero.
        for leaf in &leaves {
            let zero = arena.eq_zero(leaf);
            let fact = arena.or(vec![present, zero]);
            facts.push(fact);
        }
        let mut admitted = Vec::new();
        let mut next = leaves.into_iter();
        let value = Shaper {
            arena,
            facts: &mut admitted,
        }
        .build(&self.value, &mut |_, _| {
            next.next().unwrap_or_else(Poly::zero)
        })?;
        // A stored value is an admitted value of its type.
        for fact in admitted {
            let fact = arena.implies(present, fact);
            facts.push(fact);
        }
        Ok((present, value))
    }

    /// Insert or replace.
    pub(super) fn set(&self, arena: &mut Arena, key: &[Poly], value: &Value) -> Modelled<Self> {
        let mut leaves = Vec::new();
        value.leaves(arena, &mut leaves)?;
        if leaves.len() != self.leaves.len() {
            return Err(Unsupported::new("a stored value has an unexpected shape"));
        }
        // Inactive payloads are stored as zero so equal values have equal leaves; this is only
        // relevant to `sum`, which requires a single numeric leaf anyway.
        let mut out = self.clone();
        out.present = arena.store(self.present, key.to_vec(), Poly::int(1));
        out.positions = self.position(arena, "set", key);
        out.leaves = self
            .leaves
            .iter()
            .zip(leaves)
            .map(|(map, leaf)| {
                if arena.integer_valued(&leaf) {
                    Ok(arena.store(*map, key.to_vec(), leaf))
                } else {
                    Err(Unsupported::new(
                        "a stored value is not a whole number of units",
                    ))
                }
            })
            .collect::<Modelled<_>>()?;
        Ok(out)
    }

    /// Remove.
    pub(super) fn remove(&self, arena: &mut Arena, key: &[Poly]) -> Self {
        let mut out = self.clone();
        out.present = arena.store(self.present, key.to_vec(), Poly::zero());
        out.positions = self.position(arena, "remove", key);
        out.leaves = self
            .leaves
            .iter()
            .map(|map| arena.store(*map, key.to_vec(), Poly::zero()))
            .collect();
        out
    }

    /// Positions after one more write of a key.
    fn position(&self, arena: &mut Arena, write: &str, key: &[Poly]) -> Poly {
        let function = arena.function(&format!("positions.{write}/{}", key.len() + 1), SCALAR_SORT);
        let mut args = Vec::with_capacity(key.len() + 1);
        args.push(self.positions.clone());
        args.extend_from_slice(key);
        arena.app(function, args)
    }

    pub(super) fn ite(arena: &mut Arena, cond: FormulaId, then: &Self, els: &Self) -> Self {
        let mut out = then.clone();
        out.present = arena.map_ite(cond, then.present, els.present);
        out.positions = arena.ite(cond, then.positions.clone(), els.positions.clone());
        out.leaves = then
            .leaves
            .iter()
            .zip(&els.leaves)
            .map(|(a, b)| arena.map_ite(cond, *a, *b))
            .collect();
        out
    }
}

/// A conservative summary of every possible prior effect trace.
/// Empty has no effects. Only permits calls to one symbolic address and
/// one authenticated artifact. Any direct queue operation closes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Receiver {
    Empty,
    Only(iroha_crypto::Hash, Poly),
    Closed,
}

impl Receiver {
    pub(super) fn meet(&self, other: &Self) -> Self {
        if self == other || matches!(other, Self::Empty) {
            return self.clone();
        }
        if matches!(self, Self::Empty) {
            return other.clone();
        }
        Self::Closed
    }
}
/// The ledger as this invocation's queued effects leave it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Ledger {
    /// Global-scope balances, keyed by account and definition, in units.
    pub(super) balance: MapId,
    /// Restricted balances, keyed by account, definition and data space, in units.
    pub(super) partition: MapId,
    /// Projected definition policy. An unmodelled effect may replace a definition.
    policy: MapId,
    /// CoreHost's synchronous definition lookup, including earlier queued registrations.
    /// Nonpositive denotes absence, one global, and larger values restricted.
    pub(super) transfer_scope: MapId,
    /// Definition totals, keyed by definition, in units.
    pub(super) supply: MapId,
    /// NFT owners, keyed by NFT.
    pub(super) nft_owner: MapId,
    /// The instructions queued so far, as a term that determines the whole sequence. Balances say
    /// what a sequence does together; this says what it consists of.
    pub(super) queued: Poly,
    /// True while the trace contains only ordinary transfers and views.
    /// The receiver summary tracks the separate repeated-call case.
    pub(super) dispatchable: bool,
    pub(super) receiver: Receiver,
}

impl Ledger {
    /// Whether committed movements of this definition use data space partitions.
    pub(super) fn restricted(&self, arena: &mut Arena, definition: &Poly) -> FormulaId {
        let policy = arena.select(self.policy, vec![definition.clone()]);
        let global = arena.eq_zero(&policy);
        arena.not(global)
    }

    /// Record one effect, retaining the entire prefix even for rolled-back views.
    fn append(&mut self, arena: &mut Arena, label: &str, args: &[Poly]) {
        let symbol = arena.function(&format!("queued:{label}/{}", args.len()), SCALAR_SORT);
        let mut all = vec![self.queued.clone()];
        all.extend_from_slice(args);
        self.queued = arena.app(symbol, all);
    }

    /// A view does not commit a new child state. A mutating child
    /// requires the receiver check for every subsequent call.
    pub(super) fn record_child(
        &mut self,
        arena: &mut Arena,
        label: &str,
        args: &[Poly],
        view: bool,
    ) {
        self.append(arena, label, args);
        self.dispatchable &= view;
    }

    /// Record one queued instruction.
    pub(super) fn queue(&mut self, arena: &mut Arena, label: &str, args: &[Poly]) {
        self.append(arena, label, args);
        self.receiver = Receiver::Closed;
        self.dispatchable &= label
            == kotodama_surface::builtins::Builtin::TransferAsset.source_name()
            && args.len() == 4;
    }

    /// The ledger at entry: the invocation's snapshot, whose balances and totals are nonnegative.
    pub(super) fn arbitrary(arena: &mut Arena, fresh: &mut Fresh) -> Self {
        Self::fresh(arena, fresh, true)
    }

    /// The ledger after effects the model does not follow. The projection counts principal
    /// movements only (fees and admission charges are not in it), so after them a balance or total
    /// of the projection can be negative.
    pub(super) fn unrestricted(arena: &mut Arena, fresh: &mut Fresh) -> Self {
        Self::fresh(arena, fresh, false)
    }

    fn fresh(arena: &mut Arena, fresh: &mut Fresh, nonnegative: bool) -> Self {
        Self {
            balance: arena.map_var(&fresh.name("ledger.balance"), SCALAR_SORT, nonnegative),
            partition: arena.map_var(&fresh.name("ledger.partition"), SCALAR_SORT, nonnegative),
            policy: arena.map_var(&fresh.name("ledger.policy"), SCALAR_SORT, false),
            transfer_scope: arena.map_var(&fresh.name("ledger.transfer_scope"), SCALAR_SORT, false),
            supply: arena.map_var(&fresh.name("ledger.supply"), SCALAR_SORT, nonnegative),
            nft_owner: arena.map_var(&fresh.name("ledger.nft_owner"), SCALAR_SORT, false),
            dispatchable: true,
            receiver: Receiver::Empty,
            queued: Poly::term(arena.var(&fresh.name("ledger.queued"), SCALAR_SORT)),
        }
    }

    fn ite(arena: &mut Arena, cond: FormulaId, then: &Self, els: &Self) -> Self {
        Self {
            balance: arena.map_ite(cond, then.balance, els.balance),
            partition: arena.map_ite(cond, then.partition, els.partition),
            policy: arena.map_ite(cond, then.policy, els.policy),
            transfer_scope: arena.map_ite(cond, then.transfer_scope, els.transfer_scope),
            supply: arena.map_ite(cond, then.supply, els.supply),
            nft_owner: arena.map_ite(cond, then.nft_owner, els.nft_owner),
            dispatchable: then.dispatchable && els.dispatchable,
            receiver: then.receiver.meet(&els.receiver),
            queued: arena.ite(cond, then.queued.clone(), els.queued.clone()),
        }
    }
}

/// Durable state and effect ledger.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Durable {
    pub(super) scalars: BTreeMap<String, Value>,
    pub(super) maps: BTreeMap<String, SymMap>,
    pub(super) ledger: Ledger,
}

/// Visit every durable scalar and map of the program under its flattened name.
pub(super) fn declared_state(
    program: &TypedProgram,
    visit: &mut dyn FnMut(&str, &Type) -> Modelled<()>,
) -> Modelled<()> {
    fn walk(
        name: &str,
        ty: &Type,
        visit: &mut dyn FnMut(&str, &Type) -> Modelled<()>,
    ) -> Modelled<()> {
        let ty = resolve_struct_type(ty);
        let children: Vec<Type> = match &ty {
            Type::Struct { fields, .. } => fields.iter().map(|(_, ty)| ty.clone()).collect(),
            Type::Tuple(items) => items.iter().cloned().collect(),
            _ => Vec::new(),
        };
        if !children.is_empty() && crate::policy::type_contains_state_map(&ty) {
            for (index, child) in children.iter().enumerate() {
                walk(&format!("{name}#{index}"), child, visit)?;
            }
            return Ok(());
        }
        visit(name, &ty)
    }
    for state in &program.states {
        walk(&state.name, &state.ty, visit)?;
    }
    Ok(())
}

impl Durable {
    /// Arbitrary typed storage with either an invocation ledger or a pending effect projection.
    /// Choose the ledger at allocation so both cases consume the same fresh names.
    pub(super) fn arbitrary(
        arena: &mut Arena,
        fresh: &mut Fresh,
        program: &TypedProgram,
        facts: &mut Vec<FormulaId>,
        ledger: fn(&mut Arena, &mut Fresh) -> Ledger,
    ) -> Modelled<Self> {
        let mut scalars = BTreeMap::new();
        let mut maps = BTreeMap::new();
        declared_state(program, &mut |name, ty| {
            if let Type::StateMap(key, value) = ty {
                maps.insert(
                    name.to_owned(),
                    SymMap::arbitrary(arena, fresh, name, key, value)?,
                );
            } else {
                let value = fresh_value(arena, fresh, ty, name, facts)?;
                scalars.insert(name.to_owned(), value);
            }
            Ok(())
        })?;
        let ledger = ledger(arena, fresh);
        Ok(Self {
            scalars,
            maps,
            ledger,
        })
    }

    /// State of a contract address at which no code has ever run: empty maps. Scalars do not exist
    /// yet; the compiler's definite-initialization check rejects reading them first.
    pub(super) fn initial(
        arena: &mut Arena,
        fresh: &mut Fresh,
        program: &TypedProgram,
        facts: &mut Vec<FormulaId>,
    ) -> Modelled<Self> {
        let mut out = Self::arbitrary(arena, fresh, program, facts, Ledger::arbitrary)?;
        for map in out.maps.values_mut() {
            *map = SymMap::empty(arena, &map.key.clone(), &map.value.clone())?;
        }
        Ok(out)
    }

    fn ite(arena: &mut Arena, cond: FormulaId, then: &Self, els: &Self) -> Modelled<Self> {
        let mut scalars = BTreeMap::new();
        for (name, value) in &then.scalars {
            if let Some(other) = els.scalars.get(name) {
                scalars.insert(name.clone(), Value::ite(arena, cond, value, other)?);
            }
        }
        let mut maps = BTreeMap::new();
        for (name, map) in &then.maps {
            if let Some(other) = els.maps.get(name) {
                maps.insert(name.clone(), SymMap::ite(arena, cond, map, other));
            }
        }
        Ok(Self {
            scalars,
            maps,
            ledger: Ledger::ite(arena, cond, &then.ledger, &els.ledger),
        })
    }
}

/// A fresh admitted value.
pub(super) fn fresh_value(
    arena: &mut Arena,
    fresh: &mut Fresh,
    ty: &Type,
    hint: &str,
    facts: &mut Vec<FormulaId>,
) -> Modelled<Value> {
    Shaper { arena, facts }.build(ty, &mut |arena, kind| {
        Poly::term(arena.var(&fresh.typed(hint, kind), SCALAR_SORT))
    })
}

/// The list a `Value::ListRef` handle denotes. Every copy of a handle denotes the same cell, as
/// every copy of a List handle denotes the same list at run time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ListCell {
    /// Element type.
    pub(super) element: Type,
    /// Number of active elements.
    pub(super) len: Poly,
    /// One slot per unit of static capacity. Slots at or after `len` are inactive.
    pub(super) items: Vec<Value>,
}

impl ListCell {
    fn ite(arena: &mut Arena, cond: FormulaId, then: &Self, els: &Self) -> Modelled<Self> {
        if then == els {
            return Ok(then.clone());
        }
        if then.items.len() != els.items.len() {
            return Err(Unsupported::new("one List has two capacities"));
        }
        Ok(Self {
            element: then.element.clone(),
            len: arena.ite(cond, then.len.clone(), els.len.clone()),
            items: then
                .items
                .iter()
                .zip(&els.items)
                .map(|(a, b)| Value::ite(arena, cond, a, b))
                .collect::<Modelled<_>>()?,
        })
    }
}

/// One symbolic execution state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct State {
    pub(super) locals: BTreeMap<String, Value>,
    /// State-handle parameters and the durable names they denote.
    pub(super) handles: BTreeMap<String, String>,
    pub(super) durable: Durable,
    /// The lists of this invocation, by handle.
    pub(super) lists: BTreeMap<u32, ListCell>,
    /// Facts the program itself established.
    pub(super) path: Vec<FormulaId>,
    /// Facts that hold when the queued effects apply.
    pub(super) commit: Vec<FormulaId>,
}

impl State {
    /// Durable name of a state handle or state identifier.
    pub(super) fn durable_name(&self, name: &str) -> String {
        let (root, rest) = name
            .split_once('#')
            .map_or((name, ""), |(root, rest)| (root, rest));
        match self.handles.get(root) {
            Some(target) if rest.is_empty() => target.clone(),
            Some(target) => format!("{target}#{rest}"),
            None => name.to_owned(),
        }
    }

    pub(super) fn map(&self, name: &str) -> Modelled<&SymMap> {
        let name = self.durable_name(name);
        self.durable
            .maps
            .get(&name)
            .ok_or_else(|| Unsupported::new(format!("`{name}` is not a modelled StateMap")))
    }

    /// Join two branches of one condition. `path` and `commit` are the fact counts before the
    /// branch.
    pub(super) fn merge(
        arena: &mut Arena,
        cond: FormulaId,
        (path, commit): (usize, usize),
        then: &Self,
        els: &Self,
    ) -> Modelled<Self> {
        let mut locals = BTreeMap::new();
        for (name, value) in &then.locals {
            if let Some(other) = els.locals.get(name) {
                locals.insert(name.clone(), Value::ite(arena, cond, value, other)?);
            }
        }
        let negated = arena.not(cond);
        let mut join = |base: usize, a: &[FormulaId], b: &[FormulaId]| {
            let mut out = a[..base].to_vec();
            for fact in &a[base..] {
                if *fact != cond {
                    out.push(arena.implies(cond, *fact));
                }
            }
            for fact in &b[base..] {
                if *fact != negated {
                    out.push(arena.implies(negated, *fact));
                }
            }
            out
        };
        let joined_path = join(path, &then.path, &els.path);
        let joined_commit = join(commit, &then.commit, &els.commit);
        // A handle that both branches hold denotes one cell; a cell only one branch allocated is
        // reachable only from values that branch produced.
        let mut lists = els.lists.clone();
        for (id, cell) in &then.lists {
            let joined = match els.lists.get(id) {
                Some(other) => ListCell::ite(arena, cond, cell, other)?,
                None => cell.clone(),
            };
            lists.insert(*id, joined);
        }
        Ok(Self {
            locals,
            handles: then.handles.clone(),
            durable: Durable::ite(arena, cond, &then.durable, &els.durable)?,
            lists,
            path: joined_path,
            commit: joined_commit,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Positions follow which keys were written and how, in order, but not the values.
    #[test]
    fn positions_follow_written_keys_not_values() {
        let mut arena = Arena::new();
        let mut fresh = Fresh::default();
        let map = SymMap::arbitrary(&mut arena, &mut fresh, "points", &Type::Int, &Type::Int)
            .expect("modelled");
        let empty = SymMap::empty(&mut arena, &Type::Int, &Type::Int).expect("modelled");
        assert_ne!(map.positions, empty.positions);
        let key = [Poly::int(7)];
        let one = map
            .set(&mut arena, &key, &Value::Scalar(Poly::int(1)))
            .expect("stored");
        let two = map
            .set(&mut arena, &key, &Value::Scalar(Poly::int(2)))
            .expect("stored");
        assert_eq!(one.positions, two.positions);
        assert_ne!(one.positions, map.positions);
        // A removal leaves a position: it is not the map before the write.
        let removed = one.remove(&mut arena, &key);
        assert_ne!(removed.positions, map.positions);
        assert_ne!(removed.positions, one.positions);
        let other = map
            .set(&mut arena, &[Poly::int(8)], &Value::Scalar(Poly::int(1)))
            .expect("stored");
        assert_ne!(other.positions, one.positions);
        let cond = arena.bool_var("c");
        let joined = SymMap::ite(&mut arena, cond, &one, &map);
        assert_eq!(
            joined.positions,
            arena.ite(cond, one.positions.clone(), map.positions.clone())
        );
    }
}
