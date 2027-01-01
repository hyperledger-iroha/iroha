import FastpqPayloadMoveCode

/-! A successful sequence copies from the current stack at each
load. Collapse adjacent pieces in either issue order, using disjointness
of the 208-byte source and the destination 304 bytes higher. -/
namespace Fastpq.Security.PayloadNative.Copy
open WideStack (Stack get put)
set_option maxHeartbeats 650000
set_option maxRecDepth 16000

def piece (m : Stack) (p off n : Nat) : Stack :=
  put m (p+304+off) (get m (p+off) n)

def high (m : Stack) (p : Nat) : Stack :=
  piece (piece (piece m p 128 32) p 160 16) p 176 32

def moved (m : Stack) (p : Nat) : Stack :=
  let t := piece (piece (high m p) p 64 32) p 96 32
  piece (piece t p 0 32) p 32 32

private theorem point (m : Stack) (p off n i : Nat) :
    piece m p off n i =
      if p+304+off ≤ i ∧ i < p+304+off+n then m (i-304) else m i := by
  unfold piece
  split
  · next h =>
    have ok : i-(p+304+off) < (get m (p+off) n).length := by simp [WideStack.get];omega
    simp only [put,h.1,↓reduceIte,List.getElem?_eq_getElem ok,Option.getD_some]
    simp [WideStack.get]
    congr 1
    omega
  · apply WideStack.outside
    simp only [WideStack.get,List.length_map,List.length_range]
    omega

private theorem forward (m : Stack) (p o n k : Nat) (bound : n+k ≤ 208) :
    piece (piece m p o n) p (o+n) k = piece m p o (n+k) := by
  funext i
  simp only [point]
  split <;> split <;> split <;> first | rfl | omega

private theorem backward (m : Stack) (p o n k : Nat) :
    piece (piece m p (o+n) k) p o n = piece m p o (n+k) := by
  funext i
  simp only [point]
  split <;> split <;> split <;> first | rfl | omega

theorem combined (m : Stack) (p : Nat) :
    moved m p = put m (p+304) (get m p 208) := by
  unfold moved high
  rw [forward m p 128 32 16 (by decide),forward m p 128 48 32 (by decide),
    forward _ p 64 32 32 (by decide),backward m p 64 64 80,
    forward _ p 0 32 32 (by decide),backward m p 0 64 144]
  rfl

theorem copied (m : Stack) (p : Nat) : get (moved m p) (p+304) 208 = get m p 208 := by
  rw [combined]
  exact AffineFrame.read _ _ _ _ (by simp [WideStack.get])

theorem outside (m : Stack) (p i : Nat) (sep : i < p+304 ∨ p+512 ≤ i) :
    moved m p i = m i := by
  rw [combined]
  exact WideStack.outside _ _ _ _ (by simp [WideStack.get];omega)

theorem read (m : Stack) (p o n k len : Nat) (bound : k+len ≤ 208) :
    get (piece m p o n) (p+k) len = get m (p+k) len := by
  apply List.map_congr_left
  intro i hi
  exact WideStack.outside _ _ _ _ (Or.inl (by have := List.mem_range.mp hi;omega))

#print axioms combined
#print axioms copied
#print axioms outside
#print axioms read
end Fastpq.Security.PayloadNative.Copy
