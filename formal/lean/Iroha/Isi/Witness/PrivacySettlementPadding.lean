import Iroha.Isi.Witness.PrivacySettlement
import Iroha.Isi.Privacy.SettlementPadding

/-! The committed mask permits only KiB4 at height 9 and only KiB16 at height 10. -/
namespace Iroha.Isi.Witness.PrivacySettlementPadding
open Iroha.Isi.Privacy.Settlement Iroha.Isi.Witness.Privacy Iroha.Isi.Witness.PrivacySettlement

def initial (height : Nat) : World Padding.State :=
  ⟨emptyLedger, govAuthz, ⟨{start with ctx := ⟨height, height - 1⟩},
    true, fun _ => none, fun h => some (if h < 10 then 1 else 2)⟩⟩

def bootstrap := Padding.activate crypto gov governance [10, 20]

theorem activate_succeeds :
    (Padding.activate crypto gov governance [10, 20] 0).succeeds (initial 9) = true := by
  decide +kernel
witness "iroha.private_settlement.activate_padded_pool.v1" := activate_succeeds

example : (bootstrap 0).succeeds (initial 10) = false := by decide +kernel
example : (bootstrap 1).succeeds (initial 9) = false := by decide +kernel

/-- Advance the same pool to the exclusion height, preserving its revision and class. -/
def atBoundary : World Padding.State :=
  match (bootstrap 0).run (initial 9) with
  | .ok (_, w) => {w with fam := {w.fam with base := {w.fam.base with ctx := ctx}}}
  | .error _ => initial 10

example : (bootstrap 0).succeeds atBoundary = true := by decide +kernel
example : (bootstrap 1).succeeds atBoundary = false := by decide +kernel

def replace := Padding.rotate crypto gov 9 rotated

theorem rotate_succeeds :
    (Padding.rotate crypto gov 9 rotated 1).succeeds atBoundary = true := by decide +kernel
witness "iroha.private_settlement.rotate_padded_pool_policy.v1" := rotate_succeeds

example : (replace 0).succeeds atBoundary = false := by decide +kernel
example : (Padding.rotate crypto gov 11 rotated 1).succeeds atBoundary = false := by decide +kernel

def afterRotation : World Padding.State :=
  match (replace 1).run atBoundary with
  | .ok (_, w) => w
  | .error _ => atBoundary

example : (replace 1).succeeds afterRotation = true := by decide +kernel
example : (replace 0).succeeds afterRotation = false := by decide +kernel
example : (Padding.rotate crypto gov 11 rotated 1).succeeds afterRotation = false := by decide +kernel
example : afterRotation.fam.rows (key, 1) = some ⟨revision, 0⟩ := by decide +kernel
example : afterRotation.fam.rows (key, 2) = some ⟨rotated.current, 1⟩ := by decide +kernel

/-- A rotation cannot be a retry of the activation, even in the activation block. -/
example : (match (bootstrap 0).run (initial 5) with
  | .ok (_, w) => (Padding.rotate crypto gov 11 governance 0).succeeds w
  | .error _ => true) = false := by decide +kernel

/-- A failed parameter read authorizes no new install. An exact replay does not read the mask. -/
def unresolved (w : World Padding.State) : World Padding.State :=
  {w with fam := {w.fam with maskAt := fun _ => none}}

example : (bootstrap 0).succeeds (unresolved (initial 9)) = false := by decide +kernel
example : (bootstrap 0).succeeds (unresolved atBoundary) = true := by decide +kernel
example : (replace 1).succeeds (unresolved atBoundary) = false := by decide +kernel
example : (replace 1).succeeds (unresolved afterRotation) = true := by decide +kernel

/-- Selection is checked independently of the admissible mask and exact policy fields. -/
def unselected (w : World Padding.State) : World Padding.State :=
  {w with fam := {w.fam with selected := false}}

example : (bootstrap 0).succeeds (unselected (initial 9)) = false := by decide +kernel
example : (replace 1).succeeds (unselected atBoundary) = false := by decide +kernel

end Iroha.Isi.Witness.PrivacySettlementPadding
