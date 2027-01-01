import FastpqDeployGroupHelperMemory
import FastpqDeployGroupSave

/-! Writes stay inside the two scratch frames and point slots.
Both regions lie below the nested register saves. The mapped stores
preserve the signature head and commute with those saves, including
the access checks on the saved register pairs. -/
namespace Fastpq.Security.DeployGroup.Helper
open ScalarMachine (Caller)
open IteratorMapping (Process)
open ReturnFrame (groupSP)
open ReturnSave (Inner)
open WideStack (Stack sp get)
open PlatformProcess (bytes)
open DeployService (Resident)
open DeployPadReturn (Space Access patch patch_live patch_allow patch_away
  helperStart helperLayout)
open DeployReturn (saveInner)
open DecoderRefinement (writeLE)
set_option maxRecDepth 20000
set_option maxHeartbeats 750000

variable {a : Caller} {s cache : Nat} {b d : Stack} {m saved t : Process} {i : Inner}

private theorem bounds (room : Space a s cache) {p k : Nat}
    (ok : region (groupSP a-192) p k) :
    groupSP a-192 ≤ p ∧ p+k ≤ sp a-64 := by
  have := helperLayout room
  unfold region cell at ok
  omega

theorem allowed (room : Space a s cache) (acc : Access a m) :
    Allowed (groupSP a-192) m := by
  intro p ok
  obtain ⟨lo,hi⟩ := bounds room (k:=32) (.inl ⟨ok,rfl⟩)
  rw [helperStart] at lo
  exact ⟨acc _ _ _ lo (by omega),acc _ _ _ lo (by omega)⟩

theorem transport (room : Space a s cache) (live : Resident a s cache b m d)
    (w : Writes (groupSP a-192) m t)
    (sep : (a.reg 1).toNat+32 ≤ groupSP a-192 ∨ sp a+641 ≤ (a.reg 1).toNat) :
    (∃ d', Resident a s cache b t d') ∧
    get (bytes t) (a.reg 1).toNat 32 = get (bytes m) (a.reg 1).toNat 32 := by
  induction w generalizing d with
  | refl => exact ⟨⟨_,live⟩,rfl⟩
  | store p n k ok =>
    obtain ⟨lo,hi⟩ := bounds room ok
    have len : (writeLE k n).length = k := CompactFields.width ..
    refine ⟨⟨_,patch_live room live p (writeLE k n) (by rwa [← helperStart]) (by omega)⟩,
      patch_away _ _ _ _ _ (by omega)⟩
  | trans _ _ ih₁ ih₂ =>
    obtain ⟨⟨_,mid⟩,first⟩ := ih₁ live
    obtain ⟨final,last⟩ := ih₂ mid
    exact ⟨final,last.trans first⟩

theorem unSave (room : Space a s cache) (acc : Access a m)
    (start : saveInner a m i = some saved) (w : Writes (groupSP a-192) saved t) :
    ∃ u, Writes (groupSP a-192) m u ∧ saveInner a u i = some t := by
  induction w generalizing m with
  | refl => exact ⟨_,.refl _,start⟩
  | store p n k ok =>
    have hi := (bounds room ok).2
    rw [save_eq room acc] at start
    refine ⟨_,.store p n k ok,?_⟩
    rw [save_eq room (acc.same (patch_allow m p (writeLE k n))),
      save_patch _ _ _ _ _ (by rw [CompactFields.width]; exact hi),Option.some.inj start]
  | trans _ _ ih₁ ih₂ =>
    obtain ⟨u,first,mid⟩ := ih₁ acc start
    obtain ⟨v,last,done⟩ := ih₂ (acc.same first.perm) mid
    exact ⟨v,.trans first last,done⟩

#print axioms allowed
#print axioms transport
#print axioms unSave
end Fastpq.Security.DeployGroup.Helper
