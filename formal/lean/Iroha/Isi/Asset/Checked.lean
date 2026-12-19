import Iroha.Core.Catalog

/-! Read-only fallible business computations and single-key table updates. -/
namespace Iroha.Isi.Asset

def check (b : Bool) (e : Err := .policy) : Except Err Unit :=
  if b then .ok () else .error e

def lookup (o : Option α) (e : Err := .notFound) : Except Err α :=
  o.elim (.error e) .ok

def readResult (r : Except Err α) : Prog σ α :=
  match r with
  | .ok a => pure a
  | .error e => fail e

theorem readResult_ok {r : Except Err α} {w w' : World σ} {a : α} :
    (readResult r).run w = .ok (a,w') ↔ r = .ok a ∧ w' = w := by
  cases r <;> simp [readResult, eq_comm]

theorem readResult_within (r : Except Err α) (c : Effects) :
    (readResult (σ := σ) r).Within c := by
  cases r <;> simp [readResult, Prog.Within.pure, Prog.Within.fail]

def replace [DecidableEq κ] (t : κ → α) (k : κ) (v : α) : κ → α :=
  fun x => if x = k then v else t x

end Iroha.Isi.Asset
