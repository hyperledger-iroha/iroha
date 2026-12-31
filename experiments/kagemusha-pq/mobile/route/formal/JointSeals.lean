import Count

/-!
A two-step hybrid for finite publications. Use integer masses, scaling
the probabilities for each draw to a common denominator n. The second
message, its hash and the remaining fixed data can depend on the first
publication. The second coins must give the stated conditional law.
-/
namespace Hider
variable {A B : Type}

def deltaSum (xs : List A) (f g : A → Int) :=
  total xs (fun i => mag (f i - g i))

def sequential (f : A → Int) (g : A → B → Int) (z : A × B) := f z.1 * g z.1 z.2

private theorem step (a b c d : Int) (hb : 0 ≤ b) (hc : 0 ≤ c) :
    mag (a*c-b*d) ≤ mag (a-b)*c + b*mag (c-d) := by
  have h : a*c-b*d = (a-b)*c+b*(c-d) := by grind
  rw [h]
  have addmag (x y : Int) : mag (x+y) ≤ mag x + mag y := by unfold mag; omega
  have hm (x y : Int) : mag (x*y) = mag x * mag y := by
    simp only [mag,Int.natAbs_mul,Int.natCast_mul]
  have ub : mag b = b := by unfold mag; omega
  have uc : mag c = c := by unfold mag; omega
  simpa only [hm,ub,uc] using addmag ((a-b)*c) (b*(c-d))

