import Fastpq.Security.LinkedSemantics
import Fastpq.Security.RuntimeSemantics
import Fastpq.Security.SourceAdmission
import Fastpq.Security.PurifiedCopy
import Fastpq.Security.ReceiptGame

/-! Restrict a terminal event to submissions admitted by a separate
ledger check. Repeated answers and repeated workspace coordinates
retain their multiplicities in both experiments. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/iroha_core/src/smartcontracts/isi/asset.rs::fn ensure_user_numeric_asset_source_authority(

namespace Fastpq.Security.AdmittedGame
open Std Lean.Grind

theorem stop (u v : Prop) [Decidable u] [Decidable v] (h : u → v) :
    Game.prob (Game.Tree.stop (A := Nat) (decide u)) ≤
      Game.prob (Game.Tree.stop (A := Nat) (decide v)) := by
  by_cases a : u
  · simp [Game.prob,a,h a]
  · by_cases b : v <;> simp [Game.prob,a,b] <;> decide

theorem read (xs : List Nat) (pos : 0 < xs.length) (l r : Nat → Game.Tree Nat)
    (h : ∀ x, Game.prob (l x) ≤ Game.prob (r x)) :
    Game.prob (.read xs pos l) ≤ Game.prob (.read xs pos r) := by
  rw [Game.prob,Game.prob]
  have p := Rat.natCast_pos.mpr pos
  apply Rat.le_of_mul_le_mul_right _ p
  rw [Rat.div_mul_cancel (Rat.ne_of_gt p),Rat.div_mul_cancel (Rat.ne_of_gt p)]
  exact Hybrid.total_mono xs h

theorem measure {R : Type} [CommRing R] [LE R] [LT R] [LawfulOrderLT R]
    [IsLinearOrder R] [OrderedRing R] (u v : Nat → Bool) (s : Workspace.State R)
    (h : ∀ i, u i = true → v i = true) :
    Purified.readWork u s ≤ Purified.readWork v s := by
  unfold Purified.readWork
  induction s with
  | nil => exact Std.le_refl _
  | cons a s ih =>
    have hw : 0 ≤ Workspace.weight a := OrderedRing.sq_nonneg
    have sub := h a.work
    cases hu : u a.work <;> cases hv : v a.work <;>
      simp only [List.filter_cons,hu,hv,Bool.false_eq_true,ite_true,ite_false,Hybrid.total] <;>
      grind

end Fastpq.Security.AdmittedGame
