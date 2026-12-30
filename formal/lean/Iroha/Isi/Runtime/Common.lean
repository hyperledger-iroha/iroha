import Iroha.Core.Catalog

/-! Shared shape of the runtime-lifecycle handlers: an ordered list of checks, then one write of
the family tables. The list order is the order in which the Rust handler rejects. Heights, times
and counters are `u64` values read as naturals; every saturating or checked operation is explicit. -/

namespace Iroha.Isi.Runtime
variable {σ : Type}

/-- Ordered checks with the error class of each rejection. -/
abbrev Guards := List (Bool × Err)

/-- Reject with the error of the first check that fails. -/
def enforce : Guards → Prog σ Unit
  | [] => pure ()
  | g :: gs => do require g.1 g.2; enforce gs

/-- Check `guards`, then replace the family tables. -/
def update (guards : World σ → Guards) (after : World σ → σ) : Prog σ Unit := do
  let w ← view
  enforce (guards w)
  setFam (after w)

theorem enforce_ok {gs : Guards} {w w' : World σ} {u : Unit} :
    (enforce gs).run w = .ok (u, w') ↔ (∀ g ∈ gs, g.1 = true) ∧ w' = w := by
  cases u
  induction gs generalizing w w' with
  | nil => simp only [enforce, pure_ok_iff, List.not_mem_nil, false_implies, implies_true, true_and]
  | cons g gs ih =>
    simp only [enforce, bind_ok_iff, require_ok_iff, ih, exists_and_left, exists_eq_left,
      exists_const, and_assoc, List.forall_mem_cons]

theorem enforce_within {c : Effects} (gs : Guards) : (enforce (σ := σ) gs).Within c := by
  induction gs with
  | nil => exact Prog.Within.pure _
  | cons g gs ih => exact Prog.Within.bind (Prog.Within.require _ _) (fun _ => ih)

theorem update_ok {guards : World σ → Guards} {after : World σ → σ} {w w' : World σ} :
    (update guards after).run w = .ok ((), w') ↔
      (∀ g ∈ guards w, g.1 = true) ∧ w' = { w with fam := after w } := by
  isi_ok [update, enforce_ok]

theorem update_within (guards : World σ → Guards) (after : World σ → σ) :
    (update guards after).Within Effects.tables :=
  Prog.Within.bind Prog.Within.view fun _ =>
    Prog.Within.bind (enforce_within _) fun _ => Prog.Within.setFam rfl _

/-- Largest `u64`. -/
def u64Max : Nat := 2 ^ 64 - 1

/-- `u64::saturating_add`. -/
def satAdd (a b : Nat) : Nat := min u64Max (a + b)

/-- Function update. -/
def put {κ ν : Type} [DecidableEq κ] (t : κ → ν) (k : κ) (v : ν) : κ → ν :=
  fun k' => if k' = k then v else t k'

@[simp] theorem put_self {κ ν : Type} [DecidableEq κ] (t : κ → ν) (k : κ) (v : ν) :
    put t k v k = v := by simp [put]

theorem put_ne {κ ν : Type} [DecidableEq κ] {t : κ → ν} {k k' : κ} {v : ν} (h : k' ≠ k) :
    put t k v k' = t k' := by simp [put, h]

/-- States reached by any number of steps. -/
inductive Reach {α : Type} (step : α → α → Prop) (start : α) : α → Prop
  | refl : Reach step start start
  | next {a b} : Reach step start a → step a b → Reach step start b

theorem Reach.invariant {α : Type} {step : α → α → Prop} {P : α → Prop}
    (keep : ∀ {a b}, P a → step a b → P b) {start a : α} (h : Reach step start a)
    (p : P start) : P a := by
  induction h with
  | refl => exact p
  | next _ s ih => exact keep ih s

end Iroha.Isi.Runtime
