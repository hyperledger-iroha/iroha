import ParliamentUpgrade.ActivationRust
import ParliamentUpgrade.ObligationRustSource

/-! The activation branch's `stranded` callback for kernel-registered obligations. Rust
iterates the World records at committed time, aggregates equal captures, constructs a
scoped execution context for each, and rejects any broken original execution or binding.
The model's descriptor lookup and sufficiently fueled dependency walk denote the actual
published descriptors and the Rust closure's members. Canonical vectors supply the binary
search, and native closure validation supplies the catalog's structural checks. -/

-- Rust: crates/iroha_core/src/runtime/obligations.rs::pub fn stranded(
-- Rust: crates/iroha_core/src/runtime/obligations/registry.rs::pub(super) fn live_captures(
-- Rust: crates/iroha_core/src/runtime/obligations/registry.rs::pub(super) fn closure_gap(
-- Rust: crates/iroha_data_model/src/runtime/obligation.rs::pub fn execution_selection(
-- Rust: crates/iroha_data_model/src/runtime/obligation.rs::pub fn execution_selection_with<
-- Rust: crates/iroha_data_model/src/runtime/obligation.rs::pub fn broken_by(

namespace ParliamentUpgrade.ObligationRust
open Iroha.Isi.Runtime.Obligation
open Upgrade.Registered (Catalog Preserved)

theorem live_refines : live = Iroha.Isi.Runtime.Obligation.live := rfl

private theorem member_add {c k} (xs : List (Capture × Nat)) :
    k ∈ (add c xs).map Prod.fst ↔ k = c ∨ k ∈ xs.map Prod.fst := by
  induction xs with
  | nil => simp [add]
  | cons x xs ih =>
    rcases x with ⟨key, n⟩
    by_cases h : key = c <;> simp [add, h, ih, or_left_comm]

/-- Rust's diagnostic counts and grouping preserve exactly the set of live captures. -/
theorem census_exact (records : List Record) (now : Nat) (c : Capture) (acc : List (Capture × Nat)) :
    c ∈ (census now records acc).map Prod.fst ↔
      c ∈ acc.map Prod.fst ∨ ∃ r ∈ records, live r now = true ∧ r.capture = c := by
  induction records generalizing acc with
  | nil => simp [census]
  | cons r rs ih =>
    change c ∈ (census now rs (if live r now then add r.capture acc else acc)).map Prod.fst ↔ _
    rw [ih]
    cases h : live r now <;> simp [h, member_add] <;> grind

private theorem absent_refines (g : Catalog) (c next id) :
    absent g c next id = !Upgrade.Registered.present g c next id := by
  cases lookup : g.definitions id with
  | none => simp [absent, Upgrade.Registered.present, lookup]
  | some desc =>
    cases cls : g.kindOf id <;> cases k : desc.kind <;>
      simp [absent, Upgrade.Registered.present, lookup, cls, k, Bool.not_and]

private theorem breaks_refines (g : Catalog) (c prev ctx d) :
    breaks g c prev ctx d = !Upgrade.Registered.keeps g c prev ctx d := by
  cases captured : Upgrade.Registered.bindingFor g c d with
  | none => simp [breaks, Upgrade.Registered.keeps, captured]
  | some b =>
    cases found : bindingOf ctx b.wire with
    | none => simp [breaks, Upgrade.Registered.keeps, captured, found]
    | some actual =>
      have wire : actual.wire = b.wire := by simpa using List.find?_some found
      have same : actual = b ↔ actual.interface = b.interface ∧ actual.implementation = b.implementation := by
        cases actual; cases b; simp_all
      have beq : (actual == b) = ((actual.interface == b.interface) && (actual.implementation == b.implementation)) :=
        Bool.eq_iff_iff.mpr (by simpa using same)
      simp [breaks, Upgrade.Registered.keeps, captured, found, bne, beq]

private theorem any_bad (ids : List Nat) (p : Nat → Bool) :
    ids.mergeSort.any (fun id => !p id) = !ids.all p := by
  apply Bool.eq_iff_iff.mpr
  simp [List.any_eq_true]

/-- A native rejection in either context construction or break detection is a model gap. -/
theorem gap_refines (g : Catalog) (c : Capture) (prev next : Selection) :
    gap g c prev next = (Upgrade.Registered.resolve g c prev next).isNone := by
  have profiles : ((c.kernel, c.commitment, c.services) != (next.kernel, next.commitment, next.services)) =
      !Upgrade.Registered.profiles next c := by
    apply Bool.eq_iff_iff.mpr
    simp [Upgrade.Registered.profiles, bne, Prod.ext_iff]
    grind
  have absent' := funext (absent_refines g c next)
  have breaks' (ctx) := funext (breaks_refines g c prev ctx)
  simp only [gap, contextFor, Upgrade.Registered.resolve, profiles, absent', breaks']
  cases valid : g.validCapture c <;> cases fits : Upgrade.Registered.profiles next c <;>
    simp [-List.any_eq_true, -List.all_eq_true, -List.all_eq_false] <;> cases cl : closure g.env g.definitions c <;>
    simp [-List.any_eq_true, -List.all_eq_true, -List.all_eq_false, any_bad]
  rename_i ids

  cases present : ids.all (Upgrade.Registered.present g c next) <;>
    cases closed : g.closed (Upgrade.Registered.context g c next ids) <;>
    cases kept : ids.all (Upgrade.Registered.keeps g c prev (Upgrade.Registered.context g c next ids)) <;>
    simp [kept, -List.all_eq_true, -List.any_eq_true, -List.all_eq_false]

/-- The concrete callback records only whether a lapse reason exists in this projection. -/
def observe (g : Catalog) (prev next : Selection) (records : List Record) (now : Nat)
    (othersEmpty bookGap nativeGap economicLive economicGap laterGap : Bool) (x : ActivationRust.Observations) : ActivationRust.Observations :=
  {x with stranded := if stranded g prev next records now othersEmpty bookGap nativeGap economicLive economicGap laterGap then some 0 else none}

/-- A locally successful Rust activation preserves every live registered capture, including
a capture shared by several records. The earlier and later native classes may reject freely. -/
private theorem activation_preserves_at {g prev next records othersEmpty bookGap nativeGap economicLive economicGap laterGap x b id r s row}
    (run : ActivationRust.runRow b id r s
      (observe g prev next records b.nowMs othersEmpty bookGap nativeGap economicLive economicGap laterGap x) = some row)
    (activated : row.outcome = .activated) {ob : Record} (member : ob ∈ records)
    (alive : live ob b.nowMs = true) : Preserved g ob.capture prev next := by
  have settled := ActivationRust.completed_row run
  rw [activated] at settled
  have safe := (Upgrade.activated_iff.mp settled).1.obligations
  have passed : stranded g prev next records b.nowMs othersEmpty bookGap nativeGap economicLive economicGap laterGap = false := by
    cases h : stranded g prev next records b.nowMs othersEmpty bookGap nativeGap economicLive economicGap laterGap <;>
      simp_all [ActivationRust.checks, observe]
  have hc := (census_exact records b.nowMs ob.capture []).mpr (Or.inr ⟨ob, member, alive, rfl⟩)
  obtain ⟨⟨k, n⟩, hm, rfl⟩ := List.mem_map.mp hc
  have nonempty := List.isEmpty_eq_false_iff_exists_mem.mpr ⟨_, hm⟩
  simp only [stranded, nonempty, Bool.and_false, Bool.false_eq_true, if_false, Bool.or_eq_false_iff,
    List.any_eq_false] at passed
  have good := passed.1.1.1.2 _ hm
  rw [gap_refines] at good
  cases res : Upgrade.Registered.resolve g ob.capture prev next with
  | none => simp [res] at good
  | some result => exact Upgrade.Registered.resolve_preserves res

/-- The previous and proposed selections are resolved from the IDs of this exact
store and change set. A successful row installs that same successor. -/
theorem activation_preserves_live (selection : Nat → Selection)
    {g records othersEmpty bookGap nativeGap economicLive economicGap laterGap x b id r s row}
    (run : ActivationRust.runRow b id r s (observe g (selection s.selection)
      (selection r.changeSet.successor) records b.nowMs othersEmpty bookGap nativeGap economicLive economicGap laterGap x) = some row)
    (activated : row.outcome = .activated) {ob : Record} (member : ob ∈ records)
    (alive : live ob b.nowMs = true) :
    Preserved g ob.capture (selection s.selection) (selection row.store.selection) := by
  have settled := ActivationRust.completed_row run
  rw [activated] at settled
  have same := congrArg Upgrade.Store.selection (Upgrade.activated_iff.mp settled).2
  rw [same]
  exact activation_preserves_at run activated member alive

/-- The observed servicing closure is for the exact producer finance instruction.
A successor that strands it cannot activate, even with no registered captures. -/
theorem activation_keeps_economic_completion
    {g prev next records othersEmpty bookGap nativeGap economicGap laterGap x b id r s row}
    (run : ActivationRust.runRow b id r s
      (observe g prev next records b.nowMs othersEmpty bookGap nativeGap true economicGap laterGap x) =
        some row)
    (activated : row.outcome = .activated) : economicGap = false := by
  have settled := ActivationRust.completed_row run
  rw [activated] at settled
  have safe := (Upgrade.activated_iff.mp settled).1.obligations
  cases economicGap <;> simp_all [ActivationRust.checks, observe, stranded]

end ParliamentUpgrade.ObligationRust
