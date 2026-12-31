import FastpqDeployWideRun
import FastpqDeployReturnNested
import FastpqDeployReturnPairs

/-! The nested STP and LDP instructions use the same process as the
four output STPs. The proof allows every register pair and every pair
of unsigned 256-bit coordinates. The private arithmetic stack below
the save area remains outside this projection. -/
namespace Fastpq.Security.DeployReturn
open ScalarMachine (Caller)
open IteratorMapping (Process)
open PlatformProcess (allow bytes)
open DeployPadReturn (Access patch_away)
open WideStack (Stack sp get)
open ReturnSave (Inner)
set_option maxRecDepth 24000
set_option maxHeartbeats 800000

variable {a : Caller} {m out : Process} {x y : Nat}

def handoff (a : Caller) (m : Process) (i : Inner) (x y : Nat) :
    Option (Process × Inner) := do
  let saved ← saveInner a m i
  let result ← storePairs a saved x y
  let restored ← loadInner a result
  return (result,restored)

private theorem savedArea (stored : storeXY a m x y = some out) :
    ReturnSave.pop (bytes out) (sp a-64) = ReturnSave.pop (bytes m) (sp a-64) := by
  unfold storeXY at stored
  obtain ⟨_,_,step⟩ := Option.bind_eq_some_iff.mp stored
  obtain ⟨_,_,endState⟩ := Option.bind_eq_some_iff.mp step
  rw [← Option.some.inj endState]
  have same (p : Nat) (low : p+16 ≤ sp a+512) :
      ReturnSave.load (bytes (DeployPadReturn.patch (DeployPadReturn.patch m
        (sp a+512) (DecoderRefinement.writeLE 32 x))
        (sp a+544) (DecoderRefinement.writeLE 32 y))) p = ReturnSave.load (bytes m) p := by
    unfold ReturnSave.load ChallengeStack.word
    repeat rw [patch_away _ _ _ _ _ (.inl (by omega))]
  unfold ReturnSave.pop
  rw [same _ (by omega),same _ (by omega),same _ (by omega),same _ (by omega)]

theorem handoff_eq (acc : Access a m) (deep : 2560 ≤ a.sp) (i : Inner)
    (hx : x < 2^256) (hy : y < 2^256) :
    ∃ out, handoff a m i x y = some (out,i) ∧ loadXY a out = some (x,y) ∧
      Access a out ∧ allow out = allow m ∧
      ∀ ptr, ptr+32 ≤ sp a-64 ∨ sp a+576 ≤ ptr →
        get (bytes out) ptr 32 = get (bytes m) ptr 32 := by
  obtain ⟨saved,save,mem,perm,access,away⟩ := savedInner acc deep i
  obtain ⟨out,stored,read,final,rights,kept⟩ := storedXY access hx hy
  have back := loadedInner final deep
  rw [savedArea stored,mem,ReturnSave.innerRoundtrip] at back
  refine ⟨out,?_,read,final,rights.trans perm,?_⟩
  · unfold handoff
    refine DeployWide.bindAt save ?_
    rw [storePairs_eq a saved hx hy]
    refine DeployWide.bindAt stored ?_
    refine DeployWide.bindAt back ?_
    rfl
  · intro ptr sep
    exact (kept ptr (by omega)).trans (away ptr 32 (by omega))

#print axioms handoff_eq
end Fastpq.Security.DeployReturn
