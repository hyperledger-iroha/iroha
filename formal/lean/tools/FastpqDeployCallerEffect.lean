import FastpqDeployCallerRaw

/-! Compute the caller observations up to the branch into padding.
The counter load uses the stack after six stores. The last STP uses
vectors loaded before the length arithmetic. -/
namespace Fastpq.Security.DeployCaller
open WideStack (Stack get put)
open NoritoProof (Bytes)
open DecoderRefinement (writeLE little)
open ContextFrame (move copy suffix counters)
set_option maxRecDepth 34000
set_option maxHeartbeats 280000

private theorem restored (s : Stack) :
    put (stores s) 336 (get (stores s) 128 32) = copy s := by
  let a := put s 432 (get s 224 32)
  let b := put a 464 (get a 256 16)
  have q1 : get a 272 16 = get b 272 16 :=
    (AffineFrame.apart _ _ _ _ _ (.inl (by decide))).symm
  have q2 : get s 288 16 = get b 288 16 := by
    unfold b a
    rw [AffineFrame.apart _ _ _ _ _ (.inl (by decide)),
      AffineFrame.apart _ _ _ _ _ (.inl (by decide))]
  have pair : get a 272 16 ++ get s 288 16 = get b 272 32 := by
    rw [q1,q2]
    rfl
  unfold b a at pair
  unfold stores
  dsimp only
  rw [pair]
  simp only [ContextFrame.vector_store]
  rfl

private theorem loaded (s : Stack) :
    counters (stores s) = counters (copy s) := by
  rw [← restored,counters,counters,
    AffineFrame.apart _ 496 8 336 _ (.inr (by simp [WideStack.get])),
    AffineFrame.apart _ 504 8 336 _ (.inr (by simp [WideStack.get]))]

private theorem encoded (used count : Nat) : lengthBytes used count = suffix used count := by
  simp only [lengthBytes,rev_bytes]
  rfl

def result (base s : Nat) (m : Stack) : Call :=
  let (used,count) := counters (copy m)
  ⟨s+DeployHash.padEntry,s+DeployReloc.entry+4*112,base+368,base+32,16,base+512,base+512,
    put (copy m) 32 (suffix used count)⟩

theorem effect (base s : Nat) (t : State) (fit : base+512 < 2^64) :
    (run base (s+DeployReloc.entry+4*82) t program).map readCall = some (result base s t.mem) := by
  have len : lengthBytes (little (get (stores t.mem) 496 8)) (little (get (stores t.mem) 504 8)) =
      suffix (counters (copy t.mem)).1 (counters (copy t.mem)).2 := by
    rw [← loaded,← encoded]; rfl
  have target := (link s).2.2.2.1
  rw [reduced,snapshot,len,restored,
    Nat.mod_eq_of_lt (show base+304 < 2^64 by omega),
    Nat.mod_eq_of_lt (show base+304+64 < 2^64 by omega),
    Nat.mod_eq_of_lt (show base+32 < 2^64 by omega),Nat.mod_eq_of_lt fit]
  unfold result
  dsimp only
  rw [show s+DeployReloc.entry+4*82+116 = s+DeployReloc.entry+4*111 by omega,target]

#print axioms effect
end Fastpq.Security.DeployCaller
