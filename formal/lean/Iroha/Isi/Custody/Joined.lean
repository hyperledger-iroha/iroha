import Iroha.Isi.Asset.NumericTransfer
import Iroha.Isi.Custody.Checked

/-! Shared-world composition with the Asset family's registered ordinary transfer model.
Both components see the same ledger and permission state. -/
namespace Iroha.Isi.Custody.Joined

structure State (σ : Type) where
  localTables : σ
  numeric : Asset.Numeric.State

def localLens : Lens (State σ) σ where
  get := State.localTables
  put s a := {s with localTables := a}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def assetLens : Lens (State σ) Asset.Numeric.State where
  get := State.numeric
  put s a := {s with numeric := a}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def sub (l : Lens Γ σ) (w : World Γ) : World σ := ⟨w.ledger,w.authz,l.get w.fam⟩

def merge (l : Lens Γ σ) (w : World Γ) (v : World σ) : World Γ := ⟨v.ledger,v.authz,l.put w.fam v.fam⟩

theorem lift_ok {l : Lens Γ σ} {p : Prog σ α} {w w' : World Γ} {a : α} :
    (p.lift l).run w = .ok (a,w') ↔ ∃ v, p.run (sub l w) = .ok (a,v) ∧ w' = merge l w v := by
  rw [Prog.run_lift]
  unfold sub merge
  cases h : p.run ⟨w.ledger,w.authz,l.get w.fam⟩ with
  | error e => simp
  | ok pair => rcases pair with ⟨b,m⟩; simp; grind

end Iroha.Isi.Custody.Joined
