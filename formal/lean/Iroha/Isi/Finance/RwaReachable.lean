import Iroha.Isi.Finance.RwaRegister
import Iroha.Isi.Finance.RwaControls
import Iroha.Isi.Finance.RwaMetadataBound
import Iroha.Isi.Finance.RwaMovement

/-! Every successful step of the complete twelve-variant box preserves hold coverage for every
lot. The initial state may have any set of pre-existing lots satisfying coverage. -/
namespace Iroha.Isi.Finance.Rwa

inductive Step : W → W → Prop
  | register {w w' a x} :
      ((Register.exec a x).lift lotsLens).run w = .ok ((),w') → Step w w'
  | merge {w w' a x} :
      ((Merge.exec a x).lift lotsLens).run w = .ok ((),w') → Step w w'
  | single {w w' op a id} :
      ((Local.exec op a id).lift lotsLens).run w = .ok ((),w') → Step w w'
  | transfer {w w' a src x} : (Transfer.exec a src x).run w = .ok ((),w') → Step w w'
  | forceTransfer {w w' a x} : (ForceTransfer.exec a x).run w = .ok ((),w') → Step w w'

theorem Step.covered {w w'} (step : Step w w') (hc : HeldCovered w.fam.lots) :
    HeldCovered w'.fam.lots := by
  cases step with
  | register h =>
    obtain ⟨v,hv,rfl⟩ := lift_ok _ |>.mp h
    exact Register.covered _ _ hv hc
  | merge h =>
    obtain ⟨v,hv,rfl⟩ := lift_ok _ |>.mp h
    exact Merge.covered _ _ hv hc
  | single h =>
    obtain ⟨v,hv,rfl⟩ := lift_ok _ |>.mp h
    exact Local.covered _ _ _ hv hc
  | transfer h => exact Transfer.covered _ _ _ h hc
  | forceTransfer h => exact ForceTransfer.covered _ _ h hc

inductive Reachable (initial : W) : W → Prop
  | start : Reachable initial initial
  | next : Reachable initial a → Step a b → Reachable initial b

theorem reachable_held_covered {start w} (initial : HeldCovered start.fam.lots) (h : Reachable start w) :
    ∀ id r, w.fam.lots.rows id = some r → r.held ≤ r.quantity := by
  induction h with
  | start => exact initial
  | next _ h ih => exact h.covered ih

end Iroha.Isi.Finance.Rwa
