import ParliamentUpgrade.Upgrade
import Iroha.Isi.Runtime.ObligationTypes

/-! The live anonymous Parliament obligation at an upgrade boundary. The supported release
checks the committed due index, its predecessor and the exact candidate selection. -/

-- Rust: crates/iroha_core/src/runtime/catalog/parliament_runtime_enactment.rs::pub(crate) fn check_transition(
-- Rust: crates/iroha_core/src/governance/economic_authority.rs::pub(crate) fn selected(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance.rs::pub fn installed(
-- Rust: crates/iroha_core/src/runtime/catalog/parliament_runtime_enactment.rs::pub(crate) fn require_production_support(
-- Rust: crates/iroha_core/src/runtime/catalog/parliament_runtime_enactment.rs::pub(crate) fn selected_in(
-- Rust: crates/iroha_core/src/runtime/catalog.rs::pub fn service_enabled(
-- Rust: crates/iroha_core/src/runtime/catalog.rs::pub fn native_module(
-- Rust: crates/iroha_core/src/runtime.rs::pub(crate) fn parliament_anonymous_installed(
-- Rust: crates/iroha_core/src/state/parliament_anonymous_tables.rs::pub(crate) const MEMBERS:
-- Rust: crates/iroha_core/src/state/parliament_anonymous_tables.rs::pub(crate) fn store_attempt(
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/purpose.rs::pub const fn is_production(
-- Rust: crates/iroha_data_model/src/runtime/definition.rs::pub enum RestrictionV1 {
-- Rust: crates/iroha_core/src/runtime/change_set.rs::pub fn activate_due(

namespace ParliamentUpgrade.ParliamentSupport

open Iroha.Isi.Runtime.Obligation (Selection Level)
open Iroha.Isi.Runtime.ChangeSets (Record)
open Upgrade (Block Store Checks Outcome)

inductive Member | attempts | registrations | boards | due | receipts deriving DecidableEq
inductive Handler | transition | credential deriving DecidableEq

/-- Reviewed identities in the release, and projections of committed selections and their
compiled descriptors. A missing or mismatched service closure cannot select a result owner. -/
structure Catalog where
  selection : Nat → Selection
  table : Member → Nat
  wire : Handler → Nat
  family : Nat
  closure : Nat
  moduleOf : Nat → Option Nat
  /-- Lookup of the specific G3 result service in a compiled profile, or no matching entry. -/
  serviceClosure : Nat → Option Nat
  understoodStorage : Selection → Bool
  /-- The economic service's own installation and unrestricted wire check. -/
  economicSelected : Selection → Bool

def installed (cat : Catalog) (s : Selection) (m : Member) : Bool := s.storage.contains (cat.table m)

def owner (cat : Catalog) (s : Selection) : Bool :=
  cat.understoodStorage s &&
    [.attempts, .registrations, .boards, .due, .receipts].all (installed cat s) &&
    cat.serviceClosure s.services == some cat.closure

def permitsHandler (s : Selection) (id : Nat) : Bool :=
  s.restrictions.all (fun entry => entry.1 != id || entry.2.level == .deprecated)

def handles (cat : Catalog) (s : Selection) (h : Handler) : Bool :=
  s.bindings.any (fun b => b.wire == cat.wire h && cat.moduleOf b.implementation == some cat.family &&
    permitsHandler s b.interface && permitsHandler s b.implementation)

/-- The activation filter uses the success projection of the Rust result. All errors from
`check_transition` here cause the candidate to lapse. Only the predecessor's *attempts*
table gates the check. The successor's result owner requires all five tables. -/
structure Pending where
  due : List Nat
  /-- Production-purpose and nonterminal flags for this ID. Missing rows have neither flag. -/
  attempt : Nat → Option (Bool × Bool)
  economic : Nat → Bool

def hasPending (w : Pending) : Bool :=
  w.due.any (fun id => w.attempt id == some (true, true))

def hasEconomic (w : Pending) : Bool :=
  w.due.any (fun id => w.attempt id == some (true, true) && w.economic id)

def checkTransition (cat : Catalog) (w : Pending) (prev next : Selection) : Bool :=
  cat.understoodStorage prev &&
    (!(installed cat prev .attempts && hasPending w) ||
      (owner cat next && handles cat next .transition && handles cat next .credential &&
        (!hasEconomic w || cat.economicSelected next)))

/-- Release support is computed over the candidate's published definitions. A missing
definition or an incomplete check interrupts the block before this row can write. -/
inductive Release | missing | supported | localRefusal deriving DecidableEq

def withTransition (cat : Catalog) (w : Pending) (support : Nat → Release) (native : Bool)
    (prev next : Nat) (base : Checks) : Checks :=
  { base with releaseChecks := match support next with
    | .localRefusal => none
    | .missing => none
    | .supported => some (native && checkTransition cat w (cat.selection prev) (cat.selection next)) }

structure LiveHandlers (cat : Catalog) (s : Selection) : Prop where
  storage : ∀ m, cat.table m ∈ s.storage
  selectedClosure : cat.serviceClosure s.services = some cat.closure
  bindings : ∀ h, ∃ b ∈ s.bindings, b.wire = cat.wire h ∧
    cat.moduleOf b.implementation = some cat.family ∧
    ∀ entry ∈ s.restrictions, entry.1 = b.interface ∨ entry.1 = b.implementation →
      entry.2.level = .deprecated

private theorem required_resources {cat w prev next id} (h : checkTransition cat w prev next = true)
    (wasInstalled : installed cat prev .attempts = true) (indexed : id ∈ w.due)
    (live : w.attempt id = some (true, true)) : LiveHandlers cat next := by
  have hp : hasPending w = true := List.any_eq_true.mpr ⟨id, indexed, by simp [live]⟩
  simp [checkTransition, wasInstalled, hp, owner, Bool.and_eq_true] at h
  obtain ⟨_, ⟨⟨⟨⟨_, tables⟩, service⟩, transitions⟩, credentials⟩, _⟩ := h
  refine ⟨?_, service, ?_⟩
  · intro m
    cases m <;> simp_all [installed]
  · intro h
    have handled : handles cat next h = true := by cases h <;> assumption
    obtain ⟨b, hb, tests⟩ := List.any_eq_true.mp handled
    simp only [Bool.and_eq_true, beq_iff_eq] at tests
    rcases tests with ⟨⟨⟨wire, moduleId⟩, iface⟩, impl⟩
    refine ⟨b, hb, wire, moduleId, ?_⟩
    intro entry member which
    rcases which with eq | eq
    · simpa [eq] using List.all_eq_true.mp iface entry member
    · simpa [eq] using List.all_eq_true.mp impl entry member

/-- A supported activated candidate preserves both exact handler wires, native family
ownership, every family table and the result service's reference closure. The abstract
attempt must be in the authenticated due index, as maintained by `store_attempt`. -/
theorem supported_activation_preserves {cat w support native base b id r s t attempt}
    (run : Upgrade.settleOne b id r s
      (withTransition cat w support native s.selection r.changeSet.successor base) = some (.activated, t))
    (supported : support t.selection = .supported)
    (installedEarlier : installed cat (cat.selection s.selection) .attempts = true)
    (indexed : attempt ∈ w.due) (live : w.attempt attempt = some (true, true)) :
    LiveHandlers cat (cat.selection t.selection) := by
  obtain ⟨ok, rfl⟩ := Upgrade.activated_iff.mp run
  have evaluated := ok.checked
  change support r.changeSet.successor = .supported at supported
  simp [withTransition, supported] at evaluated
  exact required_resources evaluated.2 installedEarlier indexed live

/-- Every pending economic motion retains the selected facility handler alongside
the general policy and receipt machinery, regardless of its index position. -/
theorem supported_economic_activation {cat w support native base b id r s t attempt}
    (run : Upgrade.settleOne b id r s
      (withTransition cat w support native s.selection r.changeSet.successor base) = some (.activated, t))
    (supported : support t.selection = .supported)
    (installedEarlier : installed cat (cat.selection s.selection) .attempts = true)
    (indexed : attempt ∈ w.due) (live : w.attempt attempt = some (true, true))
    (economic : w.economic attempt) :
    LiveHandlers cat (cat.selection t.selection) ∧ cat.economicSelected (cat.selection t.selection) := by
  refine ⟨supported_activation_preserves run supported installedEarlier indexed live, ?_⟩
  have hp : hasPending w = true := List.any_eq_true.mpr ⟨attempt, indexed, by simp [live]⟩
  have he : hasEconomic w = true := List.any_eq_true.mpr ⟨attempt, indexed, by simp [live, economic]⟩
  obtain ⟨ok, rfl⟩ := Upgrade.activated_iff.mp run
  have evaluated := ok.checked
  change support r.changeSet.successor = .supported at supported
  simp [withTransition, supported, checkTransition, installedEarlier, hp, he] at evaluated
  exact evaluated.2.2.2

/-- The final support test for a block whose resulting selection is this iteration's
candidate. The same support classification is supplied for the resulting definition store. -/
def complete (cat : Catalog) (w : Pending) (support : Nat → Release) (native : Bool)
    (base : Checks) (b : Block) (id : Nat) (r : Record) (s : Store)
    (remainingChecks : Store → Bool) : Option (Outcome × Store) := do
  let result ← Upgrade.settleOne b id r s
    (withTransition cat w support native s.selection r.changeSet.successor base)
  if support result.2.selection == .supported && remainingChecks result.2 then some result else none

theorem published_activation_preserves {cat w support native base b id r s install t attempt}
    (run : complete cat w support native base b id r s install = some (.activated, t))
    (installedEarlier : installed cat (cat.selection s.selection) .attempts = true)
    (indexed : attempt ∈ w.due) (live : w.attempt attempt = some (true, true)) :
    LiveHandlers cat (cat.selection t.selection) := by
  unfold complete at run
  cases hr : Upgrade.settleOne b id r s
      (withTransition cat w support native s.selection r.changeSet.successor base) with
  | none => simp [hr] at run
  | some pair =>
    rw [hr] at run
    change (if support pair.2.selection == .supported && install pair.2 then some pair else none) = _ at run
    split at run
    · rename_i admissible
      cases run
      exact supported_activation_preserves hr
        (beq_iff_eq.mp (Bool.and_eq_true_iff.mp admissible).1) installedEarlier indexed live
    · cases run

/-- A release missing the resulting selection cannot publish a locally activated outcome.
This holds even when its release-specific per-candidate guard admitted the change. -/
theorem missing_release_cannot_publish {cat w support native base b id r s install t}
    (missing : support t.selection = .missing) :
    complete cat w support native base b id r s install ≠ some (.activated, t) := by
  intro run
  unfold complete at run
  change (Option.bind _ _) = some (Outcome.activated, t) at run
  obtain ⟨pair, _, ok⟩ := Option.bind_eq_some_iff.mp run
  split at ok
  · rename_i admitted
    cases ok
    simp [missing] at admitted
  · cases ok

/-- Heights on restriction entries describe when each tier was imposed. The handler
check tests the tier on both the interface and the implementation at every height. -/
theorem restriction_tiers (s : Selection) (target height : Nat) (tier : Level) :
    permitsHandler { s with restrictions := [(target, ⟨tier, height⟩)] } target = true ↔
    tier = .deprecated := by simp [permitsHandler]

end ParliamentUpgrade.ParliamentSupport
