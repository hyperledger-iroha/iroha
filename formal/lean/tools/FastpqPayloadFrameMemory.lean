import FastpqPayloadFrameCode

/-! The 208-byte move goes from F+816 down to F. Loads observe the
earlier stores. The gap between the move and the three saved pairs is
not written. -/
namespace Fastpq.Security.PayloadNative.Frame
open WideStack (Stack get put)
open GuardSave (Bank)
open ReturnSave (store)
open DeployFlow.Digest (load)
set_option maxHeartbeats 850000
set_option maxRecDepth 18000

def save (m : Stack) (f : Nat) (r : Bank) : Stack :=
  let t := store m (f+464) (r 28,r 27)
  let t := store t (f+480) (r 20,r 19)
  store t (f+496) (r 29,r 30)

def piece (m : Stack) (f o n : Nat) : Stack :=
  put m (f+o) (get m (f+816+o) n)

def top (m : Stack) (f : Nat) : Stack :=
  piece (piece (piece m f 128 32) f 160 16) f 176 32

def moved (m : Stack) (f : Nat) : Stack :=
  let t := piece (piece (top m f) f 64 32) f 96 32
  piece (piece t f 0 32) f 32 32

def after (m : Stack) (f : Nat) (r : Bank) := moved (save m f r) f

private theorem point (m : Stack) (f off n i : Nat) :
    piece m f off n i =
      if f+off ≤ i ∧ i < f+off+n then m (i+816) else m i := by
  unfold piece
  split
  · next h =>
    have good : i-(f+off) < (get m (f+816+off) n).length := by simp [WideStack.get];omega
    simp only [put,h.1,↓reduceIte,List.getElem?_eq_getElem good,Option.getD_some]
    simp [WideStack.get]
    congr 1
    omega
  · apply WideStack.outside
    simp only [WideStack.get,List.length_map,List.length_range]
    omega

private theorem forward (m : Stack) (f o n k : Nat) :
    piece (piece m f o n) f (o+n) k = piece m f o (n+k) := by
  funext i
  simp only [point]
  split <;> split <;> split <;> first | rfl | omega

private theorem backward (m : Stack) (f o n k : Nat) (bound : n+k ≤ 208) :
    piece (piece m f (o+n) k) f o n = piece m f o (n+k) := by
  funext i
  simp only [point]
  split <;> split <;> split <;> first | rfl | omega

theorem combined (m : Stack) (f : Nat) :
    moved m f = put m f (get m (f+816) 208) := by
  unfold moved top
  rw [forward m f 128 32 16,forward m f 128 48 32,
    forward _ f 64 32 32,backward m f 64 64 80 (by decide),
    forward _ f 0 32 32,backward m f 0 64 144 (by decide)]
  rfl

theorem read (m : Stack) (f o n k len : Nat) (bound : o+n ≤ 208) :
    get (piece m f o n) (f+816+k) len = get m (f+816+k) len := by
  apply List.map_congr_left
  intro i _
  apply WideStack.outside
  simp only [WideStack.get,List.length_map,List.length_range]
  omega

private theorem save_out (m : Stack) (f : Nat) (r : Bank) (i : Nat)
    (apart : i < f+464 ∨ f+512 ≤ i) : save m f r i = m i := by
  simp (disch := simp only [CompactFields.width];omega) only
    [save,ReturnSave.store,ChallengeStack.pair,WideStack.outside]

theorem copied (m : Stack) (f : Nat) (r : Bank) :
    get (after m f r) f 208 = get m (f+816) 208 := by
  rw [after,combined,AffineFrame.read _ _ _ _ (by simp [WideStack.get])]
  apply List.map_congr_left
  intro i _
  exact save_out _ _ _ _ (Or.inr (by omega))

theorem outside (m : Stack) (f : Nat) (r : Bank) (i : Nat)
    (sep : i < f ∨ (f+208 ≤ i ∧ i < f+464) ∨ f+512 ≤ i) :
    after m f r i = m i := by
  rw [after,combined,WideStack.outside _ _ _ _ (by simp [WideStack.get];omega)]
  exact save_out _ _ _ _ (by omega)

structure Saved (m : Stack) (f : Nat) (r : Bank) : Prop where
  x28 : load m (f+464) = r 28
  x27 : load m (f+472) = r 27
  x20 : load m (f+480) = r 20
  x19 : load m (f+488) = r 19
  x29 : load m (f+496) = r 29
  x30 : load m (f+504) = r 30

private theorem words {m : Stack} {p : Nat} {x y : UInt64}
    (eq : ReturnSave.load m p = (x,y)) : load m p = x ∧ load m (p+8) = y :=
  ⟨congrArg Prod.fst eq,congrArg Prod.snd eq⟩

theorem saved (m : Stack) (f : Nat) (r : Bank) : Saved (after m f r) f r := by
  have eq (n : Nat) (lo : 464 ≤ n) :
      ReturnSave.load (after m f r) (f+n) = ReturnSave.load (save m f r) (f+n) := by
    rw [after,combined]
    simp (disch := simp only [WideStack.get,List.length_map,List.length_range];omega)
      only [ReturnSave.load,ChallengeStack.word,AffineFrame.apart]
  have a := eq 464 (by decide)
  have b := eq 480 (by decide)
  have c := eq 496 (by decide)
  simp (disch := omega) only [save,ReturnSave.disjoint,ReturnSave.stored] at a b c
  have i := words a
  have j := words b
  have k := words c
  exact ⟨i.1,i.2,j.1,j.2,k.1,k.2⟩

#print axioms combined
#print axioms read
#print axioms copied
#print axioms outside
#print axioms saved
end Fastpq.Security.PayloadNative.Frame
