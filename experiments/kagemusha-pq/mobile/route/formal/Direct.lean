import Weights
import Roots

/-!
The direct masked split. Both pad polynomials have four arbitrary
coefficients. The base words in X, L and R are already embedded into E.
All polynomial lengths below are strict bounds on the exponents, so that
a vector of length n can have trailing zero coefficients. Nothing here
assumes or proves a commitment, a sampling policy or hiding.
-/
namespace Gap.Direct
open Lean.Grind
variable {E : Type} [Field E]

/-- T X G, with the evaluation of X at the middle coefficient. -/
def body (x w : Nat → E) (n : Nat) : Polynomial E :=
  product (shift 1 (words x n)) (weights w n)

/-- The honest low vector is (T X G mod T^n) + L. -/
def left (l x w : Nat → E) (n : Nat) : Polynomial E :=
  low (body x w n) n ++ words l 4

/-- The honest high vector is (T X G div T^(n+1)) + R. -/
def right (r x w : Nat → E) (n : Nat) : Polynomial E :=
  high (body x w n) n ++ words r 4

/-- U and V are arbitrary proposed vectors. The pads enter with positive signs. -/
def residual (l x r w : Nat → E) (n : Nat) (u v : Polynomial E) (y : E) : Polynomial E :=
  body x w n ++ words l 4 ++ shift (n+1) (words r 4) ++ neg (assemble u v n y)

/-- Both sides use the original coefficient vectors. -/
def passes (l x r w : Nat → E) (n : Nat) (u v : Polynomial E) (y t : E) : Prop :=
  t * ev (weights w n) t * ev (words x n) t - ev u t - t^(n+1) * ev v t =
    t^n * y - ev (words l 4) t - t^(n+1) * ev (words r 4) t

private theorem shifted (s : Polynomial E) (b i : Nat) :
    coeff (shift b s) (i+b) = coeff s i := by
  induction s with
  | nil => rfl
  | cons a s ih =>
    simp only [shift,List.map_cons,coeff] at *
    have h : b+a.1 = i+b ↔ a.1 = i := by omega
    simp only [h,ih]

omit [Field E] in
private theorem joinShift (b k : Nat) (s : Polynomial E) :
    shift b (shift k s) = shift (b+k) s := by
  simp [shift,List.map_map,Function.comp_def,Nat.add_assoc]

theorem body_pivot (x w : Nat → E) (n : Nat) :
    coeff (body x w n) n = dot x w n := by
  have h := middle x w n n (Nat.le_refl n)
  rw [shift_product] at h
  rw [← shifted _ 3 n,body,shift_product,joinShift]
  exact h

theorem body_degree (x w : Nat → E) (n : Nat) :
    below (body x w n) (2*n) :=
  below_product (below_shift (below_words x n) (Nat.le_refl (1+n)))
    (below_weights w n) (by omega)

theorem pivot (l x r w : Nat → E) (n : Nat) (u v : Polynomial E) (y : E)
    (hn : 4 ≤ n) (hu : below u n) :
    coeff (residual l x r w n u v y) n = dot x w n - y := by
  have hl : below (words l 4) n := below_mono (below_words l 4) hn
  unfold residual assemble
  simp only [coeff_append,coeff_neg,body_pivot,coeff_absent hl,coeff_absent hu,
    coeff_shift (Nat.lt_succ_self n)]
  simp only [coeff,if_true]
  grind

theorem degree (l x r w : Nat → E) (n : Nat) (u v : Polynomial E) (y : E)
    (hn : 4 ≤ n) (hu : below u n) (hv : below v n) :
    below (residual l x r w n u v y) (2*n+1) := by
  have h : below (assemble u v n y) (2*n+1) :=
    below_append (below_append (below_mono hu (by omega)) (by simp [below]; omega))
      (below_shift hv (by omega))
  have hneg : below (neg (assemble u v n y)) (2*n+1) := by
    intro t ht
    obtain ⟨a,ha,rfl⟩ := List.mem_map.mp ht
    exact h a ha
  exact below_append (below_append (below_append (below_mono (body_degree x w n) (by omega))
    (below_mono (below_words l 4) (by omega))) (below_shift (below_words r 4) (by omega))) hneg

theorem evaluate (l x r w : Nat → E) (n : Nat) (u v : Polynomial E) (y t : E) :
    ev (residual l x r w n u v y) t =
      (t * ev (weights w n) t * ev (words x n) t - ev u t - t^(n+1) * ev v t) -
      (t^n * y - ev (words l 4) t - t^(n+1) * ev (words r 4) t) := by
  unfold residual body assemble
  simp only [ev_append,ev_neg,ev_product,ev_shift,ev]
  grind

/-- This equivalence also holds at zero. -/
theorem test (l x r w : Nat → E) (n : Nat) (u v : Polynomial E) (y t : E) :
    passes l x r w n u v y t ↔ ev (residual l x r w n u v y) t = 0 := by
  rw [evaluate]
  unfold passes
  grind

