import Roots
import Weights

/-!
Generic finite sums and the coefficient identity for one pair of
length-K vectors. All polynomial bounds are strict.
-/
namespace Route
open Lean.Grind Gap
variable {E I J : Type} [Field E]

def sum (xs : List I) (f : I → E) : E :=
  match xs with
  | [] => 0
  | a :: tail => f a + sum tail f

theorem sum_append (xs ys : List I) (f : I → E) :
    sum (xs ++ ys) f = sum xs f + sum ys f := by
  induction xs with
  | nil => simp only [List.nil_append,sum]; grind
  | cons a xs ih => simp only [List.cons_append,sum,ih]; grind

theorem sum_map (xs : List I) (g : I → J) (f : J → E) :
    sum (xs.map g) f = sum xs (fun i => f (g i)) := by
  induction xs with
  | nil => rfl
  | cons a xs ih => simp only [List.map_cons,sum,ih]

theorem sum_flatMap (xs : List I) (g : I → List J) (f : J → E) :
    sum (xs.flatMap g) f = sum xs (fun i => sum (g i) f) := by
  induction xs with
  | nil => rfl
  | cons a xs ih => rw [List.flatMap_cons,sum_append,ih,sum]

theorem sum_range (n : Nat) (f : Nat → E) : sum (List.range n) f = total f n := by
  induction n with
  | zero => rfl
  | succ n ih =>
    rw [List.range_succ,sum_append,ih,total]
    simp only [sum]
    grind

theorem sum_mul (xs : List I) (f : I → E) (a : E) :
    sum xs (fun i => a * f i) = a * sum xs f := by
  induction xs with
  | nil => simp only [sum]; grind
  | cons i xs ih => simp only [sum,ih]; grind

theorem sum_add (xs : List I) (f g : I → E) :
    sum xs (fun i => f i + g i) = sum xs f + sum xs g := by
  induction xs with
  | nil => simp only [sum]; grind
  | cons a xs ih => simp only [sum,ih]; grind

theorem sum_congr (xs : List I) {f g : I → E} (h : ∀ i, f i = g i) :
    sum xs f = sum xs g := by rw [funext h]

theorem sum_coeff (xs : List I) (g : I → Polynomial E) (k : Nat) :
    coeff (xs.flatMap g) k = sum xs (fun i => coeff (g i) k) := by
  induction xs with
  | nil => rfl
  | cons a xs ih => rw [List.flatMap_cons,coeff_append,ih,sum]

theorem sum_ev (xs : List I) (g : I → Polynomial E) (t : E) :
    ev (xs.flatMap g) t = sum xs (fun i => ev (g i) t) := by
  induction xs with
  | nil => rfl
  | cons a xs ih => rw [List.flatMap_cons,ev_append,ih,sum]

omit [Field E] in
theorem sum_below (xs : List I) (g : I → Polynomial E) (k : Nat)
    (hg : ∀ i, below (g i) k) : below (xs.flatMap g) k := by
  intro t ht
  obtain ⟨i,_,h⟩ := List.mem_flatMap.mp ht
  exact hg i t h

theorem coeff_shifted (s : Nat) (f : Polynomial E) (j : Nat) :
    coeff (shift s f) (s+j) = coeff f j := by
  induction f with
  | nil => rfl
  | cons t ts ih =>
    simp only [shift,List.map_cons,coeff,Nat.add_left_cancel_iff] at *
    rw [ih]

theorem diagonal (x w : Nat → E) (K : Nat) (hk : 0<K) :
    coeff (product (words x K) (weights w K)) (K-1) = dot x w K := by
  have h := middle x w K K (Nat.le_refl K)
  rw [shift_product,show K+3=4+(K-1) by omega,coeff_shifted] at h
  exact h

def term (K : Nat) (a : E) (x w : Nat → E) :=
  row (0,a) (product (words x K) (weights w K))

theorem term_coeff (K : Nat) (a : E) (x w : Nat → E) (hk : 0<K) :
    coeff (term K a x w) (K-1) = a * dot x w K := by
  have h (p : Polynomial E) : coeff (row (0,a) p) (K-1) = a * coeff p (K-1) := by
    induction p with
    | nil => simp only [row,List.map_nil,coeff]; grind
    | cons t ts ih =>
      simp only [row,List.map_cons,coeff,Nat.zero_add] at *
      rw [ih]
      split <;> grind
  rw [term,h,diagonal x w K hk]

theorem term_ev (K : Nat) (a : E) (x w : Nat → E) (t : E) :
    ev (term K a x w) t = a * (ev (words x K) t * ev (weights w K) t) := by
  rw [term,ev_row,ev_product]
  dsimp
  rw [Semiring.pow_zero]
  grind

theorem term_bound (K : Nat) (a : E) (x w : Nat → E) :
    below (term K a x w) (2*(K-1)+1) := by
  intro t ht
  obtain ⟨b,hb,rfl⟩ := List.mem_map.mp ht
  have h := below_product (below_words x K) (below_weights w K) (k := 2*(K-1)+1)
    (by omega) b hb
  simpa using h

theorem words_ev (x : Nat → E) (K : Nat) (t : E) :
    ev (words x K) t = total (fun i => x i * t^i) K := by
  induction K with
  | zero => rfl
  | succ k ih => rw [words,ev,ih,total]

theorem weights_ev (w : Nat → E) (K : Nat) (t : E) :
    ev (weights w K) t = total (fun i => w i*t^(K-1-i)) K :=
  reverse_eval w t K K

end Route
