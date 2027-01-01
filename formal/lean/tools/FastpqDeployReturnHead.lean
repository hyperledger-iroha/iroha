import FastpqDeploySigFinal

/-! The three updates preserve their input slices. Publishing the
context and running the last two imports touches only the scratch
frame. Recover R from the process returned by the seventh call. -/
namespace Fastpq.Security.DeployReturn
open IteratorMapping (Process)
open WideStack (Stack get sp)
open ScalarMachine (Caller)
open NoritoProof (Bytes)
open DeployCaller (Call after publish store)
open DeployService (Resident)
open PlatformProcess (bytes)
open PlatformBorrow (sigPtr)
set_option maxRecDepth 24000
set_option maxHeartbeats 750000

private theorem afterApart {a : Caller} {p : Nat} (t : Call) (d : Stack)
    (sep : PlatformBorrow.Apart a p) : get (after a t d) p 32 = get d p 32 := by
  unfold PlatformBorrow.Apart at sep
  have same : get (after a t d) p 32 = get (publish a t d) p 32 := by
    unfold after PlatformSequence.finish ImportMemory.copy ImportMemory.zero
    apply List.map_congr_left
    intro i hi
    have := List.mem_range.mp hi
    rw [ImportMemory.outside _ _ _ _ _ (by omega),ImportMemory.outside _ _ _ _ _ (by omega)]
    have apart : p+i ≠ sp a+368+96 := by omega
    simp only [PlatformSequence.tag,apart,↓reduceIte]
  rw [same]
  unfold publish store
  repeat rw [AffineFrame.apart _ _ _ _ _ (by
    simp only [WideStack.get,List.length_map,List.length_range]
    omega)]

theorem signatureHead {a : Caller} {s cache : Nat} {b d : Stack}
    {sig k msg raw : Bytes} {m out : Process} {t : Call}
    (borrow : ChallengeInputs.Borrow a b sig k msg)
    (frame : DeployUpdate.Frame a s cache b m d raw)
    (live : Resident a s cache b out (after a t d)) :
    get (bytes out) (a.reg 1).toNat 32 = sig.take 32 := by
  have apart := (PlatformBorrow.regions borrow).sigSep
  have kept := (afterApart t d apart).trans (frame.sources _ apart)
  refine Eq.trans ?_ (kept.trans (PlatformBorrow.prefixBytes borrow))
  apply List.map_congr_left
  intro i hi
  have := List.mem_range.mp hi
  exact PlatformProcess.bytes_at (live.stored _ (.inr (.inl (by unfold sigPtr; omega))))

#print axioms signatureHead
end Fastpq.Security.DeployReturn
