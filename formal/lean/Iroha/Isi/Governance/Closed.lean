import Iroha.Isi.Governance.Common

/-! Handlers that can only refuse: ordered checks in front of a closed gate. -/

namespace Iroha.Isi.Governance
variable {σ : Type}

/-- The error of the first failing check. -/
def verdict : List (Bool × Err) → Option Err
  | [] => none
  | g :: gs => if g.1 then verdict gs else some g.2

theorem checkAll_run (gs : List (Bool × Err)) (w : World σ) :
    (checkAll gs).run w = match verdict gs with
      | none => .ok ((), w)
      | some e => .error e := by
  induction gs with
  | nil => rfl
  | cons g gs ih =>
    obtain ⟨b, e⟩ := g
    cases b
    · simp [checkAll, verdict]
    · simp [checkAll, verdict, ih]

def closedAfter (checks : World σ → List (Bool × Err)) : Prog σ Unit := do
  let w ← view
  checkAll (checks w)
  fail .closed

/-- The refusal is the first failing check, or the closed gate when every check passes. -/
theorem closedAfter_refuses (checks : World σ → List (Bool × Err)) (w : World σ) :
    (closedAfter checks).run w = .error ((verdict (checks w)).getD .closed) := by
  simp only [closedAfter, run_bind, run_view, checkAll_run]
  cases verdict (checks w) <;> simp

theorem closedAfter_within (checks : World σ → List (Bool × Err)) :
    (closedAfter checks).Within Effects.none := by
  unfold closedAfter; effects [checkAll_within]

end Iroha.Isi.Governance
