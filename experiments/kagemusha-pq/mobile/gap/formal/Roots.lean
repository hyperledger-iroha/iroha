import Gap

/-!
A field polynomial below degree d whose value vanishes at d distinct points
has every coefficient equal to zero. The two-draw count is conditional on the
same polynomial being fixed for all draws. A second domain may depend on the
first point.
-/
namespace Gap
open Lean.Grind
variable {E : Type} [Field E]

def line (u : E) : Nat → E → Polynomial E
  | 0, _ => []
  | k+1, a => (k,a) :: line u k (a*u)

def divided (p : Polynomial E) (u : E) := p.flatMap fun t => line u t.1 t.2

theorem below_line (u a : E) (k : Nat) : below (line u k a) k := by
  induction k generalizing a with
  | zero => simp [below,line]
  | succ k ih =>
    intro t ht
    rw [line,List.mem_cons] at ht
    rcases ht with rfl | h
    · exact Nat.lt_succ_self k
    · exact Nat.lt_succ_of_lt (ih _ t h)

theorem below_divided (u : E) {p : Polynomial E} {d : Nat} (h : below p (d+1)) :
    below (divided p u) d := by
  intro t ht
  obtain ⟨a,ha,ht'⟩ := List.mem_flatMap.mp ht
  exact Nat.lt_of_lt_of_le (below_line u a.2 a.1 t ht') (Nat.le_of_lt_succ (h a ha))

theorem line_ev (u z a : E) (k : Nat) :
    a*z^k - a*u^k = (z-u) * ev (line u k a) z := by
  induction k generalizing a with
  | zero => simp only [line,ev]; grind
  | succ k ih =>
    rw [line,ev,Semiring.pow_succ,Semiring.pow_succ]
    have := ih (a*u)
    grind

theorem divided_ev (p : Polynomial E) (u z : E) :
    ev p z - ev p u = (z-u) * ev (divided p u) z := by
  induction p with
  | nil => simp only [divided,List.flatMap_nil,ev]; grind
  | cons t ts ih =>
    simp only [divided,List.flatMap_cons,ev] at *
    rw [ev_append]
    have := line_ev u z t.2 t.1
    grind

theorem line_coeff (u a : E) (k j : Nat) :
    (if k=j then a else 0) =
      (if j=0 then a*u^k else coeff (line u k a) (j-1)) - u*coeff (line u k a) j := by
  induction k generalizing a with
  | zero =>
    rw [line,Semiring.pow_zero]
    simp only [coeff]
    by_cases h : j=0
    · subst j; simp; grind
    · rw [if_neg (Ne.symm h),if_neg h]; grind
  | succ k ih =>
    have h := ih (a*u)
    rw [line,Semiring.pow_succ,coeff,coeff]
    by_cases hj : j=0
    · subst j
      simp only [if_true,Nat.succ_ne_zero,if_false] at h ⊢
      grind
    · rw [if_neg hj] at h ⊢
      by_cases hk : k+1=j
      · rw [if_pos hk,if_pos (by omega)]
        grind
      · rw [if_neg hk,if_neg (by omega)]
        grind

theorem divided_coeff (p : Polynomial E) (u : E) (j : Nat) :
    coeff p j = (if j=0 then ev p u else coeff (divided p u) (j-1)) -
      u*coeff (divided p u) j := by
  induction p with
  | nil => simp only [divided,List.flatMap_nil,ev,coeff]; grind
  | cons t ts ih =>
    simp only [divided,List.flatMap_cons,ev,coeff] at *
    rw [coeff_append,coeff_append]
    have := line_coeff u t.2 t.1 j
    split <;> grind

theorem cancel_product {a b : E} (ha : a ≠ 0) (h : a*b = 0) : b = 0 := by
  have := Field.mul_inv_cancel ha
  grind

theorem vanish {d : Nat} {p : Polynomial E} {xs : List E}
    (hp : below p d) (hd : d ≤ xs.length) (hn : xs.Nodup)
    (hx : ∀ z ∈ xs, ev p z = 0) : ∀ j, coeff p j = 0 := by
  induction d generalizing p xs with
  | zero => exact fun j => coeff_absent (below_mono hp (Nat.zero_le j))
  | succ d ih =>
    cases xs with
    | nil => simp at hd
    | cons u us =>
      rw [List.nodup_cons] at hn
      have hu : ev p u = 0 := hx u (by simp)
      have hv : ∀ z ∈ us, ev (divided p u) z = 0 := by
        intro z hz
        have hz' : z ≠ u := by
          intro e
          subst z
          exact hn.1 hz
        have hz0 := hx z (List.mem_cons_of_mem _ hz)
        apply cancel_product (show z-u ≠ 0 by grind)
        rw [←divided_ev,hz0,hu]
        grind
      have h := ih (below_divided u hp) (by simpa using hd) hn.2 hv
      intro j
      rw [divided_coeff p u j,h,h,hu]
      grind

theorem roots_bound {d : Nat} {p : Polynomial E} {j : Nat} {xs : List E}
    (hp : below p (d+1)) (hj : coeff p j ≠ 0)
    (hn : xs.Nodup) (hx : ∀ z ∈ xs, ev p z = 0) : xs.length ≤ d := by
  apply Nat.le_of_not_lt
  exact fun h => hj (vanish hp h hn hx j)

def pairs (xs : List E) (ys : E → List E) := xs.flatMap fun x => (ys x).map fun y => (x,y)

omit [Field E] in
theorem pair_count {xs : List E} {ys : E → List E} {d : Nat}
    (h : ∀ x ∈ xs, (ys x).length ≤ d) : (pairs xs ys).length ≤ xs.length * d := by
  induction xs with
  | nil => simp [pairs]
  | cons x xs ih =>
    have hh := h x (by simp)
    have ht := ih (fun t h' => h t (List.mem_cons_of_mem _ h'))
    simp only [pairs,List.flatMap_cons,List.length_append,List.length_map,List.length_cons,
      Nat.succ_mul] at ht ⊢
    omega

