import FastpqDeployCompressFrame

/-! The 16-word SHA-512 schedule lives at X17, the bottom of the
compressor frame. C31, C32, C36 and C42 clear the slots in descending
address order. Ring accesses by C46, C51, C52, C58, C63 and C103
use the current mapped bytes. -/
namespace Fastpq.Security.DeployCompress
open IteratorMapping (Process)
open PlatformProcess (bytes allow)
open DeployPadReturn (Access Space patch patch_allow patch_live)
open DeployService (Resident)
open ScalarMachine (Caller)
open WideStack (Stack sp put get)
open ShaSoft (Ring)
open NoritoProof (Bytes)
open DecoderRefinement (writeLE)
set_option maxRecDepth 24000
set_option maxHeartbeats 1000000

def ring (m : Process) (p : Nat) : Ring :=
  fun i => ChallengeStack.word (bytes m) (p+8*i.val)

def checked (m : Process) (q : Nat) (v : Bytes) : Option Process :=
  if allow m true q v.length then some (patch m q v) else none

private def zeros : Bytes := List.replicate 32 0

def clear (m : Process) (p : Nat) : Option Process := do
  let m ← checked m (p+96) zeros
  let m ← checked m (p+64) zeros
  let m ← checked m (p+32) zeros
  checked m p zeros

def reads (m : Process) (p t : Nat) : Bool :=
  let ok := fun i : Fin 16 => allow m false (p+8*i.val) 8
  if t > 15 then
    ok (ShaSoft.slot ((t+14)%2^32)) && ok (ShaSoft.slot ((t+9)%2^32)) && ok (ShaSoft.slot ((t+1)%2^64)) && ok (ShaSoft.slot t)
  else true

def update (m : Process) (p t : Nat) (w : UInt64) :=
  checked m (p+8*(ShaSoft.slot t).val) (writeLE 8 w.toNat)

variable {a : Caller} {b d : Stack} {s cache : Nat} {m : Process}

private theorem checked_eq (room : Space a s cache) (acc : Access a m)
    (live : Resident a s cache b m d) (q : Nat) (v : Bytes)
    (low : sp a-224 ≤ q) (high : q+v.length ≤ sp a-96) :
    ∃ t, checked m q v = some t ∧ Effect a s cache b m t (sp a-224) (sp a-96) ∧
      bytes t = put (bytes m) q v := by
  have lo : sp a-1696 ≤ q := by omega
  have hi : q+v.length ≤ sp a+641 := by omega
  have wr := acc true _ _ lo hi
  refine ⟨patch m q v,by rw [checked,wr]; rfl,
    ⟨⟨_,patch_live room live q v lo hi⟩,acc.same (patch_allow ..),?_⟩,DeployWide.patch_bytes wr⟩
  intro i h
  rw [patch,DeployPhysical.otherwise (by omega)]

private def wiped (b : Stack) (p : Nat) :=
  put (put (put (put b (p+96) zeros) (p+64) zeros) (p+32) zeros) p zeros

private theorem zeroByte (b : Stack) (p i : Nat) (lo : p ≤ i) (hi : i < p+128) :
    wiped b p i = 0 := by
  have hit (t : Stack) (q : Nat) (left : q ≤ i) (right : i < q+32) : put t q zeros i = 0 := by
    rw [put,DeployStrictExit.selected left,List.getElem?_eq_getElem (by simp only [zeros,List.length_replicate];omega)]
    simp only [zeros,List.getElem_replicate]; rfl
  unfold wiped
  by_cases h : i < p+32
  · exact hit _ _ lo h
  rw [WideStack.outside _ _ _ _ (by simp only [zeros,List.length_replicate]; omega)]
  by_cases k : i < p+64
  · exact hit _ _ (by omega) (by omega)
  rw [WideStack.outside _ _ _ _ (by simp only [zeros,List.length_replicate]; omega)]
  by_cases l : i < p+96
  · exact hit _ _ (by omega) (by omega)
  rw [WideStack.outside _ _ _ _ (by simp only [zeros,List.length_replicate]; omega)]
  exact hit _ _ (by omega) (by omega)

