import MiddleFold

/-!
Coefficientwise uniqueness of the two masked vectors. A test set here
means an entire determining set for fixed polynomials, not a handful
of points from a transcript. No claim about authentication follows.
-/
namespace Gap.MiddleFold
open Lean.Grind
variable {E : Type} [Field E]

private theorem shiftedCoeff (p : Polynomial E) (s j : Nat) :
    coeff (shift s p) (s+j) = coeff p j := by
  induction p with
  | nil => rfl
  | cons a p ih =>
    simp only [shift,List.map_cons,coeff,Nat.add_left_cancel_iff] at *
    rw [ih]

/-- The low part, pivot, and shifted high part have disjoint supports.
    Equality is coefficientwise because monomial lists may contain
    repeated exponents. -/
theorem disjoint (n : Nat) (u v a b : Polynomial E) (y z : E)
    (hu : below u n) (ha : below a n)
    (eq : ∀ j, coeff (assemble u v n y) j = coeff (assemble a b n z) j) :
    y = z ∧ (∀ j, coeff u j = coeff a j) ∧ (∀ j, coeff v j = coeff b j) := by
  refine ⟨?_,?_,?_⟩
  · have h := eq n
    simp only [assemble,coeff_append,coeff_shift (Nat.lt_succ_self n),
      coeff_absent hu,coeff_absent ha,coeff,if_true] at h
    grind
  · intro j
    by_cases hj : j < n
    · have h := eq j
      simp only [assemble,coeff_append,coeff_shift (Nat.lt_succ_of_lt hj),coeff,
        if_neg (Nat.ne_of_gt hj)] at h
      grind
    · rw [coeff_absent (below_mono hu (Nat.le_of_not_lt hj)),
        coeff_absent (below_mono ha (Nat.le_of_not_lt hj))]
  · intro j
    have h := eq (n+1+j)
    have ne : n ≠ n+1+j := by omega
    have le : n ≤ n+1+j := by omega
    simp only [assemble,coeff_append,shiftedCoeff,coeff_absent (below_mono hu le),
      coeff_absent (below_mono ha le),coeff,if_neg ne] at h
    grind

/-- A common high length k needs n+1+k points. Both vectors and both
    pivots are fixed independently of which point is being checked. -/
theorem unique (n k : Nat) (u v a b : Polynomial E) (y z : E)
    (hu : below u n) (hv : below v k) (ha : below a n) (hb : below b k)
    (xs : List E) (distinct : xs.Nodup) (enough : n+1+k ≤ xs.length)
    (agree : ∀ t ∈ xs, ev (assemble u v n y) t = ev (assemble a b n z) t) :
    y = z ∧ (∀ j, coeff u j = coeff a j) ∧ (∀ j, coeff v j = coeff b j) := by
  have bound (p q : Polynomial E) (c : E) (hp : below p n) (hq : below q k) :
      below (assemble p q n c) (n+1+k) :=
    below_append (below_append (below_mono hp (by omega)) (by simp [below]; omega))
      (below_shift hq (by omega))
  have negBound : below (neg (assemble a b n z)) (n+1+k) := by
    intro t ht
    obtain ⟨s,hs,rfl⟩ := List.mem_map.mp ht
    exact bound a b z ha hb s hs
  have zero : ∀ t ∈ xs, ev (assemble u v n y ++ neg (assemble a b n z)) t = 0 := by
    intro t ht
    rw [ev_append,ev_neg,agree t ht]
    grind
  have all := vanish (below_append (bound u v y hu hv) negBound) enough distinct zero
  apply disjoint n u v a b y z hu ha
  intro j
  have h := all j
  rw [coeff_append,coeff_neg] at h
  grind

private theorem passes_agree (x w l h : Nat → E) (n : Nat) (u v a b : Polynomial E)
    (y z t : E) (one : Direct.passes l x h w n u v y t)
    (two : Direct.passes l x h w n a b z t) :
    ev (assemble u v n y) t = ev (assemble a b n z) t := by
  unfold Direct.passes at one two
  simp only [assemble,ev_append,ev_shift,ev]
  grind

theorem direct_high (x w : Nat → E) (n : Nat) :
    below (high (Direct.body x w n) n) (n-1) := by
  intro t ht
  obtain ⟨s,hs,rfl⟩ := List.mem_map.mp ht
  have gt : n < s.1 := of_decide_eq_true (List.mem_filter.mp hs).2
  have := Direct.body_degree x w n s (List.mem_filter.mp hs).1
  dsimp
  omega

/-- Any pair of proposed length n vectors passing all tests on 2n+1
    distinct points coincides coefficientwise with the direct split.
    The top coefficient of the high vector is forced to zero when
    n > 4, even though the allowed high length was n. -/
