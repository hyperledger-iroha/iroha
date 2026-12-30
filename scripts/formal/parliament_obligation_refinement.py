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
                self.sorafs_authorities == 0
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
            @other_obligations@
        }"""),
    "context": (DATA, 'CompletionCaptureV1', 'pub fn execution_selection(', """
        pub fn execution_selection(
                &self,
                current: &RootSelectionV1,
                lookup: &impl DefinitionLookup,
            ) -> Result<RootSelectionV1, ObligationError> {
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
                    ));
                }
                let closure = self.closure(lookup)?;
                let mut active = Vec::new();
                let mut installed_storage = Vec::new();
                let mut bindings = Vec::new();
                for id in &closure {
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
                                )));
                            }
                            installed_storage.push(*id);
                        }
                        _ => {
                            if current.active.binary_search(id).$active_missing:ident() {
                                return Err(ObligationError::ExecutionContext(format!(
                                    "captured definition {id} is no longer active"
                                )));
                            }
                            active.push(*id);
                            if let DefinitionDescriptorV1::Interface(interface) = descriptor {
                                let implementation = self
                                    .implementation_for(&interface.wire_id, id, lookup)
                                    .ok_or_else(|| ObligationError::Unbound(interface.wire_id.clone()))?;
                                bindings.push(BindingV1 {
                                    wire_id: interface.wire_id.clone(),
                                    interface: *id,
                                    implementation,
                                });
                            }
                        }
                    }
                }
                bindings.sort_by(|left, right| left.wire_id.cmp(&right.wire_id));
                let selection = RootSelectionV1 {
                    kernel: self.kernel,
                    commitment_profile: self.commitment_profile,
                    services_profile: self.services_profile,
                    installed_storage,
                    active,
                    bindings,
                    restrictions: current
                        .restrictions
                        .iter()
                        .filter(|entry| closure.contains(&entry.definition))
                        .cloned()
                        .collect(),
                    completion_closures: Vec::new(),
                };
                selection
                    .check_closure(lookup)
                    .map_err(|error| ObligationError::ExecutionContext(error.to_string()))?;
                Ok(selection)
            }"""),
    "broken": (DATA, 'CompletionCaptureV1', 'pub fn broken_by(', """
        pub fn broken_by(
                &self,
                predecessor: &RootSelectionV1,
                successor: &RootSelectionV1,
                lookup: &impl DefinitionLookup,
            ) -> Result<Option<String>, ObligationError> {
                for definition in self.closure(lookup)? {
                    if executes($before:ident, &definition) && !executes($after:ident, &definition) {
                        return Ok(Some(format!(
                            "needs {definition}, which is inactive or disabled"
                        )));
                    }
                    let Some(DefinitionDescriptorV1::Interface(interface)) = lookup.definition(&definition)
                    else {
                        continue;
                    };
                    let Some(captured) = self.implementation_for(&interface.wire_id, &definition, lookup)
                    else {
                        continue;
                    };
                    let bound = binding(&successor.bindings, &interface.wire_id);
                    if bound.is_none_or(|bound| {
                        bound.interface $iface_cmp:tt definition || bound.implementation $impl_cmp:tt captured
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
    "closure": (DATA, 'CompletionCaptureV1', 'pub fn closure(', """
        pub fn closure(
                &self,
                lookup: &impl DefinitionLookup,
            ) -> Result<BTreeSet<DefinitionId>, ObligationError> {
                let mut pending: Vec<DefinitionId> =
                    vec![self.kernel, self.commitment_profile, self.services_profile];
                pending.extend(self.host_profiles.iter().copied());
                pending.extend(self.default_implementation);
                for bound in self.terminal.iter().chain(&self.nested) {
                    pending.extend([bound.interface, bound.implementation]);
                }
                let mut closure = BTreeSet::new();
                while let Some(definition) = pending.pop() {
                    if !closure.insert(definition) {
                        continue;
                    }
                    let descriptor = lookup
                        .definition(&definition)
                        .ok_or(ObligationError::Unpublished(definition))?;
                    pending.extend(
                        descriptor
                            .typed_dependencies()
                            .into_iter()
                            .map(|(_, id)| id),
                    );
                }
                Ok(closure)
            }"""),
}


def sources():
    for path, decl in (("crates/iroha_core/src/runtime.rs", "pub(crate) mod obligations;"),
                       (CORE, "pub(crate) mod registry;"),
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

/-- The model's successful finite walk enumerates the Rust closure set. Rust's BTreeSet
iterates in identity order. Use this same order when constructing the ephemeral selection. -/
def contextFor (g : Catalog) (c : Capture) (next : Selection) : Option Selection := do
  if !g.validCapture c || (c.kernel, c.commitment, c.services) !=
      (next.kernel, next.commitment, next.services) then none else
    let ids ← closure g.env g.definitions c
    if ids.mergeSort.any (absent g c next) then none else
      let selection := Upgrade.Registered.context g c next ids
      if g.closed selection then some selection else none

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

/-- Earlier orderbook rejection and later native gap results are supplied at their
Rust call sites. An empty census is necessary for the all-classes-empty fast path. -/
def stranded (g : Catalog) (prev next : Selection) (records : List Record) (now : Nat)
    (othersEmpty bookGap laterGap : Bool) : Bool :=
  let captures := census now records
  if othersEmpty && captures.isEmpty then false else
    bookGap || captures.any (fun item => gap g item.1 prev next) || laterGap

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