private theorem pair_bound (q : Int) (hq : 0 ≤ q) (xs : List A) (ys : List B) (f f' : A → Int)
    (g g' : A → B → Int) (n : Int) (hn : 0 < n)
    (h1 : ∀ x, 0 ≤ f' x) (h2 : ∀ x y, 0 ≤ g x y)
    (wf : total xs f' = n) (wg : ∀ x, total ys (g x) = n)
    (one : (2*q) * deltaSum xs f f' < 2*n)
    (two : ∀ x, (2*q) * deltaSum ys (g x) (g' x) < 2*n) :
    q * deltaSum (grid xs ys) (sequential f g) (sequential f' g') < 2*n*n := by
  let p : Int := 2*q
  have hp : 0 ≤ p := by omega
  have row (x : A) :
      p * total ys (fun y => mag (f x * g x y - f' x * g' x y)) ≤
        p * mag (f x - f' x) * n + f' x * (2*n) := by
    have m := mono ys _ _ (fun y => step (f x) (f' x) (g x y) (g' x y) (h1 x) (h2 x y))
    rw [add,scale,wg,scale] at m
    have r := Int.mul_le_mul_of_nonneg_left m hp
    have t := Int.mul_le_mul_of_nonneg_left (Int.le_of_lt (two x)) (h1 x)
    change f' x * (p * total ys (fun y => mag (g x y - g' x y))) ≤ _ at t
    grind
  unfold deltaSum sequential
  rw [grid_sum]
  have m := mono xs _ _ row
  rw [scale,add,times,scale,times,wf] at m
  have k := Int.mul_lt_mul_of_pos_right one hn
  unfold deltaSum at k
  dsimp only [p] at m
  grind

/-- Each per-draw numerator is below 2n / 2^224. Under the
    product-of-kernels hypothesis the joint numerator is below
    2n² / 2^223. No conditioning on successful publication is used. -/
theorem two_draws (xs : List A) (ys : List B) (f f' : A → Int)
    (g g' : A → B → Int) (n : Int) (hn : 0 < n)
    (h1 : ∀ x, 0 ≤ f' x) (h2 : ∀ x y, 0 ≤ g x y)
    (wf : total xs f' = n) (wg : ∀ x, total ys (g x) = n)
    (one : 2^224 * deltaSum xs f f' < 2*n)
    (two : ∀ x, 2^224 * deltaSum ys (g x) (g' x) < 2*n) :
    2^223 * deltaSum (grid xs ys) (sequential f g) (sequential f' g') < 2*n*n := by
  exact pair_bound (2^223) (by decide +kernel) xs ys f f' g g' n hn h1 h2 wf wg one two

/-- Combine the two successive pairs of seals for two parents. The
    second pair must meet the same bound given the first pair and all
    earlier data. The denominator n is for a pair of seals here. -/
theorem two_parents (xs : List A) (ys : List B) (f f' : A → Int)
    (g g' : A → B → Int) (n : Int) (hn : 0 < n)
    (h1 : ∀ x, 0 ≤ f' x) (h2 : ∀ x y, 0 ≤ g x y)
    (wf : total xs f' = n) (wg : ∀ x, total ys (g x) = n)
    (one : 2^223 * deltaSum xs f f' < 2*n)
    (two : ∀ x, 2^223 * deltaSum ys (g x) (g' x) < 2*n) :
    2^222 * deltaSum (grid xs ys) (sequential f g) (sequential f' g') < 2*n*n := by
  exact pair_bound (2^222) (by decide +kernel) xs ys f f' g g' n hn h1 h2 wf wg one two

private theorem total_bound (xs : List A) (f g : A → Int) :
    mag (total xs f - total xs g) ≤ deltaSum xs f g := by
  unfold deltaSum mag
  induction xs with
  | nil => simp [total]
  | cons i xs ih =>
    simp only [total]
    omega

/-- An event may change probability between the real and ideal
    experiments. If the ideal success probability is b/n, the distance
    between the conditional laws is at most n/b times the original.
    The expression on the left uses common denominator a*b. -/
theorem condition (yes no : List A) (f g : A → Int) (a b n : Int)
    (pa : 0 < a) (pb : 0 < b) (nonneg : ∀ x, 0 ≤ f x)
    (fa : total yes f = a) (gb : total yes g = b)
    (fnorm : total (yes ++ no) f = n) (gnorm : total (yes ++ no) g = n) :
    total yes (fun x => mag (b*f x - a*g x)) ≤ a * deltaSum (yes ++ no) f g := by
  have part := mono yes _ _ (fun x => step b a (f x) (g x) (Int.le_of_lt pa) (nonneg x))
  rw [add,scale,scale,fa] at part
  rw [append,fa] at fnorm
  rw [append,gb] at gnorm
  have miss := total_bound no f g
  rw [show total no f - total no g = b - a by omega] at miss
  have extra := Int.mul_le_mul_of_nonneg_left miss (Int.le_of_lt pa)
  have positive : 0 ≤ a*b := Int.mul_nonneg (Int.le_of_lt pa) (Int.le_of_lt pb)
  unfold deltaSum at *
  rw [append]
  grind

/-- Example threshold for two pairs. The half-success premise is
    explicit. No lower bound on the real implementation is assumed
    to follow from the mask count alone. -/
theorem accepted_pairs (yes no : List A) (f g : A → Int) (a b n : Int)
    (pa : 0 < a) (pb : 0 < b) (nonneg : ∀ x, 0 ≤ f x)
    (fa : total yes f = a) (gb : total yes g = b)
    (fnorm : total (yes ++ no) f = n) (gnorm : total (yes ++ no) g = n)
    (prior : 2^222 * deltaSum (yes ++ no) f g < 2*n) (prob : n ≤ 2*b) :
    2^221 * total yes (fun x => mag (b*f x - a*g x)) < 2*a*b := by
  have post := condition yes no f g a b n pa pb nonneg fa gb fnorm gnorm
  have h := Int.mul_lt_mul_of_pos_left prior pa
  have k := Int.mul_le_mul_of_nonneg_left prob (Int.le_of_lt pa)
  have twice : (2 : Int)^222 = 2 * (2 : Int)^221 := by decide +kernel
  rw [twice] at h
  have u := Int.mul_le_mul_of_nonneg_left post (show 0 ≤ (2 : Int)^221 by decide +kernel)
  grind
end Hider
#print axioms Hider.two_draws
#print axioms Hider.two_parents
#print axioms Hider.condition
#print axioms Hider.accepted_pairs
