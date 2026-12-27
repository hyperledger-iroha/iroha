import Sumeragi.Committee

/-! Fixed production-sized committee shared by the concrete safety and liveness traces. -/
namespace Sumeragi.FourValidatorExample

def committee : Committee where
  members := [0, 1, 2, 3]
  unique := by decide
  nonempty := by decide
  faulty := (· == 3)
  faultBound := by decide

def quorum : Quorum committee where
  bitmap := (· < 3)
  exactSize := by decide

theorem participating {p : Nat} : p ∈ quorum ↔ p < 3 := by
  constructor
  · intro hp
    exact of_decide_eq_true hp.2
  · intro hp
    exact ⟨by simp [committee]; omega, decide_eq_true hp⟩

end Sumeragi.FourValidatorExample
