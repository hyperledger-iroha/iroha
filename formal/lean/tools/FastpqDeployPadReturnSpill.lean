import FastpqDeployPadReturnSlots

/-! Store the five saved register pairs as one 80-byte span below the
verifier SP. Reload each register from the mapped bytes after checking
the read permission of the updated process. -/
namespace Fastpq.Security.DeployPadReturn
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (Stack sp get)
open NoritoProof (Bytes)
open DecoderRefinement (little writeLE)
open PlatformProcess (bytes allow)
open DeployService (Resident)
set_option maxRecDepth 20000
set_option maxHeartbeats 800000

private def pairBytes (p : Nat × Nat) := writeLE 8 p.1 ++ writeLE 8 p.2

private def savePairs (stack : Nat → Option (Nat × Nat)) : Option Bytes := do
  let a ← stack 384
  let b ← stack 400
  let c ← stack 416
  let d ← stack 432
  let e ← stack 448
  return [a,b,c,d,e].flatMap pairBytes

private def readPair (v : Bytes) (offset : Nat) :=
  let rest := v.drop offset
  (little (rest.take 8),little ((rest.drop 8).take 8))

private def reload (v : Bytes) : Nat → Option (Nat × Nat) := fun i =>
  if i = 448 then some (readPair v 64)
  else if i = 432 then some (readPair v 48)
  else if i = 416 then some (readPair v 32)
  else if i = 400 then some (readPair v 16)
  else if i = 384 then some (readPair v 0)
  else none

def spill (m : Process) (base : Nat) (stack : Nat → Option (Nat × Nat)) :
    Option (Process × (Nat → Option (Nat × Nat))) := do
  guard (464 ≤ base)
  let v ← savePairs stack
  let start := base-464+384
  guard (allow m true start v.length)
  let out := patch m start v
  guard (allow out false start v.length)
  return (out,reload (get (bytes out) start v.length))

private def savedBytes (ptr lr : Nat) :=
  [(0,0),(0,0),(0,ptr),(0,0),(0,lr)].flatMap pairBytes

private theorem firstPair (x y : Nat) (v : Bytes) :
    readPair (pairBytes (x,y) ++ v) 0 = (little (writeLE 8 x),little (writeLE 8 y)) := by
  simp only [readPair,List.drop_zero,pairBytes,List.append_assoc,
    List.take_left' (CompactFields.width 8 x),List.drop_left' (CompactFields.width 8 x),
    List.take_left' (CompactFields.width 8 y)]

private theorem nextPair (p : Nat × Nat) (v : Bytes) (n : Nat) (lo : 16 ≤ n) :
    readPair (pairBytes p ++ v) n = readPair v (n-16) := by
  have len : (pairBytes p).length = 16 := by simp [pairBytes,CompactFields.width]
  have tail : (pairBytes p ++ v).drop n = v.drop (n-16) := by
    conv => lhs; arg 1; rw [show n = (pairBytes p).length + (n-16) by omega]
    rw [List.drop_length_add_append]
  rw [readPair,tail]
  rfl

private theorem roundtrip (ptr lr : Nat) (fit : ptr < 2^64) (lim : lr < 2^64) :
    reload (savedBytes ptr lr) = slots ptr lr := by
  funext i
  simp (disch := decide) only [savedBytes,reload,slots,List.flatMap_cons,List.flatMap_nil,nextPair,
    Nat.reduceSub,firstPair,CompactFields.little_write 8 ptr fit,CompactFields.little_write 8 lr lim,
    CompactFields.little_write 8 0 (by decide)]

theorem spilled {a : Caller} {s cache : Nat} {b d : Stack} {m : Process}
    (room : Space a s cache) (acc : Access a m) (h : Resident a s cache b m d)
    (lr : Nat) (lim : lr < 2^64) :
    ∃ out final, spill m (sp a) (slots (sp a+512) lr) = some (out,slots (sp a+512) lr) ∧
      Resident a s cache b out final ∧ Access a out ∧
      (∀ p n, sp a ≤ p → get (bytes out) p n = get (bytes m) p n) := by
  let v := savedBytes (sp a+512) lr
  let start := sp a-464+384
  have lo := room.low
  have hi := room.room
  have len : v.length = 80 := rfl
  have first : sp a-1696 ≤ start := by unfold start; omega
  have last : start+v.length = sp a := by unfold start; omega
  have wr := acc true start v.length first (by omega)
  have next := acc.same (patch_allow m start v)
  have rd := next false start v.length first (by omega)
  have saved : savePairs (slots (sp a+512) lr) = some v := rfl
  have restored : reload v = slots (sp a+512) lr := roundtrip _ _ (by omega) lim
  refine ⟨_,_,?_,patch_live room h start v first (by omega),next,?_⟩
  · unfold start at wr rd ⊢
    simp only [spill,lo,guard,↓reduceIte,saved,Option.bind_eq_bind,Option.bind_some,
      Option.pure_def,wr,rd,patch_read (v:=v) wr,restored]
  · intro p n pos
    exact patch_away m start v p n (.inr (by omega))

#print axioms spilled
end Fastpq.Security.DeployPadReturn
