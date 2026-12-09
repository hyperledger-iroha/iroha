import Iroha.Core.Catalog

/-! Read-only preflights that compute a value or return the first error, before the overlay writes. -/
namespace Iroha.Isi.Custody

def check (ok : Bool) (e : Err) : Except Err Unit := if ok then .ok () else .error e

def lookup (o : Option α) (e : Err := .notFound) : Except Err α :=
  match o with | some a => .ok a | none => .error e

def readResult (x : Except Err α) : Prog σ α :=
  match x with | .ok a => pure a | .error e => fail e

theorem readResult_ok {x : Except Err α} {a : α} {w w' : World σ} :
    (readResult x).run w = .ok (a,w') ↔ x = .ok a ∧ w' = w := by
  cases x <;> simp [readResult, eq_comm]

theorem readResult_within {c : Effects} (x : Except Err α) : (readResult x : Prog σ α).Within c := by
  cases x <;> effects

def put [DecidableEq κ] (table : κ → α) (key : κ) (value : α) : κ → α :=
  fun k => if k = key then value else table k

@[simp] theorem put_at [DecidableEq κ] (t : κ → α) (k : κ) (v : α) : put t k v k = v := by simp [put]
@[simp] theorem put_other [DecidableEq κ] (t : κ → α) {k i : κ} (h : i ≠ k) (v : α) :
    put t k v i = t i := by simp [put, h]

end Iroha.Isi.Custody
