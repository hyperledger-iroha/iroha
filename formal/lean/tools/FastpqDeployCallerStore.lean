import FastpqDeployCallerMachine

/-! Commit a caller write to the shared frame. The initialized context
is disjoint from all three borrowed slices, so the five update calls
can still copy their 96 bytes from the original arguments. -/
namespace Fastpq.Security.DeployCaller
open WideStack (Stack get put sp)
open NoritoProof (Bytes)
open ScalarMachine (Caller)
open IteratorMapping (Process)
open PlatformProcess (bytes)
open PlatformBorrow (sigPtr keyPtr msgPtr)
open ImportMemory (copy Outside)
set_option maxRecDepth 18000
set_option maxHeartbeats 650000

def store (a : Caller) (off : Nat) (bs : Bytes) (d : Stack) :=
  put d (sp a+off) bs

theorem localStore (a : Caller) (off : Nat) (bs : Bytes) (h : off+bs.length ≤ 512) :
    PlatformLocal.Local a (store a off bs) := by
  constructor
  · intro d p away
    have out : ¬ (sp a ≤ p ∧ p < sp a+512) := fun h => away (.inl h)
    exact WideStack.outside _ _ _ _ (by omega)
  · intro u v eq p live
    simp only [store,put,eq p live]

variable {a : Caller} {b d : Stack} {m : Process} {s cache : Nat} {sig k msg : Bytes}

theorem readBytes (h : DeployService.Resident a s cache b m d) (off n : Nat)
    (fit : off+n ≤ 512) : get (bytes m) (sp a+off) n = get d (sp a+off) n := by
  apply List.map_congr_left
  intro i hi
  have := List.mem_range.mp hi
  exact PlatformProcess.bytes_at (h.stored _ (.inl (by omega)))

private theorem keep {u v : Stack} {dst n : Nat} (out : Outside u v dst n) (p k : Nat)
    (gap : p+k ≤ dst ∨ dst+n ≤ p) : get v p k = get u p k := by
  apply List.map_congr_left
  intro i hi
  have := List.mem_range.mp hi
  exact out _ (by omega)

private theorem joinEq {u v w x : Bytes} (left : u = v) (right : w = x) :
    u ++ w = v ++ x := by rw [left,right]

private theorem append32 (u : Stack) (dst n p : Nat)
    (gap : p+32 ≤ dst ∨ dst+n+32 ≤ p) :
    get (copy u (dst+n) p 32) dst (n+32) = get u dst n ++ get u p 32 := by
  let v := copy u (dst+n) p 32
  have split : get v dst (n+32) = get v dst n ++ get v (dst+n) 32 := by
    simp only [WideStack.get,List.range_add,List.map_append,List.map_map,
      Function.comp_def,Nat.add_assoc]
  have out : Outside u v (dst+n) 32 := ImportMemory.outside _ _ _ _
  exact split.trans (joinEq (keep out _ _ (.inl (Nat.le_refl _)))
    (ImportMemory.copied u (dst+n) p 32 (by omega)))

private theorem copied (u : Stack) (dst p q r : Nat)
    (x : p+32 ≤ dst ∨ dst+96 ≤ p) (y : q+32 ≤ dst ∨ dst+96 ≤ q)
    (z : r+32 ≤ dst ∨ dst+96 ≤ r) :
    get (PlatformSequence.updates u dst p q r) dst 96 = get u p 32 ++ get u q 32 ++ get u r 32 := by
  let v := copy u dst p 32
  let w := copy v (dst+32) q 32
  have first : Outside u v dst 32 := ImportMemory.outside _ _ _ _
  have second : Outside v w (dst+32) 32 := ImportMemory.outside _ _ _ _
  have left : get v dst 32 = get u p 32 := ImportMemory.copied _ _ _ _ (by omega)
  exact (append32 w dst 64 r z).trans (joinEq
    ((append32 v dst 32 q (by omega)).trans
      (joinEq left (keep first q 32 (by omega))))
    ((keep second r 32 (by omega)).trans (keep first r 32 (by omega))))

theorem firstBytes (borrow : ChallengeInputs.Borrow a b sig k msg)
    (bs : Bytes) (len : bs.length = 208) :
    let d := store a 96 bs b
    let d' := PlatformSequence.updates d (sp a+160) (sigPtr a) (keyPtr a) (msgPtr a)
    get d' (sp a+160) 96 = sig.take 32 ++ k ++ msg := by
  have unchanged (p : Nat) (sep : PlatformBorrow.Apart a p) :
      get (store a 96 bs b) p 32 = get b p 32 := by
    unfold PlatformBorrow.Apart at sep
    exact AffineFrame.apart b p 32 (sp a+96) bs (by omega)
  obtain ⟨_,_,_,_,x,y,z⟩ := PlatformBorrow.regions borrow
  have sigAt := (unchanged _ x).trans (PlatformBorrow.prefixBytes borrow)
  have keyAt := (unchanged _ y).trans borrow.encoded
  have msgAt := (unchanged _ z).trans borrow.message
  unfold PlatformBorrow.Apart at x y z
  exact (copied (store a 96 bs b) (sp a+160) (sigPtr a) (keyPtr a) (msgPtr a)
    (by omega) (by omega) (by omega)).trans
      (joinEq (joinEq sigAt keyAt) msgAt)

#print axioms localStore
#print axioms readBytes
#print axioms firstBytes
end Fastpq.Security.DeployCaller