theorem wrong (l x r w : Nat → E) (n : Nat) (u v : Polynomial E) (y : E)
    (hn : 4 ≤ n) (hu : below u n) (hv : below v n) (hy : y ≠ dot x w n) :
    below (residual l x r w n u v y) (2*n+1) ∧
      coeff (residual l x r w n u v y) n ≠ 0 := by
  refine ⟨degree l x r w n u v y hn hu hv,?_⟩
  rw [pivot l x r w n u v y hn hu]
  grind

theorem wrong20 (l x r point : Nat → E) (u v : Polynomial E) (y : E)
    (hu : below u (2^20)) (hv : below v (2^20)) (hy : y ≠ mle point 20 x) :
    below (residual l x r (chi point 20) (2^20) u v y) (2*(2^20)+1) ∧
      coeff (residual l x r (chi point 20) (2^20) u v y) (2^20) ≠ 0 := by
  apply wrong l x r (chi point 20) (2^20) u v y (by decide) hu hv
  rw [mle_eq]
  exact hy

theorem two_points (l x r w : Nat → E) (n : Nat) (u v : Polynomial E) (y : E)
    (hn : 4 ≤ n) (hu : below u n) (hv : below v n) (hy : y ≠ dot x w n)
    (xs : List E) (ys : E → List E) (nd : xs.Nodup)
    (hx : ∀ z ∈ xs, passes l x r w n u v y z)
    (hs : ∀ z ∈ xs, z ∉ ys z ∧ (ys z).Nodup ∧ ∀ t ∈ ys z, passes l x r w n u v y t) :
    (pairs xs ys).length ≤ (2*n) * (2*n-1) := by
  obtain ⟨bd,nz⟩ := wrong l x r w n u v y hn hu hv hy
  apply two_tests bd nz nd
  · intro z h
    exact (test l x r w n u v y z).mp (hx z h)
  · intro z h
    obtain ⟨a,b,c⟩ := hs z h
    exact ⟨a,b,fun t ht => (test l x r w n u v y t).mp (c t ht)⟩

/-- Each exponent belongs either to the strict lower block, the pivot or
    the strict upper block, including lists with repeated exponents. -/
private theorem split_coeff (s : Polynomial E) (n j : Nat) :
    coeff s j = coeff (low s n) j + (if n = j then coeff s n else 0) +
      coeff (shift (n+1) (high s n)) j := by
  induction s with
  | nil => simp [low,high,shift,coeff]; grind
  | cons a s ih =>
    rcases Nat.lt_trichotomy a.1 n with h|h|h
    · have hn : ¬n < a.1 := by omega
      have he : a.1 ≠ n := by omega
      simp [low,high,shift,coeff,h,hn,he] at ih ⊢
      grind
    · simp [low,high,shift,coeff,h] at ih ⊢
      grind
    · have hn : ¬a.1 < n := by omega
      have he : a.1 ≠ n := by omega
      have hr : n+1+(a.1-(n+1)) = a.1 := by omega
      simp [low,high,shift,coeff,h,hn,he,hr] at ih ⊢
      grind

theorem honest_coeff (l x r w : Nat → E) (n j : Nat) :
    coeff (residual l x r w n (left l x w n) (right r x w n) (dot x w n)) j = 0 := by
  have h := split_coeff (body x w n) n j
  rw [body_pivot] at h
  have split (a b : Polynomial E) : shift (n+1) (a ++ b) =
      shift (n+1) a ++ shift (n+1) b := List.map_append
  unfold residual left right assemble
  simp only [split,coeff_append,coeff_neg,coeff]
  grind

theorem honest (l x r w : Nat → E) (n : Nat) (hn : 4 ≤ n) :
    below (left l x w n) n ∧ below (right r x w n) n ∧
      ∀ t, passes l x r w n (left l x w n) (right r x w n) (dot x w n) t := by
  have h : below (body x w n) (2*n+1) := below_mono (body_degree x w n) (by omega)
  refine ⟨below_append (below_low _ _) (below_mono (below_words l 4) hn),
    below_append (below_high h) (below_mono (below_words r 4) hn),?_⟩
  intro t
  apply (test _ _ _ _ _ _ _ _ _).mpr
  have eq := split_eval (body x w n) n t
  rw [body_pivot] at eq
  unfold residual left right assemble
  simp only [ev_append,ev_neg,ev_shift,ev]
  grind

theorem honest20 (l x r point : Nat → E) :
    let n := 2^20
    let w := chi point 20
    below (left l x w n) n ∧ below (right r x w n) n ∧
      ∀ t, passes l x r w n (left l x w n) (right r x w n) (mle point 20 x) t := by
  have h := honest l x r (chi point 20) (2^20) (by decide)
  rw [mle_eq] at h
  exact h

end Gap.Direct

#print axioms Gap.Direct.body_pivot
#print axioms Gap.Direct.body_degree
#print axioms Gap.Direct.pivot
#print axioms Gap.Direct.degree
#print axioms Gap.Direct.evaluate
#print axioms Gap.Direct.test
#print axioms Gap.Direct.wrong
#print axioms Gap.Direct.wrong20
#print axioms Gap.Direct.two_points
#print axioms Gap.Direct.honest_coeff
#print axioms Gap.Direct.honest
#print axioms Gap.Direct.honest20
