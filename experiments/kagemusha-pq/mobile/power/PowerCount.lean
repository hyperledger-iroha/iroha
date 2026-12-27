import FourPowers
import PowerFold

/-!
Finite counts for a fixed table, one fresh coefficient challenge and
independent field coordinates for the equality weights. All statements
precede challenge rejection. No knowledge, commitment or Fiat–Shamir claim.
-/
namespace PowerCount
open Setup Lean.Grind RankTwo.Transpose.DegreeCount FourPowers
open scoped Classical

structure Slot (K : Type) where
  x : K
  u : K
  v : K
  w : K
  z : K

variable {K : Type} [Field K]

def row (e t : K) (s : Slot K) := residual e t s.x s.u s.v s.w s.z

def legal (s : Slot K) := valid s.x s.u s.v s.w s.z

def table (n : Nat) (f : Bits n → Slot K) (t : K) : Table K n :=
  fun i => row 1 t (f i)

theorem weighted (n : Nat) (f : Bits n → Slot K) (t : K) (r : Vec K n) :
    total n (fun i => row (chi n r i) t (f i)) = mle n (table n f t) r := by
  unfold mle dot table row
  congr 1
  funext i
  rw [expansion,expansion]
  grind

/-- The paired rows can implement either ordering via the assignment f.
    At an inactive position, a free pad may be placed in the first factor
    provided that the second factor and aggregate output are both zero. -/
theorem paired (n : Nat) (f : Bits (n+1) → Slot K) (t : K) (r : Vec K (n+1))
    (u v : PowerFold.Lanes K 1 n) (z : Table K n)
    (link : ∀ j,
      u (false,()) j * v (false,()) j + u (true,()) j * v (true,()) j - z j =
      row (chi (n+1) r (false,j)) t (f (false,j)) +
      row (chi (n+1) r (true,j)) t (f (true,j))) :
    PowerFold.value 1 n u v z = mle (n+1) (table (n+1) f t) r := by
  rw [← weighted]
  unfold PowerFold.value
  simp only [total,dot]
  rw [← total_add,← total_sub,← total_add]
  exact congrArg (total n) (funext link)

variable (d : Alphabet K)

noncomputable def matchesOn (n : Nat) (f : Bits n → Slot K) : Nat :=
  RoundCount.over (fun t => zerosOn d n (table n f t)) d.elems

omit [Field K] in
private theorem over (l : List K) (g : K → Nat) (p : K → Bool) (a b c : Nat)
    (h : ∀ t, g t * c ≤ a + (if p t then 1 else 0) * b) :
    RoundCount.over g l * c ≤ l.length * a + l.countP p * b := by
  induction l with
  | nil => simp [RoundCount.over]
  | cons x xs ih =>
    rw [RoundCount.over,List.length_cons,List.countP_cons,Nat.add_mul,
        Nat.succ_mul,Nat.add_mul]
    have := h x
    omega

theorem batch (odd : (2:K) ≠ 0) (n : Nat) (f : Bits n → Slot K)
    (i : Bits n) (bad : ¬ legal (f i)) :
    matchesOn d n f * q d ≤ (n+5) * q d ^ (n+1) := by
  let g := fun t => zerosOn d n (table n f t)
  let p := fun t => decide (table n f t i = 0)
  have few : d.elems.countP p ≤ 5 := five odd 1 (f i).x (f i).u (f i).v
    (f i).w (f i).z (by grind) bad _ d.once
  have h (t : K) : g t * q d ≤ n * q d^n +
      (if p t then 1 else 0) * q d^(n+1) := by
    by_cases ok : table n f t i = 0
    · simp only [p,ok,decide_true,if_true,Nat.one_mul]
      have hh : g t ≤ q d ^ n := by
        rw [← grid_size]
        exact List.countP_le_length
      rw [Nat.pow_succ]
      exact Nat.le_trans (Nat.mul_le_mul_right _ hh) (Nat.le_add_left _ _)
    · simp only [p,decide_eq_true_eq,ok,if_false,Nat.zero_mul,Nat.add_zero]
      exact multilinear d n (table n f t) i ok
  refine Nat.le_trans (over d.elems g p _ _ _ h) ?_
  rw [Nat.add_mul, Nat.pow_succ]
  apply Nat.add_le_add
  · change q d * (n * q d ^ n) ≤ _
    rw [Nat.mul_comm (q d),Nat.mul_assoc]
    exact Nat.le_refl _
  · exact Nat.mul_le_mul_right _ few

