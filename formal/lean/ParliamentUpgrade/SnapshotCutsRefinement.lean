import ParliamentUpgrade.SnapshotCutsSource

/-! Successful snapshot validation transports per-cut invariants to both World views,
including height zero. Refusals retain the original authority or storage reason. -/
-- Rust: crates/iroha_core/src/state/deserialize_world.rs::pub(crate) fn validate_parliament_anonymous_tables(

namespace ParliamentUpgrade.SnapshotCuts

variable {view : W → C} {rollback : W → B → Except E C}
    {check : C → Chain → Network → Nat → Except (CutFault D L) Unit}
    {unavailable : D} {world : W} {chain : Chain} {network : Network} {height : Nat} {budget : B}

theorem validate_ok_iff :
    validate view rollback check unavailable world chain network height budget = .ok () ↔
    check (view world) chain network height = .ok () ∧
    ∃ prior, rollback world budget = .ok prior ∧ check prior chain network (height - 1) = .ok () := by
  cases hc : check (view world) chain network height with
  | error err => simp [validate, hc]
  | ok u =>
    cases u
    cases hr : rollback world budget with
    | error err => simp [validate, hc, hr]
    | ok p => cases hp : check p chain network (height - 1) <;> simp [validate, hc, hr, hp]

theorem successful_cuts
    (h : validate view rollback check unavailable world chain network height budget = .ok ()) :
    check (view world) chain network height = .ok () ∧
    ∃ prior, rollback world budget = .ok prior ∧ check prior chain network (height - 1) = .ok () :=
  validate_ok_iff.mp h

theorem current_refusal (h : check (view world) chain network height = .error err) :
    validate view rollback check unavailable world chain network height budget =
    .error (refused unavailable "current" err) := by simp [validate, h]

theorem storage_refusal (hc : check (view world) chain network height = .ok ())
    (hr : rollback world budget = .error err) :
    validate view rollback check unavailable world chain network height budget =
    .error (.worldStorage err) := by simp [validate, hc, hr]

theorem predecessor_refusal (hc : check (view world) chain network height = .ok ())
    (hr : rollback world budget = .ok prior)
    (hp : check prior chain network (height - 1) = .error err) :
    validate view rollback check unavailable world chain network height budget =
    .error (refused unavailable "predecessor" err) := by simp [validate, hc, hr, hp]

/-- Success-only adapter for invariants stated on the Boolean projection of a cut. -/
def checkBool (accepts : C → Chain → Network → Nat → Bool) (cut : C) (chain : Chain)
    (network : Network) (height : Nat) : Except (CutFault Unit Unit) Unit :=
  if accepts cut chain network height then .ok () else .error (.invalid "")

@[simp] theorem checkBool_ok (accepts : C → Chain → Network → Nat → Bool) (cut : C)
    (chain : Chain) (network : Network) (height : Nat) :
    checkBool accepts cut chain network height = .ok () ↔ accepts cut chain network height = true := by
  cases h : accepts cut chain network height <;> simp [checkBool, h]

end ParliamentUpgrade.SnapshotCuts
