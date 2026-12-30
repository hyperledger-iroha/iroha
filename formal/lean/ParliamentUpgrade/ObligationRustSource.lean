import ParliamentUpgrade.UpgradeObligations

/-! Generated from the Rust registration census, capture checks and upgrade dispatch. The
catalog supplies structural validation, descriptor classes, the instruction membership of
the captured default handler, and a bounded traversal of the finite dependency graph. -/
-- Rust: crates/iroha_data_model/src/runtime/obligation.rs::pub fn is_live(
-- Rust: crates/iroha_core/src/runtime/obligations/registry.rs::pub(super) fn live_captures(
-- Rust: crates/iroha_core/src/runtime/obligations/registry.rs::pub(super) fn closure_gap(
-- Rust: crates/iroha_core/src/runtime/obligations.rs::pub(crate) fn with_registered(
-- Rust: crates/iroha_core/src/runtime/obligations.rs::pub(crate) fn is_empty(&self)
-- Rust: crates/iroha_core/src/runtime/obligations.rs::pub fn stranded(
-- Rust: crates/iroha_data_model/src/runtime/obligation.rs::pub fn execution_selection(
-- Rust: crates/iroha_data_model/src/runtime/obligation.rs::pub fn broken_by(
-- Rust: crates/iroha_data_model/src/runtime/obligation.rs::pub fn implementation_for(
-- Rust: crates/iroha_data_model/src/runtime/obligation.rs::fn binding<'a>(
-- Rust: crates/iroha_data_model/src/runtime/obligation.rs::fn executes(
-- Rust: crates/iroha_data_model/src/runtime/obligation.rs::pub fn closure(

namespace ParliamentUpgrade.ObligationRust
open Iroha.Isi.Runtime.Obligation
open Upgrade.Registered (Catalog)

def live (r : Record) (now : Nat) : Bool :=
  decide (now < r.expiresMs) && r.effects.any (fun effect => !effect.performed)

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
    | .storage => !next.storage.contains id
    | .active => !next.active.contains id ||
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
  (Upgrade.Registered.executes prev d &&
    !Upgrade.Registered.executes ctx d) ||
  match Upgrade.Registered.bindingFor g c d with
  | none => false
  | some captured =>
    match bindingOf ctx captured.wire with
    | none => true
    | some bound => bound.interface != captured.interface ||
        bound.implementation != captured.implementation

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
