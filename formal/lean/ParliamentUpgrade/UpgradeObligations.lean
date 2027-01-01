import ParliamentUpgrade.Upgrade
import Iroha.Isi.Runtime.ObligationTypes

/-! Registered runtime obligations at the upgrade boundary. An old obligation may finish beside
new bindings on the root. The successor must retain the original profiles, storage, definitions
and scoped bindings that its capture requires. The model reuses the existing capture and typed
dependency walk. Its inputs include the finite published descriptor graph, sufficient walk fuel,
the descriptor classifications missing from the instruction model, and the structural validators. -/

-- Rust: crates/iroha_core/src/runtime/obligations/registry.rs::pub(super) fn live_captures(
-- Rust: crates/iroha_core/src/runtime/obligations/registry.rs::pub(super) fn closure_gap(
-- Rust: crates/iroha_data_model/src/runtime/obligation.rs::pub fn execution_selection(
-- Rust: crates/iroha_data_model/src/runtime/obligation.rs::pub fn execution_selection_with<
-- Rust: crates/iroha_data_model/src/runtime/obligation.rs::pub fn broken_by(
-- Rust: crates/iroha_data_model/src/runtime/obligation.rs::pub fn broken_by_with<
-- Rust: crates/iroha_data_model/src/runtime/obligation.rs::pub fn implementation_for(
-- Rust: crates/iroha_data_model/src/runtime/obligation.rs::pub fn closure(
-- Rust: crates/iroha_data_model/src/runtime/obligation.rs::fn walk_dependencies<
-- Rust: crates/iroha_data_model/src/runtime/obligation.rs::fn executes(

namespace ParliamentUpgrade.Upgrade.Registered
open Iroha.Isi.Runtime.Obligation

inductive KindOfDefinition | profile | storage | active deriving DecidableEq

structure Catalog where
  env : Env
  definitions : Nat → Option Def
  /-- Kernel, commitment and services profiles have a separate retention rule. -/
  kindOf : Nat → KindOfDefinition
  /-- Is this interface in this implementation's sorted `EntrypointV1::Instructions` list? -/
  answers : Nat → Nat → Bool
  /-- Capture's canonical encoding and bounds. -/
  validCapture : Capture → Bool
  /-- The assembled selection's `RootSelectionV1::check_closure`. -/
  closed : Selection → Bool

/-- `CompletionCaptureV1::implementation_for` checks terminal and nested bindings before the
captured default. It never takes a replacement from the current root's wire table. -/
def implementationFor (g : Catalog) (c : Capture) (wire id : Nat) : Option Nat :=
  match (c.terminal.find? (fun b => b.wire == wire)).orElse
      (fun _ => c.nested.find? (fun b => b.wire == wire)) with
  | some b => if b.interface = id then some b.implementation else none
  | none => c.default_.filter (fun impl => g.answers impl id)

def profiles (s : Selection) (c : Capture) : Bool :=
  s.kernel == c.kernel && s.commitment == c.commitment && s.services == c.services

def executes (s : Selection) (d : Nat) : Bool :=
  (d == s.kernel || d == s.commitment || d == s.services || s.active.contains d ||
    s.storage.contains d) && !disabled s d

/-- Captured bindings needed by each reached interface, built from the original descriptors. -/
def bindingFor (g : Catalog) (c : Capture) (id : Nat) : Option Binding := do
  let d ← g.definitions id
  let .interface wire := d.kind | none
  let impl ← implementationFor g c wire id
  return ⟨wire, id, impl⟩

def present (g : Catalog) (c : Capture) (next : Selection) (id : Nat) : Bool :=
  match g.definitions id with
  | none => false
  | some d =>
    match g.kindOf id with
    | .profile => true
    | .storage => next.storage.contains id
    | .active => next.active.contains id && match d.kind with
        | .interface _ => (bindingFor g c id).isSome
        | _ => true

/-- Construct the ephemeral execution context. Restrictions come from the proposed successor.
Storage, active definitions and bindings come only from the captured graph. The dependency walk
returns its visited set as a list; sort by ID for the canonical selection's vectors. -/
def context (g : Catalog) (c : Capture) (next : Selection) (ids : List Nat) : Selection :=
  let ordered := ids.mergeSort
  { kernel := c.kernel, commitment := c.commitment, services := c.services,
    storage := ordered.filter (fun d => g.kindOf d == .storage),
    active := ordered.filter (fun d => g.kindOf d == .active),
    bindings := (ordered.filterMap (bindingFor g c)).mergeSort (fun a b => a.wire ≤ b.wire),
    restrictions := next.restrictions.filter (fun e => ids.contains e.1) }

/-- `broken_by` preserves earlier execution where it existed and every reached captured binding. -/
def keeps (g : Catalog) (c : Capture) (prev ctx : Selection) (id : Nat) : Bool :=
  (!executes prev id || executes ctx id) &&
    (bindingFor g c id).all (fun b => bindingOf ctx b.wire == some b)

def resolve (g : Catalog) (c : Capture) (prev next : Selection) : Option (List Nat × Selection) :=
  if g.validCapture c && profiles next c then
    match closure g.env g.definitions c with
    | none => none
    | some ids =>
      let ctx := context g c next ids
      if ids.all (present g c next) && g.closed ctx && ids.all (keeps g c prev ctx) then
        some (ids, ctx)
      else none
  else none

/-- The registry checks each distinct live capture. Checking duplicates gives the same Boolean;
counts are diagnostics and have no effect on the rejection. -/
def withRegistered (g : Catalog) (prev next : Selection) (records : List Record) (now : Nat)
    (base : Checks) : Checks :=
  { base with stranded := base.stranded || records.any (fun r => live r now &&
      (resolve g r.capture prev next).isNone) }

structure Preserved (g : Catalog) (c : Capture) (prev next : Selection) : Prop where
  kernel : next.kernel = c.kernel
  commitment : next.commitment = c.commitment
  services : next.services = c.services
  /-- Old scoped execution can still read its installed storage, execute its earlier live
  definitions, and call the same captured implementation for each reached interface. -/
  contextExists : ∃ ids ctx, closure g.env g.definitions c = some ids ∧
    ctx = context g c next ids ∧ g.closed ctx = true ∧ ∀ d ∈ ids,
      (g.kindOf d = .storage → d ∈ next.storage) ∧
      (g.kindOf d = .active → d ∈ next.active) ∧
      (executes prev d = true → executes ctx d = true) ∧
      (∀ bound, bindingFor g c d = some bound → bindingOf ctx bound.wire = some bound)

theorem resolve_preserves {g c prev next result}
    (h : resolve g c prev next = some result) : Preserved g c prev next := by
  unfold resolve at h
  split at h
  · rename_i ok
    simp only [Bool.and_eq_true, profiles, beq_iff_eq] at ok
    cases cl : closure g.env g.definitions c with
    | none => simp [cl] at h
    | some ids =>
      simp only [cl] at h
      split at h
      · rename_i sound
        simp only [Bool.and_eq_true, List.all_eq_true] at sound
        refine ⟨ok.2.1.1, ok.2.1.2, ok.2.2, ids, _, cl, rfl, sound.1.2, ?_⟩
        intro d hd
        have hp := sound.1.1 d hd
        have hk := sound.2 d hd
        simp only [keeps, Bool.and_eq_true, Bool.or_eq_true, Bool.not_eq_true',
          Option.all_eq_true, beq_iff_eq] at hk
        refine ⟨?_, ?_, ?_, hk.2⟩
        · intro hs
          cases desc : g.definitions d with
          | none => simp [present, desc] at hp
          | some f => simpa [present, desc, hs] using hp
        · intro ha
          cases desc : g.definitions d with
          | none => simp [present, desc] at hp
          | some f =>
            simp only [present, desc, ha, Bool.and_eq_true, List.contains_iff_mem] at hp
            exact hp.1
        · intro he; rcases hk.1 with bad | valid
          · rw [he] at bad; cases bad
          · exact valid
      · cases h
  · cases h

/-- A successful activation preserves the original closure of every registered obligation
which is live at the committed block time. The other native classes remain part of `base.stranded`. -/
theorem activation_preserves_registered {b id r s base t g prev next records}
    (h : settleOne b id r s (withRegistered g prev next records b.nowMs base) = some (.activated, t))
    {ob : Record} (member : ob ∈ records) (isLive : live ob b.nowMs = true) :
    Preserved g ob.capture prev next := by
  have safe := (activated_iff.mp h).1.obligations
  simp only [withRegistered, Bool.or_eq_false_iff, List.any_eq_false] at safe
  have present := safe.2 ob member
  cases val : resolve g ob.capture prev next with
  | none => simp [isLive, val] at present
  | some result => exact resolve_preserves val

end ParliamentUpgrade.Upgrade.Registered
