import FastpqDeployNormalCopyCode

/-! Byte effects of the stores in issue order. The first pair of
four-byte stores overlaps at digest byte 3. Each scratch copy overlaps
at digest byte 24. The final output writes those upper pieces in the
opposite order, followed by the remaining two bytes. -/
namespace Fastpq.Security.DeployFlow.Normal.Copy
open WideStack (Stack put get)
open DecoderRefinement (writeLE little)
set_option maxHeartbeats 900000
set_option maxRecDepth 16000

def low (m : Stack) (p : Nat) : Stack :=
  let t := put m (p+360) (get m (p+161) 4)
  put t (p+363) (get m (p+164) 4)

def pair (t m : Stack) (p q : Nat) : Stack :=
  let v := put t q (get m (p+170) 16)
  put v (q+15) (get m (p+185) 8)

def scratch (m : Stack) (p : Nat) : Stack :=
  pair (pair (low m p) m p (p+128)) m p (p+96)

def changed (m : Stack) (p : Nat) : Stack :=
  let u := put (scratch m p) (p+384) (get m (p+185) 8)
  let v := put u (p+369) (get m (p+170) 16)
  put v (p+367) (get m (p+168) 2)

def Away (p i : Nat) : Prop :=
  (i < p+96 ∨ p+119 ≤ i) ∧ (i < p+128 ∨ p+151 ≤ i) ∧ (i < p+360 ∨ p+392 ≤ i)

variable {m t : Stack} {p q i : Nat}

theorem stored (m : Stack) (p n : Nat) (small : n ≤ 8) :
    writeLE n (read m p n).toNat = get m p n := by
  have len : (get m p n).length = n := by simp [WideStack.get]
  have r := DeployTapeDigits.restore (get m p n)
  have b := DeployTapeDigits.bound (get m p n)
  rw [len] at r b
  have fit : little (get m p n) < 2^64 :=
    Nat.lt_of_lt_of_le b (show 256^n ≤ 256^8 from Nat.pow_le_pow_right (by decide) small)
  rw [read,GuardPowerBytes.repr fit,r]

theorem unaltered {a b n k : Nat} (safe : b+n ≤ a ∨ a+k ≤ b) :
    get (put t a (get m p k)) b n = get t b n := by
  apply List.map_congr_left
  intro j hj
  have := List.mem_range.mp hj
  apply WideStack.outside
  simp only [WideStack.get,List.length_map,List.length_range]
  omega

theorem outside (m : Stack) (p i : Nat) (away : Away p i) :
    changed m p i = m i := by
  unfold Away at away
  simp (disch := simp only [WideStack.get,List.length_map,List.length_range]; omega)
    only [changed,scratch,pair,low,WideStack.outside]

private theorem inside {a n : Nat} (lo : q ≤ i) (hi : i < q+n) :
    put t q (get m a n) i = m (a+(i-q)) := by
  have ok : i-q < (get m a n).length := by simp [WideStack.get]; omega
  simp only [put,lo,↓reduceIte,List.getElem?_eq_getElem ok,Option.getD_some]
  simp [WideStack.get]

theorem overlap (t m : Stack) (p q : Nat) {n : Nat} (le : n ≤ 23) :
    get (pair t m p q) q n = get m (p+170) n := by
  apply List.map_congr_left
  intro j hj
  have := List.mem_range.mp hj
  unfold pair
  by_cases h : j < 15
  · rw [WideStack.outside _ _ _ _ (Or.inl (by omega)),inside (by omega) (by omega)]
    congr 1
    omega
  · rw [inside (by omega) (by omega)]
    congr 1
    omega

theorem temporary (m : Stack) (p : Nat) :
    get (changed m p) (p+96) 23 = get m (p+170) 23 ∧
    get (changed m p) (p+128) 23 = get m (p+170) 23 := by
  unfold changed scratch
  constructor
  · rw [unaltered (by omega),unaltered (by omega),unaltered (by omega),overlap _ _ _ _ (by decide)]
  · rw [unaltered (by omega),unaltered (by omega),unaltered (by omega)]
    unfold pair
    rw [unaltered (by omega),unaltered (by omega)]
    exact overlap _ _ _ _ (by decide)

theorem copied (m : Stack) (p : Nat) :
    get (changed m p) (p+360) 32 = get m (p+161) 32 := by
  apply List.map_congr_left
  intro j hj
  have := List.mem_range.mp hj
  unfold changed
  by_cases a : 7 ≤ j ∧ j < 9
  · rw [inside (by omega) (by omega)]
    congr 1
    omega
  rw [WideStack.outside _ _ _ _ (by simp [WideStack.get];omega)]
  by_cases b : 9 ≤ j ∧ j < 25
  · rw [inside (by omega) (by omega)]
    congr 1
    omega
  rw [WideStack.outside _ _ _ _ (by simp [WideStack.get];omega)]
  by_cases c : 25 ≤ j
  · rw [inside (by omega) (by omega)]
    congr 1
    omega
  rw [WideStack.outside _ _ _ _ (Or.inl (by omega))]
  simp (disch := simp only [WideStack.get,List.length_map,List.length_range]; omega)
    only [scratch,pair,WideStack.outside]
  unfold low
  by_cases d : 3 ≤ j
  · rw [inside (by omega) (by omega)]
    congr 1
    omega
  rw [WideStack.outside _ _ _ _ (Or.inl (by omega)),inside (by omega) (by omega)]
  congr 1
  omega

#print axioms stored
#print axioms unaltered
#print axioms outside
#print axioms overlap
#print axioms temporary
#print axioms copied
end Fastpq.Security.DeployFlow.Normal.Copy