theorem allAddresses (odd : (2:K) ≠ 0) (f : Bits 34 → Slot K)
    (i : Bits 34) (bad : ¬ legal (f i)) :
    matchesOn d 34 f * q d ≤ 39 * q d ^ 35 :=
  batch d odd 34 f i bad

omit [Field K] in
private theorem single (s : List K) (nd : s.Nodup) (p : K → Bool)
    (uniq : ∀ x y, p x → p y → x=y) : s.countP p ≤ 1 := by
  induction s with
  | nil => simp
  | cons x s ih =>
    obtain ⟨hx,tail⟩ := List.nodup_cons.mp nd
    rw [List.countP_cons]
    by_cases h : p x
    · have z : s.countP p = 0 := List.countP_eq_zero.mpr (by
        intro y hy py
        exact hx ((uniq y x py h) ▸ hy))
      rw [z,if_pos h]; decide
    · rw [if_neg h,Nat.add_zero]
      exact ih tail

noncomputable def terminal (x y r s u v z m w : K) : Nat :=
  RoundCount.over (fun a => d.elems.countP
    (fun b => decide (PowerFold.lin x y r s u v z a b m = w))) d.elems

/-- At most q of q² pairs of independent final weights retain inconsistent
    linearized data. All the other values precede those two weights. -/
theorem gamma (x y r s u v z m w : K)
    (bad : ¬ (r = x ∧ s = y ∧ w = r*u + s*v - z + m)) :
    terminal d x y r s u v z m w ≤ q d := by
  let p := fun a b => decide (PowerFold.lin x y r s u v z a b m = w)
  let g := fun a => d.elems.countP (p a)
  by_cases cy : s = y
  · let hit := fun a => p a 0
    have once : d.elems.countP hit ≤ 1 := by
      apply single _ d.once
      intro a b ha hb
      have ea := _root_.of_decide_eq_true ha
      have eb := _root_.of_decide_eq_true hb
      unfold PowerFold.lin at ea eb
      by_cases same : r=x
      · grind
      · have inv := Field.mul_inv_cancel (show r-x ≠ 0 by grind)
        grind
    have each (a : K) : g a * 1 ≤ 0 + (if hit a then 1 else 0) * q d := by
      by_cases ha : hit a
      · rw [Nat.mul_one,if_pos ha,Nat.one_mul,Nat.zero_add]
        exact List.countP_le_length
      · have empty : g a = 0 := List.countP_eq_zero.mpr (by
          intro b _ hb
          have e := _root_.of_decide_eq_true hb
          apply ha
          apply _root_.decide_eq_true
          unfold PowerFold.lin at e ⊢
          grind)
        rw [empty,Nat.zero_mul]; exact Nat.zero_le _
    have h := over d.elems g hit _ _ _ each
    rw [Nat.mul_one,Nat.mul_zero,Nat.zero_add] at h
    have mul := Nat.mul_le_mul_right (q d) once
    rw [Nat.one_mul] at mul
    exact Nat.le_trans h mul
  · have each (a : K) : g a * 1 ≤ 1 + (if false then 1 else 0) * 0 := by
      simp only [Nat.mul_one,Nat.mul_zero,Nat.add_zero]
      apply single _ d.once
      intro b c hb hc
      have eb := _root_.of_decide_eq_true hb
      have ec := _root_.of_decide_eq_true hc
      unfold PowerFold.lin at eb ec
      have inv := Field.mul_inv_cancel (show s-y ≠ 0 by grind)
      grind
    have h := over d.elems g (fun _ => false) _ _ _ each
    rw [Nat.mul_one,Nat.mul_zero,Nat.add_zero,Nat.mul_one] at h
    exact h

#print axioms gamma
#print axioms weighted
#print axioms paired
#print axioms batch
#print axioms allAddresses
end PowerCount
