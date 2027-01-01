#!/usr/bin/env python3
"""Check the Rust registry, captured execution context and activation guard against their Lean projection."""
from __future__ import annotations

import argparse
from pathlib import Path
import re

from parliament_activation_rust import capture
from sumeragi_rust_source import _declaration, _source_code, read_body

ROOT = Path(__file__).resolve().parents[2]
OUTPUT = ROOT / "formal/lean/ParliamentUpgrade/ObligationRustSource.lean"
DATA = "crates/iroha_data_model/src/runtime/obligation.rs"
REGISTRY = "crates/iroha_core/src/runtime/obligations/registry.rs"
CORE = "crates/iroha_core/src/runtime/obligations.rs"

NATIVE = "crates/iroha_core/src/runtime/native_amx_capture.rs"
FUNDING = "crates/iroha_core/src/runtime/native_amx_capture/funding.rs"
RETAINED = "crates/iroha_core/src/sumeragi/amx/native/retained.rs"
AMX = "crates/iroha_core/src/sumeragi/amx/mod.rs"

# Complete tokens of each projected function (including the success and refusal continuations).
# Once the registry returned a gap, stranded has already returned, so its remaining native
# classes are safely summarized by their final answer on the no-gap path.
RULES = {
    "live": (DATA, 'ObligationRecordV1', 'pub fn is_live(', """
        pub fn is_live(&self, now_ms: u64) -> bool {
                now_ms $time:tt self.expires_ms && self.terminal_effects.iter().$quantifier:ident(|effect| !effect.performed)
            }"""),
    "census": (REGISTRY, None, 'pub(super) fn live_captures(', """
        pub(super) fn live_captures(
            world: &crate::state::WorldTransaction<'_, '_>,
            now_ms: u64,
        ) -> Vec<(CompletionCaptureV1, usize)> {
            let mut captures: Vec<(CompletionCaptureV1, usize)> = Vec::new();
            for (_, record) in world.runtime_obligations.iter() {
                if !record.is_live(now_ms) {
                    continue;
                }
                match captures
                    .iter_mut()
                    .find(|(capture, _)| *capture == record.capture)
                {
                    Some((_, count)) => *count += 1,
                    None => captures.push((record.capture.clone(), 1)),
                }
            }
            captures
        }"""),
    "gap": (REGISTRY, None, 'pub(super) fn closure_gap(', """
        pub(super) fn closure_gap(
            predecessor: &RootSelectionV1,
            successor: &RootSelectionV1,
            published: &impl DefinitionLookup,
            captures: &[(CompletionCaptureV1, usize)],
        ) -> Option<String> {
            captures.iter().find_map(|(capture, count)| {
                let context = match capture.execution_selection(successor, published) {
                    Ok(context) => context,
                    Err(error) => return Some(format!("{count} live registered obligations: {error}")),
                };
                let reason = match capture.broken_by(predecessor, &context, published) {
                    Ok(reason) => reason,
                    Err(error) => Some(error.to_string()),
                }?;
                Some(format!("{count} live registered obligations: {reason}"))
            })
        }"""),
    "counted": (CORE, 'LiveObligations', 'pub(crate) fn with_registered(', """
        pub(crate) fn with_registered(
                mut self,
                world: &crate::state::WorldTransaction<'_, '_>,
                now_ms: u64,
            ) -> Self {
                self.registered = registry::live_captures(world, now_ms);
                self
            }"""),
    "empty": (CORE, 'LiveObligations', 'pub(crate) fn is_empty(&self)', """
        pub(crate) fn is_empty(&self) -> bool {
                !self.economics
                    && self.sorafs_authorities == 0
                    && self.orderbook_custody == 0
                    && self.registered.is_empty()
                    && self.captured_escrows.is_empty()
                    && self.captured_amx.is_empty()
                    && self.captured_game.is_empty()
                    && Class::ALL.into_iter().all(|class| self.count(class) == 0)
            }"""),
    "stranded": (CORE, None, 'pub fn stranded(', """
        pub fn stranded(
            predecessor: &RootSelectionV1,
            successor: &RootSelectionV1,
            published: &impl DefinitionLookup,
            live: &LiveObligations,
        ) -> Option<String> {
            if live.is_empty() {
                return None;
            }
            if live.orderbook_custody != 0
                && let Some(reason) = super::native_escrow_capture::orderbook_admission_gap(successor)
            {
                return Some(format!(
                    "{} live orderbook custody obligations: {reason}",
                    live.orderbook_custody
                ));
            }
            if let Some(reason) = registry::closure_gap(predecessor, successor, published, &live.registered)
            {
                return Some(reason);
            }
            if let Some(reason) = super::native_escrow_capture::closure_gap(
                predecessor,
                successor,
                published,
                &live.captured_escrows,
            ) {
                return Some(reason);
            }
            if let Some(reason) = super::native_amx_capture::closure_gap(
                predecessor,
                successor,
                published,
                &live.captured_amx,
            ) {
                return Some(reason);
            }
            if let Some(reason) = super::native_game_capture::closure_gap(
                predecessor,
                successor,
                published,
                &live.captured_game,
            ) {
                return Some(reason);
            }
            if live.economics
                && let Some(reason) = closure_gap(
                    predecessor,
                    successor,
                    published,
                    &[iroha_data_model::isi::producer_finance::ExecuteEconomicOperationV1::WIRE_ID],
                    false,
                )
            {
                return Some(format!(
                    "live economic obligations require their servicing path: {reason}"
                ));
            }
            @other_obligations@
        }"""),
    "context_entry": (DATA, 'CompletionCaptureV1', 'pub fn execution_selection(', """
        pub fn execution_selection(
                &self,
                current: &RootSelectionV1,
                lookup: &impl DefinitionLookup,
            ) -> Result<RootSelectionV1, ObligationError> {
                self.execution_selection_with(current, lookup, &mut OrdinaryStorage)
            }"""),
    "ordinary_storage": (DATA, None, 'impl ExecutionSelectionStorage for OrdinaryStorage', """
        impl ExecutionSelectionStorage for OrdinaryStorage {
            type Error = ObligationError;
            fn dependency_scratch(&self) -> Option<ExecutionScratch<'_, Self::Error>> {
                None
            }
            fn begin(&mut self, _: usize) -> Result<(), Self::Error> {
                Ok(())
            }
            fn array<T>(&mut self, len: usize) -> Result<Vec<T>, Self::Error> {
                Ok(Vec::with_capacity(len))
            }
        }"""),
    "native_overflow": (FUNDING, None, 'fn overflow(', """
        fn overflow() -> Error {
            NativeAmxAdmissionError::from(AllocationRefusal::DemandOverflow).into()
        }"""),
    "native_start": (FUNDING, "impl Storage<'_>", 'fn start(', """
        fn start(&mut self, arrays: usize, wires: usize) -> Result<(), Error> {
                let count = arrays.checked_add(wires).ok_or_else(overflow)?;
                self.charges = Some(Charges(
                    ChargedBuffer::new(count, self.budget).map_err(NativeAmxAdmissionError::from)?,
                ));
                Ok(())
            }"""),
    "native_storage": (FUNDING, None, "impl ExecutionSelectionStorage for Storage<'_>", """
        impl ExecutionSelectionStorage for Storage<'_> {
            type Error = Error;

            fn dependency_scratch(&self) -> Option<ExecutionScratch<'_, Error>> {
                Some((self.budget, |error| {
                    NativeAmxAdmissionError::from(error).into()
                }))
            }

            fn begin(&mut self, bindings: usize) -> Result<(), Error> {
                self.start(4, bindings)
            }

            fn array<T>(&mut self, len: usize) -> Result<Vec<T>, Error> {
                let layout = Layout::array::<T>(len).map_err(|_| overflow())?;
                let charge = self
                    .budget
                    .try_reserve(layout)
                    .map_err(NativeAmxAdmissionError::from)?
                    .try_split(layout)
                    .expect("reserved the exact layout");
                let mut values = Vec::new();
                values.try_reserve_exact(len).map_err(|_| {
                    NativeAmxAdmissionError::from(ChargedBufferError::Allocator {
                        requested_bytes: layout.size(),
                    })
                })?;
                self.charges
                    .as_mut()
                    .expect("started before materialization")
                    .0
                    .push_reserved(charge);
                Ok(values)
            }
        }"""),
    "native_context": (FUNDING, None, 'pub(super) fn context(', """
        pub(super) fn context(
            canonical: &RootSelectionV1,
            definitions: &impl DefinitionLookup,
            capture: &CompletionCaptureV1,
            budget: &AllocationBudget,
        ) -> Result<Context, Error> {
            let mut storage = Storage {
                budget,
                charges: None,
            };
            let selection = capture.execution_selection_with(canonical, definitions, &mut storage)?;
            Ok(Context {
                selection,
                _charges: storage.finish(),
            })
        }"""),
    "native_buffer_error": (RETAINED, None, 'impl From<ChargedBufferError> for GraphError', """
        impl From<ChargedBufferError> for GraphError {
            fn from(error: ChargedBufferError) -> Self {
                match error {
                    ChargedBufferError::Admission(error) => Self::Admission(error),
                    ChargedBufferError::Allocator { requested_bytes } => Self::Allocator {
                        bytes: requested_bytes,
                    },
                }
            }
        }"""),
    "native_instruction": (NATIVE, 'Error', 'fn into_instruction(', """
        fn into_instruction(self, tx: &mut StateTransaction<'_, '_>) -> InstructionError {
                match self {
                    Self::Rejected(error) => error,
                    Self::Amx(error) => crate::sumeragi::amx::amx_error(&error, tx),
                    Self::Graph(error) => {
                        let failure = InstructionError::InvariantViolation(error.to_string().into());
                        tx.arm_local_storage_refusal(crate::state::StateStorageAdmissionError::NativeAmx(
                            error,
                        ));
                        failure
                    }
                }
            }"""),
    "native_finalizer": (AMX, None, 'impl From<crate::runtime::native_amx_capture::Error> for AmxWriteError', """
        impl From<crate::runtime::native_amx_capture::Error> for AmxWriteError {
            fn from(error: crate::runtime::native_amx_capture::Error) -> Self {
                use crate::runtime::native_amx_capture::Error as CaptureError;
                match error {
                    CaptureError::Graph(original) => Self::Graph(original),
                    CaptureError::Amx(original) => Self::Record(original),
                    CaptureError::Rejected(error) => Self::Record(AmxError::Encoding(error.to_string())),
                }
            }
        }"""),
    "context": (DATA, 'CompletionCaptureV1', 'pub fn execution_selection_with<', """
        pub fn execution_selection_with<S: ExecutionSelectionStorage>(
                &self,
                current: &RootSelectionV1,
                lookup: &impl DefinitionLookup,
                storage: &mut S,
            ) -> Result<RootSelectionV1, S::Error> {
                self.validate()?;
                if (self.kernel, self.commitment_profile, self.services_profile)
                    != (
                        current.kernel,
                        current.commitment_profile,
                        current.services_profile,
                    )
                {
                    return Err(ObligationError::ExecutionContext(
                        "the kernel, commitment or execution services profile changed".into(),
                    )
                    .into());
                }
                let closure = self.selection_closure(lookup, storage)?;
                let mut active_count = 0;
                let mut storage_count = 0;
                let mut binding_count = 0;
                for id in closure.iter() {
                    match lookup
                        .definition(id)
                        .ok_or(ObligationError::Unpublished(*id))?
                    {
                        DefinitionDescriptorV1::Kernel(_)
                        | DefinitionDescriptorV1::CommitmentProfile(_)
                        | DefinitionDescriptorV1::ServicesProfile(_) => {}
                        DefinitionDescriptorV1::Storage(_) => storage_count += 1,
                        DefinitionDescriptorV1::Interface(_) => {
                            active_count += 1;
                            binding_count += 1;
                        }
                        _ => active_count += 1,
                    }
                }
                let retained = || {
                    current
                        .restrictions
                        .iter()
                        .filter(|entry| closure.contains(&entry.definition))
                };
                storage.begin(binding_count)?;
                let mut active = storage.array(active_count)?;
                let mut installed_storage = storage.array(storage_count)?;
                let mut bindings = storage.array(binding_count)?;
                let mut restrictions = storage.array(retained().count())?;
                restrictions.extend(retained().cloned());
                for id in closure.iter() {
                    let descriptor = lookup
                        .definition(id)
                        .ok_or(ObligationError::Unpublished(*id))?;
                    match descriptor {
                        DefinitionDescriptorV1::Kernel(_)
                        | DefinitionDescriptorV1::CommitmentProfile(_)
                        | DefinitionDescriptorV1::ServicesProfile(_) => continue,
                        DefinitionDescriptorV1::Storage(_) => {
                            if current.installed_storage.binary_search(id).$storage_missing:ident() {
                                return Err(ObligationError::ExecutionContext(format!(
                                    "captured storage {id} is no longer installed"
                                ))
                                .into());
                            }
                            installed_storage.push(*id);
                        }
                        _ => {
                            if current.active.binary_search(id).$active_missing:ident() {
                                return Err(ObligationError::ExecutionContext(format!(
                                    "captured definition {id} is no longer active"
                                ))
                                .into());
                            }
                            active.push(*id);
                            if let DefinitionDescriptorV1::Interface(interface) = descriptor {
                                let implementation = self
                                    .implementation_for(&interface.wire_id, id, lookup)
                                    .ok_or_else(|| ObligationError::Unbound(interface.wire_id.clone()))?;
                                let mut bytes = storage.array(interface.wire_id.len())?;
                                bytes.extend_from_slice(interface.wire_id.as_bytes());
                                bindings.push(BindingV1 {
                                    wire_id: String::from_utf8(bytes).expect("copied a valid wire ID"),
                                    interface: *id,
                                    implementation,
                                });
                            }
                        }
                    }
                }
                bindings.sort_unstable_by(|left, right| left.wire_id.cmp(&right.wire_id));
                let selection = RootSelectionV1 {
                    kernel: self.kernel,
                    commitment_profile: self.commitment_profile,
                    services_profile: self.services_profile,
                    installed_storage,
                    active,
                    bindings,
                    restrictions,
                    completion_closures: Vec::new(),
                };
                selection
                    .check_closure(lookup)
                    .map_err(|error| ObligationError::ExecutionContext(error.to_string()))?;
                Ok(selection)
            }"""),
    "ordinary_broken": (DATA, 'CompletionCaptureV1', 'pub fn broken_by(', """
        pub fn broken_by(
                &self,
                predecessor: &RootSelectionV1,
                successor: &RootSelectionV1,
                lookup: &impl DefinitionLookup,
            ) -> Result<Option<String>, ObligationError> {
                self.broken_by_with(predecessor, successor, lookup, &OrdinaryStorage)
            }"""),
    "broken": (DATA, 'CompletionCaptureV1', 'pub fn broken_by_with<', """
        pub fn broken_by_with<S: ExecutionSelectionStorage>(
                &self,
                predecessor: &RootSelectionV1,
                successor: &RootSelectionV1,
                lookup: &impl DefinitionLookup,
                storage: &S,
            ) -> Result<Option<String>, S::Error> {
                let closure = self.selection_closure(lookup, storage)?;
                for definition in closure.iter() {
                    if executes($before:ident, definition) && !executes($after:ident, definition) {
                        return Ok(Some(format!(
                            "needs {definition}, which is inactive or disabled"
                        )));
                    }
                    let Some(DefinitionDescriptorV1::Interface(interface)) = lookup.definition(definition)
                    else {
                        continue;
                    };
                    let Some(captured) = self.implementation_for(&interface.wire_id, definition, lookup)
                    else {
                        continue;
                    };
                    let bound = binding(&successor.bindings, &interface.wire_id);
                    if bound.is_none_or(|bound| {
                        bound.interface $iface_cmp:tt *definition || bound.implementation $impl_cmp:tt captured
                    }) {
                        return Ok(Some(format!(
                            "{} is no longer bound as the obligation captured it",
                            interface.wire_id
                        )));
                    }
                }
                Ok(None)
            }"""),
    "implementation": (DATA, 'CompletionCaptureV1', 'pub fn implementation_for(', """
        pub fn implementation_for(
                &self,
                wire_id: &str,
                interface: &DefinitionId,
                lookup: &impl DefinitionLookup,
            ) -> Option<DefinitionId> {
                if let Some(bound) =
                    binding(&self.terminal, wire_id).or_else(|| binding(&self.nested, wire_id))
                {
                    return (bound.interface == *interface).then_some(bound.implementation);
                }
                let default = self.default_implementation?;
                match lookup.definition(&default) {
                    Some(DefinitionDescriptorV1::Implementation(implementation)) => {
                        let EntrypointV1::Instructions(interfaces) = &implementation.entrypoint else {
                            return None;
                        };
                        interfaces
                            .binary_search(interface)
                            .is_ok()
                            .then_some(default)
                    }
                    _ => None,
                }
            }"""),
    "binding": (DATA, None, "fn binding<'a>(", """
        fn binding<'a>(bindings: &'a [BindingV1], wire_id: &str) -> Option<&'a BindingV1> {
            bindings
                .binary_search_by(|binding| binding.wire_id.as_str().cmp(wire_id))
                .ok()
                .map(|index| &bindings[index])
        }"""),
    "executes": (DATA, None, 'fn executes(', """
        fn executes(selection: &RootSelectionV1, definition: &DefinitionId) -> bool {
            let disabled = selection
                .restrictions
                .binary_search_by(|entry| entry.definition.cmp(definition))
                .is_ok_and(|index| {
                    matches!(
                        selection.restrictions[index].restriction,
                        RestrictionV1::Disabled(_)
                    )
                });
            let retained = *definition == selection.kernel
                || *definition == selection.commitment_profile
                || *definition == selection.services_profile
                || selection.active.binary_search(definition).is_ok()
                || selection
                    .installed_storage
                    .binary_search(definition)
                    .is_ok();
            retained && !disabled
        }"""),
    "selection_ids": (DATA, None, 'impl SelectionClosure', """
        impl SelectionClosure {
            fn iter(&self) -> impl Iterator<Item = &DefinitionId> {
                let (tree, slice) = match self {
                    Self::Ordinary(tree) => (Some(tree), &[][..]),
                    Self::Charged(ids) => (None, ids.as_slice()),
                };
                tree.into_iter().flatten().chain(slice)
            }

            fn contains(&self, id: &DefinitionId) -> bool {
                match self {
                    Self::Ordinary(tree) => tree.contains(id),
                    Self::Charged(ids) => ids.as_slice().binary_search(id).is_ok(),
                }
            }
        }"""),
    "push_dependency": (DATA, None, 'fn push_dependency(', """
        fn push_dependency(
            ids: &mut ChargedBuffer<DefinitionId>,
            id: DefinitionId,
            budget: &AllocationBudget,
        ) -> Result<(), ChargedBufferError> {
            if ids.as_slice().len() == ids.capacity() {
                let capacity = ids
                    .capacity()
                    .checked_mul(2)
                    .ok_or(AllocationRefusal::DemandOverflow)?
                    .max(1);
                let mut replacement = ChargedBuffer::new(capacity, budget)?;
                for &existing in ids.as_slice() {
                    replacement.push_reserved(existing);
                }
                *ids = replacement;
            }
            ids.push_reserved(id);
            Ok(())
        }"""),
    "discover_dependency": (DATA, None, 'fn discover_dependency(', """
        fn discover_dependency(
            seen: &mut ChargedBuffer<DefinitionId>,
            id: DefinitionId,
            budget: &AllocationBudget,
        ) -> Result<bool, ChargedBufferError> {
            let mut end = seen.as_slice().len();
            while end != 0 {
                let start = end & (end - 1);
                if seen.as_slice()[start..end].binary_search(&id).is_ok() {
                    return Ok(false);
                }
                end = start;
            }
            push_dependency(seen, id, budget)?;
            let len = seen.as_slice().len();
            let start = len & (len - 1);
            seen.as_mut_slice()[start..].sort_unstable();
            Ok(true)
        }"""),
    "walk_dependencies": (DATA, 'CompletionCaptureV1', 'fn walk_dependencies<', """
        fn walk_dependencies<W, E: From<ObligationError>>(
                &self,
                lookup: &impl DefinitionLookup,
                pending: &mut W,
                mut enqueue: impl FnMut(&mut W, DefinitionId) -> Result<(), E>,
                mut pop: impl FnMut(&mut W) -> Option<DefinitionId>,
            ) -> Result<(), E> {
                for id in [self.kernel, self.commitment_profile, self.services_profile]
                    .into_iter()
                    .chain(self.host_profiles.iter().copied())
                    .chain(self.default_implementation)
                    .chain(
                        self.terminal
                            .iter()
                            .chain(&self.nested)
                            .flat_map(|bound| [bound.interface, bound.implementation]),
                    )
                {
                    enqueue(pending, id)?;
                }
                while let Some(definition) = pop(pending) {
                    let descriptor = lookup
                        .definition(&definition)
                        .ok_or(ObligationError::Unpublished(definition))?;
                    for (_, id) in descriptor.typed_dependencies() {
                        enqueue(pending, id)?;
                    }
                }
                Ok(())
            }"""),
    "selection_closure": (DATA, 'CompletionCaptureV1', 'fn selection_closure<', """
        fn selection_closure<S: ExecutionSelectionStorage>(
                &self,
                lookup: &impl DefinitionLookup,
                storage: &S,
            ) -> Result<SelectionClosure, S::Error> {
                let Some((budget, refused)) = storage.dependency_scratch() else {
                    return Ok(SelectionClosure::Ordinary(self.closure(lookup)?));
                };
                let mut seen = ChargedBuffer::new(4, budget).map_err(refused)?;
                self.extend_closure(lookup, &mut seen, (budget, refused))?;
                Ok(SelectionClosure::Charged(seen))
            }"""),
    "extend_closure": (DATA, 'CompletionCaptureV1', 'pub fn extend_closure<', """
        pub fn extend_closure<E: From<ObligationError>>(
                &self,
                lookup: &impl DefinitionLookup,
                ids: &mut ChargedBuffer<DefinitionId>,
                (budget, refused): ExecutionScratch<'_, E>,
            ) -> Result<(), E> {
                let mut pending = ChargedBuffer::new(4, budget).map_err(refused)?;
                self.walk_dependencies(
                    lookup,
                    &mut pending,
                    |pending, id| {
                        if discover_dependency(ids, id, budget).map_err(refused)? {
                            push_dependency(pending, id, budget).map_err(refused)?;
                        }
                        Ok::<(), E>(())
                    },
                    ChargedBuffer::pop,
                )?;
                ids.as_mut_slice().sort_unstable();
                Ok(())
            }"""),
    "closure": (DATA, 'CompletionCaptureV1', 'pub fn closure(', """
        pub fn closure(
                &self,
                lookup: &impl DefinitionLookup,
            ) -> Result<BTreeSet<DefinitionId>, ObligationError> {
                let mut closure = BTreeSet::new();
                self.walk_dependencies(
                    lookup,
                    &mut Vec::<DefinitionId>::new(),
                    |pending, id| {
                        if closure.insert(id) {
                            pending.push(id);
                        }
                        Ok::<(), ObligationError>(())
                    },
                    Vec::pop,
                )?;
                Ok(closure)
            }"""),
}