theorem direct_unique (x w l h : Nat → E) (n : Nat) (u v : Polynomial E) (y : E)
    (hn : 4 < n) (hu : below u n) (hv : below v n)
    (xs : List E) (distinct : xs.Nodup) (enough : 2*n+1 ≤ xs.length)
    (pass : ∀ t ∈ xs, Direct.passes l x h w n u v y t) :
    y = dot x w n ∧
    (∀ j, coeff u j = coeff (Direct.left l x w n) j) ∧
    (∀ j, coeff v j = coeff (Direct.right h x w n) j) ∧ coeff v (n-1) = 0 := by
  obtain ⟨ha,hb,honest⟩ := Direct.honest l x h w n (Nat.le_of_lt hn)
  obtain ⟨hy,lo,hi⟩ := unique n n _ _ _ _ y _ hu hv ha hb xs distinct (by omega)
    (fun t ht => passes_agree _ _ _ _ _ _ _ _ _ _ _ _ (pass t ht) (honest t))
  refine ⟨hy,lo,hi,?_⟩
  rw [hi]
  apply coeff_absent
  exact below_append (direct_high x w n) (below_mono (below_words h 4) (by omega))

/-- Both honest splits have strict high length n-1. Consequently
    only 2n distinct field elements are needed to identify their
    coefficients. Both identities already hold at every field point. -/
theorem fold_unique (point x : Nat → E) (k : Nat)
    (xs : List E) (distinct : xs.Nodup) (enough : 2*2^k ≤ xs.length) :
    let n := 2^k
    let s := fold point k x
    let c := Direct.body x (chi point k) n
    (∀ j, coeff s.l j = coeff (low c n) j) ∧
    (∀ j, coeff s.h j = coeff (high c n) j) ∧ coeff s.h (n-1) = 0 := by
  let n : Nat := 2^k
  let s := fold point k x
  let c := Direct.body x (chi point k) n
  have pos : 0 < n := Nat.pow_pos (by decide)
  have ok : Matches s x (chi point k) n := fold_matches point x k
  obtain ⟨⟨_,sl,sh⟩,_,eval⟩ := ok
  have same (t : E) (_ : t ∈ xs) :
      ev (assemble s.l s.h n s.y) t =
      ev (assemble (low c n) (high c n) n (coeff c n)) t := by
    obtain ⟨d,split⟩ := eval t
    have body : ev c t = t * ev s.d t := by
      unfold c Direct.body
      rw [ev_product,ev_shift,d]
      grind
    have direct := split_eval c n t
    rw [body,split,Semiring.pow_succ] at direct
    simp only [assemble,ev_append,ev_shift,ev,Semiring.pow_succ]
    grind
  have size : n+1+(n-1) ≤ xs.length := by
    change 2*n ≤ xs.length at enough
    omega
  obtain ⟨_,lo,hi⟩ := unique n (n-1) _ _ _ _ s.y (coeff c n)
    sl sh (below_low c n) (direct_high _ _ n) xs distinct size same
  exact ⟨lo,hi,coeff_absent sh⟩

/-- Masking preserves coefficientwise equality. The high vector
    retains its honest terminal zero provided the cubic fits strictly
    below that index. -/
theorem masked_unique (point x l h : Nat → E) (k : Nat) (hn : 4 < 2^k)
    (xs : List E) (distinct : xs.Nodup) (enough : 2*2^k ≤ xs.length) :
    let n := 2^k
    let s := fold point k x
    (∀ j, coeff (s.l ++ words l 4) j = coeff (Direct.left l x (chi point k) n) j) ∧
    (∀ j, coeff (s.h ++ words h 4) j = coeff (Direct.right h x (chi point k) n) j) ∧
    coeff (s.h ++ words h 4) (n-1) = 0 := by
  obtain ⟨lo,hi,last⟩ := fold_unique point x k xs distinct enough
  dsimp only
  refine ⟨?_,?_,?_⟩
  · intro j
    rw [Direct.left,coeff_append,coeff_append,lo]
  · intro j
    rw [Direct.right,coeff_append,coeff_append,hi]
  · have small : below (words h 4) (2^k-1) := below_mono (below_words h 4) (by omega)
    rw [coeff_append,last,coeff_absent small]
    grind

end Gap.MiddleFold
#print axioms Gap.MiddleFold.disjoint
#print axioms Gap.MiddleFold.unique
#print axioms Gap.MiddleFold.direct_unique
#print axioms Gap.MiddleFold.fold_unique
#print axioms Gap.MiddleFold.masked_unique
