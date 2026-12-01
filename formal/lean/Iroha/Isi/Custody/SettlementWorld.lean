import Iroha.Isi.Custody.SettlementAsset

/-! Composition of the family owner's tables and the shared numeric asset world.
The overlay lenses preserve every unrelated table, including during maintenance-fee settlement. -/

namespace Iroha.Isi.Custody.Settlement
open Iroha.Isi.Asset (Numeric.State)

structure Combined (σ : Type) where
  localState : σ
  numeric : Iroha.Isi.Asset.Numeric.State

namespace Combined

def localLens : Lens (Combined σ) σ where
  get := Combined.localState
  put s l := { s with localState := l }
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def assetLens : Lens (Combined σ) Iroha.Isi.Asset.Numeric.State where
  get := Combined.numeric
  put s n := {s with numeric := n}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def project (L : Lens Γ σ) (w : World Γ) : World σ := ⟨w.ledger,w.authz,L.get w.fam⟩
def sync (L : Lens Γ σ) (w : World Γ) (s : World σ) : World Γ := ⟨s.ledger,s.authz,L.put w.fam s.fam⟩

theorem lifted_ok (L : Lens Γ σ) (p : Prog σ α) (w w' : World Γ) (x : α) :
    (p.lift L).run w = .ok (x,w') ↔ ∃ s, p.run (project L w) = .ok (x,s) ∧ w' = sync L w s := by
  rw [Prog.run_lift]
  unfold project sync
  cases h : p.run ⟨w.ledger,w.authz,L.get w.fam⟩ with
  | error e => simp
  | ok r => cases r; simp [eq_comm]; grind

end Combined
end Iroha.Isi.Custody.Settlement