def sources():
    for path, decl in (("crates/iroha_core/src/runtime.rs", "pub(crate) mod obligations;"),
                       (CORE, "pub(crate) mod registry;"),
                       ("crates/iroha_core/src/runtime.rs", "pub(crate) mod native_amx_capture;"),
                       (NATIVE, "mod funding;"),
                       ("crates/iroha_data_model/src/runtime/mod.rs", "pub mod obligation;")):
        _declaration(_source_code((ROOT / path).read_text()), decl, None, path)
    items = {}
    for name, (path, owner, decl, _) in RULES.items():
        source = (ROOT / path).read_text()
        code = re.sub(r"#\s*\[\s*must_use\s*\]", lambda m: " " * len(m[0]), _source_code(source))
        items[name] = read_body(source, code, decl, owner, path)
    return items


def generate(items=None):
    actual = sources() if items is None else items
    fields = capture({k: (rule[3], actual[k]) for k, rule in RULES.items()})
    anchors = "\n".join(f"-- Rust: {path}::{decl}" for path, _, decl, _ in RULES.values())
    time = {"<": "<", "<=": "≤", ">=": "≥", ">": ">"}[fields["time"]]
    quantifier = {"any": "any", "all": "all"}[fields["quantifier"]]
    missing = {"is_err": "!", "is_ok": ""}
    selection = {"predecessor": "prev", "successor": "ctx"}
    compare = {"!=": "!=", "==": "=="}
    return f'''import ParliamentUpgrade.UpgradeObligations

/-! Generated from the Rust registration census, capture checks and upgrade dispatch. The
catalog supplies structural validation, descriptor classes, the instruction membership of
the captured default handler, and a bounded traversal of the finite dependency graph. -/
{anchors}

namespace ParliamentUpgrade.ObligationRust
open Iroha.Isi.Runtime.Obligation
open Upgrade.Registered (Catalog)

def live (r : Record) (now : Nat) : Bool :=
  decide (now {time} r.expiresMs) && r.effects.{quantifier} (fun effect => !effect.performed)

/-- Increment the first matching Vec entry or append the newly encountered capture. -/
def add (c : Capture) : List (Capture × Nat) → List (Capture × Nat)
  | [] => [(c, 1)]
  | (k, n) :: rest => if k == c then (k, n + 1) :: rest else (k, n) :: add c rest

def census (now : Nat) (records : List Record) (initial : List (Capture × Nat) := []) :
    List (Capture × Nat) :=
  records.foldl (fun captures r => if live r now then add r.capture captures else captures) initial

def absent (g : Catalog) (c : Capture) (next : Selection) (id : Nat) : Bool :=
  match g.definitions id with
  | none => true
  | some desc =>
    match g.kindOf id with
    | .profile => false
    | .storage => {missing[fields["storage_missing"]]}next.storage.contains id
    | .active => {missing[fields["active_missing"]]}next.active.contains id ||
      match desc.kind with
      | .interface _ => (Upgrade.Registered.bindingFor g c id).isNone
      | _ => false

/-- Rust enqueues each newly discovered identity once and iterates the resulting set in
identity order. The registry uses OrdinaryStorage, which supplies empty arrays for the counted
selection. The native storage branch below also preserves local failure. -/
def contextFor (g : Catalog) (c : Capture) (next : Selection) : Option Selection := do
  if !g.validCapture c || (c.kernel, c.commitment, c.services) !=
      (next.kernel, next.commitment, next.services) then none else
    let ids ← closure g.env g.definitions c
    if ids.mergeSort.any (absent g c next) then none else
      let selection := Upgrade.Registered.context g c next ids
      if g.closed selection then some selection else none

/-- The original pool refusal carries its own release observation. The physical allocator
reports only the requested layout size. The Rust source checks both conversions. -/
inductive NativeAllocationFailure (Owner : Type) where
  | admission (original : Owner)
  | allocator (requestedBytes : Nat)

/-- The observation comes from calls reached during this attempt, including dependency
scratch, growth with the previous backing still live, and selection bookkeeping. Local
refusal precedes any protocol verdict. The projection assumes successful allocations have
the requested capacities and does not model the allocator itself. -/
def nativeContextFor {{Owner : Type}} (g : Catalog) (c : Capture) (next : Selection)
    (observed : Option (NativeAllocationFailure Owner)) :
    Except (NativeAllocationFailure Owner) (Option Selection) :=
  match observed with
  | some original => .error original
  | none => .ok (contextFor g c next)

theorem nativeContextFor_refused {{Owner : Type}} (g : Catalog) (c : Capture) (next : Selection)
    (original : NativeAllocationFailure Owner) :
    nativeContextFor g c next (some original) = .error original := rfl

/-- `broken_by` projected to whether there is a reason to reject. Lookup and capture
errors in either iteration also count as gaps in the registry. -/
def breaks (g : Catalog) (c : Capture) (prev ctx : Selection) (d : Nat) : Bool :=
  (Upgrade.Registered.executes {selection[fields["before"]]} d &&
    !Upgrade.Registered.executes {selection[fields["after"]]} d) ||
  match Upgrade.Registered.bindingFor g c d with
  | none => false
  | some captured =>
    match bindingOf ctx captured.wire with
    | none => true
    | some bound => bound.interface {compare[fields["iface_cmp"]]} captured.interface ||
        bound.implementation {compare[fields["impl_cmp"]]} captured.implementation

def gap (g : Catalog) (c : Capture) (prev next : Selection) : Bool :=
  match contextFor g c next with
  | none => true
  | some ctx =>
    match closure g.env g.definitions c with
    | none => true
    | some ids => ids.mergeSort.any (breaks g c prev ctx)

/-- Rust supplies the conclusive orderbook, escrow, AMX, game and later gaps.
A live economic facility also needs the original completion path of its selected wire.
The fast path requires every class to be empty. AMX local failure is the support
refusal in the activation projection and supplies no conclusive AMX gap. -/
def stranded (g : Catalog) (prev next : Selection) (records : List Record) (now : Nat)
    (othersEmpty bookGap nativeGap economicLive economicGap laterGap : Bool) : Bool :=
  let captures := census now records
  if !economicLive && othersEmpty && captures.isEmpty then false else
    bookGap || captures.any (fun item => gap g item.1 prev next) ||
      nativeGap || (economicLive && economicGap) || laterGap

end ParliamentUpgrade.ObligationRust
'''


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--check", action="store_true")
    mode.add_argument("--write", action="store_true")
    args = parser.parse_args()
    result = generate()
    if args.write:
        OUTPUT.write_text(result)
    elif result != OUTPUT.read_text():
        parser.exit(1, "ObligationRustSource.lean differs from the Rust registry translation\n")
    print("Checked registered obligation census and closure controls.")


if __name__ == "__main__":
    main()
