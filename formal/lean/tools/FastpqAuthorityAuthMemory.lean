import FastpqAuthorityAuthCode

/-! The selected input is first copied through the two temporary vectors
at SP+160, then packed with its tag and last word. The helper returns
another tagged object at SP+360. The witness call reads at SP+8 again. -/
namespace Fastpq.Security.AuthorityNative.Auth
open WideStack (Stack get put)
open DeployFlow.Digest (load)
open DecoderRefinement (writeLE)
open AffineFrame (apart)
set_option maxHeartbeats 850000
set_option maxRecDepth 16000

def scratch (m : Stack) (p : Nat) : Stack :=
  put (put m (p+160) (get m (p+264) 16)) (p+176) (get m (p+280) 16)

def packed (m : Stack) (p : Nat) : Stack :=
  let t := put (put m (p+8) (get m (p+160) 16)) (p+24) (get m (p+176) 16)
  put (put t p (writeLE 8 2)) (p+40) (writeLE 8 (load m (p+296)).toNat)

def produced (m : Stack) (p : Nat) : Stack :=
  let t := put (put m (p+360) (writeLE 8 2)) (p+368) (writeLE 8 (load m (p+8)).toNat)
  put (put t (p+376) (writeLE 8 (load m (p+16)).toNat)) (p+384) [m (p+24)]

def Quiet (m t : Stack) (p : Nat) := ∀ i, i < p ∨ p+416 ≤ i → t i = m i

theorem scratchOut (m : Stack) (p : Nat) : Quiet m (scratch m p) p := by
  intro i h
  simp (disch := simp only [WideStack.get,List.length_map,List.length_range];omega)
    only [scratch,WideStack.outside]

theorem packedOut (m : Stack) (p : Nat) : Quiet m (packed (scratch m p) p) p := by
  intro i h
  simp (disch := simp only [WideStack.get,List.length_map,List.length_range,CompactFields.width];omega)
    only [packed,WideStack.outside]
  exact scratchOut m p i h

theorem producedOut (m : Stack) (p : Nat) (i : Nat) (h : i < p+360 ∨ p+385 ≤ i) :
    produced m p i = m i := by
  simp (disch := simp only [CompactFields.width,List.length_cons,List.length_nil];omega)
    only [produced,WideStack.outside]

private theorem tagLoad (m : Stack) (p : Nat) : load (put m p (writeLE 8 2)) p = 2 := by
  rw [load,AffineFrame.read _ _ _ _ (CompactFields.width ..),CompactFields.little_write _ _
    (by decide : 2 < 256^8)]
  rfl

theorem packedTag (m : Stack) (p : Nat) : load (packed m p) p = 2 := by
  unfold packed load
  rw [apart _ _ _ _ _ (Or.inl (by omega))]
  exact tagLoad _ _

theorem producedTag (m : Stack) (p : Nat) : load (produced m p) (p+360) = 2 := by
  unfold produced load
  rw [apart _ _ _ _ _ (Or.inl (by omega)),apart _ _ _ _ _ (Or.inl (by omega)),
    apart _ _ _ _ _ (Or.inl (by omega))]
  exact tagLoad _ _

private theorem vectors (m : Stack) (p : Nat) :
    let t := packed (scratch m p) p
    get t (p+8) 16 = get m (p+264) 16 ∧ get t (p+24) 16 = get m (p+280) 16 := by
  have len (u : Stack) (q : Nat) : (get u q 16).length = 16 := by simp [WideStack.get]
  dsimp only [packed,scratch]
  constructor <;>
    simp (disch := simp only [len,CompactFields.width];omega)
      only [apart,AffineFrame.read _ _ _ _ (len _ _)]

private theorem same {m t : Stack} {p q i : Nat}
    (eq : get t q 16 = get m p 16) (lt : i < 16) : t (q+i) = m (p+i) := by
  have e := congrArg (fun v => v[i]?) eq
  simp only [DeployWire.byteAt lt,Option.some.injEq] at e
  exact e

structure Inputs (m t : Stack) (p : Nat) : Prop where
  x0 : t (p+24) = m (p+280)
  x1 : load t (p+8) = load m (p+264)
  x2 : load t (p+16) = load m (p+272)

theorem packedInputs (m : Stack) (p : Nat) : Inputs m (packed (scratch m p) p) p := by
  obtain ⟨a,b⟩ := vectors m p
  refine ⟨same b (i:=0) (by decide),?_,?_⟩
  · have eq : get (packed (scratch m p) p) (p+8) 8 = get m (p+264) 8 := by
      apply List.map_congr_left
      intro i hi
      exact same a (by have := List.mem_range.mp hi;omega)
    rw [load,load,eq]
  · have eq : get (packed (scratch m p) p) (p+16) 8 = get m (p+272) 8 := by
      apply List.map_congr_left
      intro i hi
      have e := same a (i:=8+i) (by have := List.mem_range.mp hi;omega)
      rw [← Nat.add_assoc,← Nat.add_assoc] at e
      exact e
    rw [load,load,eq]

theorem Inputs.after {m t : Stack} {p : Nat} (x : Inputs m t p) :
    Inputs m (produced t p) p := by
  have eq (off : Nat) (h : off ≤ 16) : load (produced t p) (p+off) = load t (p+off) := by
    unfold load
    rw [PayloadNative.read (p:=p+off) (n:=8) (fun i _ hi => producedOut t p i (by omega))]
  exact ⟨(producedOut t p _ (by omega)).trans x.x0,
    (eq 8 (by decide)).trans x.x1,(eq 16 (by decide)).trans x.x2⟩

#print axioms scratchOut
#print axioms packedOut
#print axioms producedOut
#print axioms packedTag
#print axioms producedTag
#print axioms packedInputs
#print axioms Inputs.after
end Fastpq.Security.AuthorityNative.Auth
