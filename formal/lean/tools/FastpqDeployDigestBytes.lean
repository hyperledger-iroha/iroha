import FastpqDeployDigestInput

/-! Byte semantics for both return objects. The second inner vector
starts at byte 15, overlapping the last byte of the first vector.
Only the last scalar byte receives the marker bit. The second return
copies disjoint halves and changes the discriminant from 255 to 0. -/
namespace Fastpq.Security.DeployFlow.Digest
open WideStack (Stack get put)
open NoritoProof (Bytes)
open SourceAdmission (Hash)
set_option maxHeartbeats 750000
set_option maxRecDepth 16000

def inner (m : Stack) (p r d : Nat) (tag : UInt8) : Stack :=
  let last := m (p+31) ||| 1
  let t := put m (d+1) (get m p 16)
  let u := put t (d+16) (get t r 16)
  put (put u (d+32) [last]) d [tag]

def relay (m : Stack) (p d : Nat) : Stack :=
  let t := put m (d+1) (get m (p+1) 16)
  let u := put t (d+17) (get t (p+17) 16)
  put u d [0]

variable {m : Stack} {p d r : Nat} {tag : UInt8} {h : Hash}

theorem inner_out (i : Nat) (away : i < d ∨ d+33 ≤ i) : inner m p r d tag i = m i := by
  simp (disch := simp only [List.length_cons,List.length_nil,WideStack.get,List.length_map,List.length_range]; omega)
    only [inner,WideStack.outside]

theorem relay_out (i : Nat) (away : i < d ∨ d+33 ≤ i) : relay m p d i = m i := by
  simp (disch := simp only [List.length_cons,List.length_nil,WideStack.get,List.length_map,List.length_range]; omega)
    only [relay,WideStack.outside]

theorem inner_tag : inner m p r d tag d = tag := by simp [inner,put]
theorem relay_tag : relay m p d d = 0 := by simp [relay,put]

private theorem copied {a b i : Nat} (lo : b ≤ i) (hi : i < b+16) :
    put m b (get m a 16) i = m (a+(i-b)) := by
  have ok : i-b < (get m a 16).length := by simp [WideStack.get]; omega
  simp only [put,lo,↓reduceIte,List.getElem?_eq_getElem ok,Option.getD_some]
  simp [WideStack.get]

private theorem original (raw : get m p 32 = h.toList) (i : Nat) (hi : i < 32) :
    m (p+i) = h[i] := by
  have eq := congrArg (fun xs : Bytes => xs[i]?) raw
  have a : i < (get m p 32).length := by simpa [WideStack.get] using hi
  have b : i < h.toList.length := by simpa using hi
  simp only [List.getElem?_eq_getElem a,List.getElem?_eq_getElem b,Option.some.injEq] at eq
  simpa [WideStack.get] using eq

theorem marked (sep : p+32 ≤ d) (raw : get m p 32 = h.toList) :
    get (inner m p (p+15) d tag) (d+1) 32 = (HashWriter.mark h).toList := by
  apply List.ext_getElem
  · simp [WideStack.get]
  intro i lo _
  have hi : i < 32 := by simpa [WideStack.get] using lo
  simp only [WideStack.get,List.getElem_map,List.getElem_range,Vector.getElem_toList,HashWriter.mark,
    Vector.getElem_set]
  unfold inner
  rw [WideStack.outside _ _ _ _ (by simp)]
  by_cases e : 31 = i
  · subst i
    rw [show d+1+31 = d+32 by omega]
    simp [put,original raw 31 (by decide)]
  simp only [e,↓reduceIte]
  rw [WideStack.outside _ _ _ _ (by simp;omega)]
  by_cases low : i < 15
  · rw [WideStack.outside _ _ _ _ (Or.inl (by omega)),copied (by omega) (by omega),
      show d+1+i-(d+1) = i by omega,original raw i hi]
  · rw [copied (by omega) (by omega),WideStack.outside _ _ _ _ (Or.inl (by omega)),
      show p+15+(d+1+i-(d+16)) = p+i by omega,original raw i hi]

theorem relayed (sep : p+33 ≤ d) :
    get (relay m p d) (d+1) 32 = get m (p+1) 32 := by
  apply List.ext_getElem
  · simp [WideStack.get]
  intro i lo _
  have hi : i < 32 := by simpa [WideStack.get] using lo
  simp only [WideStack.get,List.getElem_map,List.getElem_range]
  unfold relay
  rw [WideStack.outside _ _ _ _ (by simp)]
  by_cases low : i < 16
  · rw [WideStack.outside _ _ _ _ (Or.inl (by omega)),copied (by omega) (by omega),
      show d+1+i-(d+1) = i by omega]
  · rw [copied (by omega) (by omega),WideStack.outside _ _ _ _ (Or.inl (by omega)),
      show p+17+(d+1+i-(d+17)) = p+1+i by omega]

#print axioms inner_out
#print axioms relay_out
#print axioms inner_tag
#print axioms relay_tag
#print axioms marked
#print axioms relayed
end Fastpq.Security.DeployFlow.Digest