theorem clear_eq (room : Space a s cache) (acc : Access a m) (live : Resident a s cache b m d) :
    ∃ t, clear m (sp a-224) = some t ∧ Effect a s cache b m t (sp a-224) (sp a-96) ∧
      ring t (sp a-224) = fun _ => 0 := by
  have depth := room.low
  have len : zeros.length = 32 := rfl
  let p := sp a-224
  obtain ⟨m1,e1,h1,v1⟩ := checked_eq room acc live (p+96) zeros (by omega) (by omega)
  obtain ⟨_,l1⟩ := h1.live
  obtain ⟨m2,e2,h2,v2⟩ := checked_eq room h1.acc l1 (p+64) zeros (by omega) (by omega)
  obtain ⟨_,l2⟩ := h2.live
  obtain ⟨m3,e3,h3,v3⟩ := checked_eq room h2.acc l2 (p+32) zeros (by omega) (by omega)
  obtain ⟨_,l3⟩ := h3.live
  obtain ⟨m4,e4,h4,v4⟩ := checked_eq room h3.acc l3 p zeros (by omega) (by omega)
  refine ⟨m4,?_,h1.thenDo (h2.thenDo (h3.thenDo h4)),?_⟩
  · change clear m p = _
    simp only [clear,e1,e2,e3,e4,Option.bind_eq_bind,Option.bind_some]
  · funext i
    have z : get (bytes m4) (p+8*i.val) 8 = get (fun _ => 0) (p+8*i.val) 8 := by
      rw [v4,v3,v2,v1]
      apply List.map_congr_left
      intro j hj
      have := List.mem_range.mp hj
      exact zeroByte (bytes m) p _ (by omega) (by omega)
    change ChallengeStack.word (bytes m4) (p+8*i.val) = 0
    rw [ChallengeStack.word,z]
    rfl

theorem reads_eq (acc : Access a m) (t : Nat) : reads m (sp a-224) t = true := by
  have read (i : Fin 16) : allow m false (sp a-224+8*i.val) 8 = true :=
    acc false _ _ (by omega) (by omega)
  simp only [reads,read,Bool.and_true,ite_self]

private theorem ringPatch (b : Stack) (p t : Nat) (w : UInt64) (i : Fin 16) :
    ChallengeStack.word (put b (p+8*(ShaSoft.slot t).val) (writeLE 8 w.toNat)) (p+8*i.val) =
      if i = ShaSoft.slot t then w else ChallengeStack.word b (p+8*i.val) := by
  by_cases eq : i = ShaSoft.slot t
  · subst i
    rw [DeployStrictExit.selected rfl,ChallengeStack.word,AffineFrame.read _ _ _ _ (CompactFields.width ..),
      CompactFields.little_write 8 _ w.toNat_lt]
    simp
  · have diff : i.val ≠ (ShaSoft.slot t).val := fun h => eq (Fin.ext h)
    rw [DeployPhysical.otherwise eq,ChallengeStack.word,AffineFrame.apart _ _ _ _ _ (by rw [CompactFields.width]; omega)]
    rfl

theorem update_eq (room : Space a s cache) (acc : Access a m)
    (live : Resident a s cache b m d) (t : Nat) (w : UInt64) :
    ∃ n, update m (sp a-224) t w = some n ∧ Effect a s cache b m n (sp a-224) (sp a-96) ∧
      ring n (sp a-224) = ShaSoft.save (ring m (sp a-224)) t w := by
  have depth := room.low
  obtain ⟨n,ok,h,v⟩ := checked_eq room acc live (sp a-224+8*(ShaSoft.slot t).val) (writeLE 8 w.toNat)
    (by omega) (by rw [CompactFields.width]; omega)
  refine ⟨n,ok,h,?_⟩
  funext i
  unfold ring
  rw [v]
  exact ringPatch _ _ _ _ _

#print axioms clear_eq
#print axioms reads_eq
#print axioms update_eq
end Fastpq.Security.DeployCompress
