import FastpqDeployMachFix

/-! Recover the raw bytes consumed by the retained dyld program. Each
block is a little-endian integer with a high byte of one, so trailing
zeroes belong to the payload up to the sentinel. -/
namespace Fastpq.Security.DeployMachFix
open DecoderRefinement (writeLE little)
open DeployTapeRebase (Code)
open DeployTapeRebase.Linked (constants part15)
set_option maxRecDepth 32768
set_option maxHeartbeats 1500000

def payload (x : Nat) := writeLE ((width x).getD 0) x

def codeBytes : Code → List UInt8
  | .block _ x => payload x
  | .seq l r => codeBytes l ++ codeBytes r

def rebaseBytes : List UInt8 :=
  [0x11,0x22,0] ++ codeBytes constants.code ++ [0x23,0] ++ codeBytes part15.code ++ [0,0]

def bindBytes : List UInt8 := payload eagerBytes

def lazyBindBytes : List UInt8 := lazyBytes.flatMap payload

def streams : List (Nat × List UInt8) :=
  [(DeployMach.image.rebase.1,rebaseBytes),(DeployMach.image.bind.1,bindBytes),
   (DeployMach.image.lazyBind.1,lazyBindBytes)]

private theorem written (n x : Nat) : (writeLE n x).length = n := by
  induction n generalizing x <;> simp [writeLE, *]

private theorem high (n x : Nat) (h : x / 256^n = 1) :
    little (writeLE n x ++ [1]) = x := by
  induction n generalizing x with
  | zero =>
    simp at h
    subst x
    rfl
  | succ n ih =>
    rw [Nat.pow_succ,Nat.mul_comm,← Nat.div_div_eq_div_mul] at h
    rw [writeLE,List.cons_append,little,ih _ h,Nat.toUInt8,UInt8.toNat_ofNat']
    omega

/-- Successful width checks identify the unique terminating high byte.
Reattaching it to the recovered payload reproduces the original operand. -/
theorem recover {x n : Nat} (h : width x = some n) :
    (payload x).length = n ∧ little (payload x ++ [1]) = x := by
  unfold payload
  rw [h,Option.getD_some]
  refine ⟨written _ _,high _ _ ?_⟩
  simp only [width] at h
  split at h
  · rename_i ok
    rw [Nat.shiftRight_eq_div_pow,Nat.pow_mul] at ok
    exact (Option.some.inj h) ▸ ok
  · contradiction

theorem codeSize {c : Code} {n : Nat} (h : byteLength c = some n) :
    (codeBytes c).length = n := by
  induction c generalizing n with
  | block f x => exact (recover h).1
  | seq l r ih jh =>
    simp only [byteLength,bind,pure,Option.bind_eq_some_iff,Option.some.injEq] at h
    obtain ⟨a,ha,b,hb,rfl⟩ := h
    rw [codeBytes,List.length_append,ih ha,jh hb]

theorem lazyLength {xs ns : List Nat} (h : xs.mapM width = some ns) :
    (xs.flatMap payload).length = ns.sum := by
  induction xs generalizing ns with
  | nil =>
    simp at h
    subst ns
    rfl
  | cons x xs ih =>
    simp only [List.mapM_cons,bind,pure,Option.bind_eq_some_iff,Option.some.injEq] at h
    obtain ⟨a,ha,b,hb,rfl⟩ := h
    rw [List.flatMap_cons,List.length_append,(recover ha).1,ih hb,List.sum_cons]

theorem sizes : rebaseBytes.length = 180000 ∧ bindBytes.length = 344 ∧
    lazyBindBytes.length = 6216 := by
  obtain ⟨r,b,l⟩ := byteCounts
  refine ⟨?_,(recover b).1,?_⟩
  · simp only [rebaseSize,bind,pure,Option.bind_eq_some_iff,Option.some.injEq] at r
    obtain ⟨a,ha,c,hc,eq⟩ := r
    simp only [rebaseBytes,List.length_append,codeSize ha,codeSize hc]
    exact eq
  · simp only [lazySize,Option.map_eq_some_iff] at l
    obtain ⟨ns,h,eq⟩ := l
    exact (lazyLength h).trans eq

theorem extent : streams.map (fun r => (r.1,r.2.length)) =
    [(401473536,180000),(401653536,344),(401653880,6216)] := by
  obtain ⟨a,b,c⟩ := sizes
  simp only [streams,List.map_cons,List.map_nil,a,b,c]
  rfl

#print axioms recover
#print axioms codeSize
#print axioms lazyLength
#print axioms sizes
#print axioms extent
end Fastpq.Security.DeployMachFix
