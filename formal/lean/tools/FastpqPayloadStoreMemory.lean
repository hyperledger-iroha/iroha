import FastpqPayloadStoreCode

/-! The zeroing stores first prepare a temporary array in the local
frame. The successive vector transfers each load all four vectors
before storing any, with the last three stores in descending order. -/
namespace Fastpq.Security.PayloadNative.Store
open WideStack (Stack get put)
set_option maxHeartbeats 900000
set_option maxRecDepth 15000

def zap (m : Stack) (p n : Nat) := put m p (List.replicate n 0)
def clear (m : Stack) (p : Nat) :=
  zap (zap (zap (zap m (p+368) 32) (p+336) 32) (p+432) 32) (p+400) 32

def transfer (m : Stack) (src dst : Nat) :=
  let m' := put m dst (get m src 16)
  let m' := put m' (dst+48) (get m (src+48) 16)
  let m' := put m' (dst+32) (get m (src+32) 16)
  put m' (dst+16) (get m (src+16) 16)

def scrub (m : Stack) (p : Nat) :=
  let m' := transfer (clear m p) (p+336) (p+72)
  zap (transfer m' (p+400) (p+136)) (p+200) 1

def finish (m : Stack) (p : Nat) :=
  put (scrub m p) (p+720) (get m p 32)

private theorem zap_at (m : Stack) (p n i : Nat) :
    zap m p n i = if p ≤ i ∧ i < p+n then 0 else m i := by
  split
  · next h =>
    have ok : i-p < (List.replicate n (0 : UInt8)).length := by simp;omega
    simp only [zap,put,h.1,↓reduceIte,List.getElem?_eq_getElem ok,List.getElem_replicate,
      Option.getD_some]
  · exact WideStack.outside _ _ _ _ (by simp;omega)

private theorem cleared (m : Stack) (p i : Nat) :
    clear m p i = if p+336 ≤ i ∧ i < p+464 then 0 else m i := by
  simp only [clear,zap_at]
  split <;> try split
  all_goals repeat' first | rfl | omega | split

private theorem zero_read {m : Stack} {p : Nat} (s : Nat) (lo : p ≤ s) (hi : s+16 ≤ p+64)
    (zero : ∀ i, p ≤ i → i < p+64 → m i = 0) : get m s 16 = List.replicate 16 0 := by
  apply List.ext_getElem
  · simp [WideStack.get]
  · intro i a _
    simp only [WideStack.get,List.length_map,List.length_range] at a
    simp only [WideStack.get,List.getElem_map,List.getElem_range,List.getElem_replicate]
    exact zero _ (by omega) (by omega)

private theorem copied {m : Stack} {src : Nat} (dst : Nat)
    (zero : ∀ i, src ≤ i → i < src+64 → m i = 0) (i : Nat) :
    transfer m src dst i = if dst ≤ i ∧ i < dst+64 then 0 else m i := by
  have z (s : Nat) (lo : src ≤ s) (hi : s+16 ≤ src+64) := zero_read s lo hi zero
  unfold transfer
  rw [z src (by omega) (by omega), z (src+48) (by omega) (by omega),
      z (src+32) (by omega) (by omega), z (src+16) (by omega) (by omega)]
  change zap (zap (zap (zap m dst 16) (dst+48) 16) (dst+32) 16) (dst+16) 16 i = _
  simp only [zap_at]
  split <;> try split
  all_goals repeat' first | rfl | omega | split

theorem scrubbed (m : Stack) (p i : Nat) :
    scrub m p i = if (p+72 ≤ i ∧ i < p+201) ∨ (p+336 ≤ i ∧ i < p+464) then 0 else m i := by
  have f : ∀ j, p+336 ≤ j → j < p+336+64 → clear m p j = 0 := by
    intro j l h;rw [cleared];split <;> first | rfl | omega
  have g : ∀ j, p+400 ≤ j → j < p+400+64 →
      transfer (clear m p) (p+336) (p+72) j = 0 := by
    intro j l h
    rw [copied _ f,cleared]
    split <;> try split
    all_goals first | rfl | omega
  rw [scrub,zap_at,copied _ g,copied _ f,cleared]
  split <;> try split
  all_goals repeat' first | rfl | omega | split

theorem result_pair (m : Stack) (p : Nat) :
    get (scrub m p) p 16 ++ get (scrub m p) (p+16) 16 = get m p 32 := by
  have unchanged (s : Nat) (h : s+16 ≤ p+72) : get (scrub m p) s 16 = get m s 16 := by
    apply List.map_congr_left
    intro i hi
    have := List.mem_range.mp hi
    rw [scrubbed]
    split <;> first | omega | rfl
  rw [unchanged p (by omega), unchanged (p+16) (by omega)]
  rfl

theorem stored (m : Stack) (p : Nat) :
    get (finish m p) (p+720) 32 = get m p 32 :=
  AffineFrame.read _ _ _ _ (by simp [WideStack.get])

theorem outside (m : Stack) (p i : Nat)
    (a : i < p+72 ∨ p+201 ≤ i)
    (b : i < p+336 ∨ p+464 ≤ i)
    (c : i < p+720 ∨ p+752 ≤ i) : finish m p i = m i := by
  rw [finish,WideStack.outside _ _ _ _ (by simp [WideStack.get];omega),scrubbed]
  split <;> first | omega | rfl

theorem erased (m : Stack) (p i : Nat)
    (zone : (p+72 ≤ i ∧ i < p+201) ∨ (p+336 ≤ i ∧ i < p+464)) : finish m p i = 0 := by
  rw [finish,WideStack.outside _ _ _ _ (by simp [WideStack.get];omega),scrubbed]
  simp only [zone,↓reduceIte]

#print axioms scrubbed
#print axioms result_pair
#print axioms stored
#print axioms outside
#print axioms erased
end Fastpq.Security.PayloadNative.Store