/-- First and second lists consist of accepted points for a fixed residual.
The second domain can omit additional points such as a conjugate. -/
theorem two_tests {d : Nat} {p : Polynomial E} {j : Nat}
    {xs : List E} {ys : E → List E} (hp : below p (d+1)) (hj : coeff p j ≠ 0)
    (hn : xs.Nodup) (hx : ∀ z ∈ xs, ev p z = 0)
    (hs : ∀ x ∈ xs, x ∉ ys x ∧ (ys x).Nodup ∧ ∀ y ∈ ys x, ev p y = 0) :
    (pairs xs ys).length ≤ d * (d-1) := by
  have h : ∀ x ∈ xs, (ys x).length ≤ d-1 := by
    intro x xt
    obtain ⟨h1,h2,h3⟩ := hs x xt
    have hn' : (x :: ys x).Nodup := List.nodup_cons.mpr ⟨h1,h2⟩
    have hx' : ∀ z ∈ x :: ys x, ev p z = 0 := by
      intro z hz
      rcases List.mem_cons.mp hz with rfl|hz'
      · exact hx z xt
      · exact h3 z hz'
    have := roots_bound hp hj hn' hx'
    rw [List.length_cons] at this
    omega
  exact Nat.le_trans (pair_count h) (Nat.mul_le_mul_right _ (roots_bound hp hj hn hx))

def passes (p x q w : Nat → E) (n : Nat) (a b : Polynomial E) (y z : E) :=
  ev (padded p x q n) z * ev (weights w n) z =
    ev a z + z^(n+3)*y + z^(n+3+1)*ev b z

theorem wrong_two_tests (p x q w : Nat → E) (n : Nat) (a b : Polynomial E) (y : E)
    (ha : below a (n+3)) (hb : below b (n+3)) (hy : y ≠ dot x w n)
    (xs : List E) (ys : E → List E) (hn : xs.Nodup)
    (hx : ∀ z ∈ xs, passes p x q w n a b y z)
    (hs : ∀ u ∈ xs, u ∉ ys u ∧ (ys u).Nodup ∧ ∀ v ∈ ys u, passes p x q w n a b y v) :
    (pairs xs ys).length ≤ 2*(n+3) * (2*(n+3)-1) := by
  obtain ⟨hd,hc⟩ := bad_claim p x q w n a b y ha hb hy
  have hz (z : E) (h : passes p x q w n a b y z) :
      ev (residual p x q w n a b y) z = 0 := by
    unfold passes at h
    rw [eval_residual,h]
    grind
  apply two_tests hd hc hn (fun z h => hz z (hx z h))
  intro u hu
  obtain ⟨h1,h2,h3⟩ := hs u hu
  exact ⟨h1,h2,fun v hv => hz v (h3 v hv)⟩

end Gap
