import FastpqDeployPadReturnSpill
import FastpqDeployPadReturnStore
import FastpqDeploySigKeep

/-! The padding callee writes only below SP and at offsets 496 and
512. Its mapped return preserves the key coordinates, the saved scalar
and every 32-byte interval outside the scratch frame. -/
namespace Fastpq.Security.DeploySig
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (Stack get sp)
open PlatformProcess (bytes)
open NoritoProof (Bytes)
open DecoderRefinement (writeLE)
open DeployPadReturn (spill commit patch patch_away)
set_option maxRecDepth 24000
set_option maxHeartbeats 900000

variable {m t out : Process} {stack pairs : Nat → Option (Nat × Nat)}

private theorem spill_eq {base : Nat} (saved : spill m base stack = some (t,pairs)) :
    ∃ v : Bytes, v.length = 80 ∧ 464 ≤ base ∧ t = patch m (base-80) v := by
  unfold spill at saved
  obtain ⟨_,guarded,step⟩ := Option.bind_eq_some_iff.mp saved
  have low : 464 ≤ base := by
    by_cases ok : 464 ≤ base
    · exact ok
    · simp [guard,ok] at guarded
  obtain ⟨v,encoded,step⟩ := Option.bind_eq_some_iff.mp step
  obtain ⟨_,_,step⟩ := Option.bind_eq_some_iff.mp step
  obtain ⟨_,_,done⟩ := Option.bind_eq_some_iff.mp step
  refine ⟨v,?_,low,?_⟩
  · obtain ⟨_,_,q⟩ := Option.bind_eq_some_iff.mp encoded
    obtain ⟨_,_,q⟩ := Option.bind_eq_some_iff.mp q
    obtain ⟨_,_,q⟩ := Option.bind_eq_some_iff.mp q
    obtain ⟨_,_,q⟩ := Option.bind_eq_some_iff.mp q
    obtain ⟨_,_,q⟩ := Option.bind_eq_some_iff.mp q
    rw [← Option.some.inj q]
    rfl
  · rw [← show base-464+384 = base-80 by omega]
    exact (congrArg Prod.fst (Option.some.inj done)).symm

theorem padKeep {a : Caller} {b : Stack} {block : Bytes}
    (key : Key a b m) (len : block.length = 128)
    (saved : spill m (sp a) stack = some (t,pairs))
    (stored : commit t (sp a) 0 (0::block) = some out) :
    Key a b out ∧ get (bytes out) (sp a) 32 = get (bytes m) (sp a) 32 ∧
      ∀ ptr, ptr+32 ≤ sp a-80 ∨ sp a+641 ≤ ptr →
        get (bytes out) ptr 32 = get (bytes m) ptr 32 := by
  obtain ⟨v,width,low,rfl⟩ := spill_eq saved
  unfold commit at stored
  obtain ⟨_,_,next⟩ := Option.bind_eq_some_iff.mp stored
  obtain ⟨_,_,next⟩ := Option.bind_eq_some_iff.mp next
  obtain ⟨_,_,done⟩ := Option.bind_eq_some_iff.mp next
  rw [← Option.some.inj done]
  have size : (0::block).length = 129 := by rw [List.length_cons,len]
  have cursor := CompactFields.width 8 0
  have mid := key.patch (sp a-80) v (by omega) (by omega)
  have last := mid.patch (sp a+496) (writeLE 8 0) (by omega) (by omega)
  refine ⟨last.patch (sp a+512) (0::block) (by omega) (by omega),?_,?_⟩
  · rw [patch_away _ _ _ _ _ (.inl (by omega)),patch_away _ _ _ _ _ (.inl (by omega)),
      patch_away _ _ _ _ _ (.inr (by omega))]
  · intro ptr sep
    rw [patch_away _ _ _ _ _ (by omega),patch_away _ _ _ _ _ (by omega),
      patch_away _ _ _ _ _ (by omega)]

#print axioms padKeep
end Fastpq.Security.DeploySig
