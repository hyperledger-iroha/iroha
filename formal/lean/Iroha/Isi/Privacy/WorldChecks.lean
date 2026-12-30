import Iroha.Core.Catalog

/-! Ordered validation for the world ZK handlers. Each check contributes one Core require.
The success condition quantifies over the concrete ordered list, and firstError gives the exact
Core error class for paths ending in unconditional refusal. -/

namespace Iroha.Isi.Privacy.WorldChecks

abbrev Checks := List (Bool × Err)

def check {σ : Type} : Checks → Prog σ Unit
  | [] => pure ()
  | (test, err) :: rest => do require test err; check rest

def Pass (cs : Checks) := ∀ c ∈ cs, c.1 = true

theorem check_ok {σ : Type} (cs : Checks) {u : Unit} (w w' : World σ) :
    (check cs).run w = .ok (u, w') ↔ Pass cs ∧ w' = w := by
  cases u
  induction cs generalizing w w' with
  | nil => simp [check, Pass]; exact eq_comm
  | cons c cs ih =>
    obtain ⟨test, err⟩ := c
    isi_ok [check, ih]
    simp [Pass, and_assoc]

theorem check_within {σ : Type} (cs : Checks) (c : Effects) : (check (σ := σ) cs).Within c := by
  induction cs with
  | nil => exact Prog.Within.pure _
  | cons x _ ih => cases x; unfold check; effects [ih]

def firstError : Checks → Err → Err
  | [], otherwise => otherwise
  | (test, err) :: rest, otherwise => if test then firstError rest otherwise else err

theorem closed {σ : Type} (cs : Checks) (e : Err) (w : World σ) :
    (do check cs; fail e : Prog σ Unit).run w = .error (firstError cs e) := by
  induction cs with
  | nil => rfl
  | cons x cs ih =>
    obtain ⟨test, err⟩ := x
    cases test <;> simp_all [check, firstError, run_bind]

theorem run_then_error {σ : Type} (cs : Checks) (p : Prog σ Unit) (w : World σ) (e : Err)
    (h : p.run w = .error e) :
    (do check cs; p : Prog σ Unit).run w = .error (firstError cs e) := by
  induction cs with
  | nil => exact h
  | cons x cs ih =>
    obtain ⟨test, err⟩ := x
    cases test <;> simp_all [check, firstError, run_bind]

def applyTables {σ : Type} (guards : World σ → Checks) (next : World σ → σ) : Prog σ Unit := do
  let w ← view
  check (guards w)
  setFam (next w)

theorem tables_ok {σ : Type} (guards : World σ → Checks) (next : World σ → σ) (w w' : World σ) :
    (applyTables guards next).run w = .ok ((), w') ↔
      Pass (guards w) ∧ w' = {w with fam := next w} := by isi_ok [applyTables, check_ok]

theorem tables_within {σ : Type} (guards : World σ → Checks) (next : World σ → σ) :
    (applyTables guards next).Within Effects.tables := by unfold applyTables; effects [check_within]

def overwrite {k v : Type} [DecidableEq k] (f : k → v) (i : k) (x : v) : k → v :=
  fun j => if j = i then x else f j

end Iroha.Isi.Privacy.WorldChecks
