import FastpqDeployCallerCommit
import FastpqDeployCallerCalls
import FastpqDeployCallerCompress

/-! The copied chaining state occupies SP+304 through SP+367. The
padding operations leave all eight words intact in the process that
will supply the compressor arguments. -/
namespace Fastpq.Security.DeployPadReturn
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (Stack get sp)
open NoritoProof (Bytes)
open DeployCaller (Call publish store after)
open ImportMemory (Outside copy zero)
set_option maxRecDepth 24000
set_option maxHeartbeats 700000

private theorem published (a : Caller) (t : Call) (d : Stack) :
    get (publish a t d) (sp a+304) 64 = get t.mem 304 64 := by
  unfold publish store
  rw [AffineFrame.apart _ _ _ _ _ (.inr (by simp only [WideStack.get,List.length_map,List.length_range];omega)),
    AffineFrame.apart _ _ _ _ _ (.inl (by omega)),
    AffineFrame.apart _ _ _ _ _ (.inl (by omega))]
  apply List.map_congr_left
  intro i hi
  have bound := List.mem_range.mp hi
  have lt : sp a+304+i-(sp a+288) < (get t.mem 288 80).length := by
    simp only [WideStack.get,List.length_map,List.length_range]
    omega
  rw [WideStack.put]
  split
  case isFalse => omega
  rw [List.getElem?_eq_getElem lt,Option.getD_some]
  simp only [WideStack.get,List.getElem_map,List.getElem_range]
  congr 1
  omega

private theorem seedAfterPadding (d : Stack) (p : Nat) :
    get (PlatformSequence.finish d (p+368) (p+32)) (p+304) 64 = get d (p+304) 64 := by
  let t := PlatformSequence.tag d (p+368+96)
  let u := zero t (p+368+97) 15
  have cleared : Outside t u (p+368+97) 15 := ImportMemory.outside _ _ _ _
  have copied : Outside u (copy u (p+368+112) (p+32) 16) (p+368+112) 16 :=
    ImportMemory.outside _ _ _ _
  apply List.map_congr_left
  intro i hi
  have := List.mem_range.mp hi
  refine (copied (p+304+i) (by omega)).trans ((cleared _ (by omega)).trans ?_)
  unfold t
  rw [PlatformSequence.tag]
  split <;> first | rfl | omega

theorem seed {a : Caller} {s cache : Nat} {b d : Stack} {r k msg : Bytes} {m : Process}
    (localStack : Stack) (hr : r.length = 32) (hk : k.length = 32) (hm : msg.length = 32)
    (h : DeployService.Resident a s cache b m (after a (DeployCaller.entry (sp a) s localStack r k msg) d)) :
    ScalarWords.load 8 (get (PlatformProcess.bytes m) (sp a+304) 64) = ChallengeProgram.ivWords := by
  rw [DeployCaller.readBytes h 304 64 (by decide),after,seedAfterPadding,published]
  dsimp only [DeployCaller.entry]
  rw [AffineFrame.apart _ 304 64 32 _ (.inr (by rw [List.length_reverse,CompactFields.width];decide))]
  exact (ContextFrame.fields localStack ((r ++ k ++ msg) ++ List.replicate 32 0)
    (by simp [hr,hk,hm])).1

#print axioms seed
end Fastpq.Security.DeployPadReturn
