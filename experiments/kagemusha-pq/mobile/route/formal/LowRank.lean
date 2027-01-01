import Direct

/-!
Exact transpose of the middle split, over a common field K. Embed all
quadratic quantities in K before applying these identities. A row is a
contiguous block of physical coefficients, with low bits varying first.
This arithmetic does not assume a verifier challenge distribution and
does not prove any property of a commitment.
-/
namespace Gap.LowRank
open Lean.Grind
variable {K : Type} [Field K]

/-- At source index j the high part of T X G evaluates to the reversed
    length-j prefix of the original multilinear weights. -/
def h (w : Nat → K) (t : K) (j : Nat) := ev (weights w j) t

theorem start (w : Nat → K) (t : K) : h w t 0 = 0 := rfl

theorem step (w : Nat → K) (t : K) (j : Nat) :
    h w t (j+1) = t*h w t j + w j := by
  unfold h weights
  rw [reverse_eval,reverse_eval,total,← total_scaled]
  have eq : total (fun i => w i * t^(j+1-1-i)) j =
      total (fun i => t*(w i * t^(j-1-i))) j := by
    apply total_congr
    intro i hi
    dsimp
    rw [show j-i=j-1-i+1 by omega, Semiring.pow_succ]
    grind
  rw [eq,show j+1-1-j=0 by omega, Semiring.pow_zero]
  grind

/-- T times the jth basis monomial times G, truncated strictly above
    degree n and shifted down by n+1. -/
private theorem high_row (w : Nat → K) (c : K) (n j k : Nat)
    (hk : k ≤ n) :
    high (row (1+j,c) (reversePrefix w n k)) n =
      row (0,c) (reversePrefix w j (min k j)) := by
  induction k with
  | zero => rfl
  | succ k ih =>
    have prev := ih (by omega)
    by_cases lt : k < j
    · rw [Nat.min_eq_left (by omega : k ≤ j)] at prev
      rw [Nat.min_eq_left (by omega : k+1 ≤ j),reversePrefix,reversePrefix]
      have cond : n < 1+j+(n-1-k) := by omega
      have sub : 1+j+(n-1-k)-(n+1) = j-1-k := by omega
      simp [high,row,cond,sub] at prev ⊢
      exact prev
    · rw [Nat.min_eq_right (by omega : j ≤ k)] at prev
      rw [Nat.min_eq_right (by omega : j ≤ k+1),reversePrefix]
      have cond : ¬ n < 1+j+(n-1-k) := by omega
      simp [high,row,cond] at prev ⊢
      exact prev

private theorem expand_high (x w : Nat → K) (n k : Nat) (t : K) (hk : k ≤ n) :
    ev (high (product (shift 1 (words x k)) (weights w n)) n) t =
      dot x (h w t) k := by
  induction k with
  | zero => rfl
  | succ k ih =>
    have append (p q : Polynomial K) : high (p ++ q) n = high p n ++ high q n := by
      simp only [high, List.filter_append, List.map_append]
    change ev (high (row (1+k,x k) (reversePrefix w n n) ++
      product (shift 1 (words x k)) (weights w n)) n) t = _
    rw [append,ev_append,high_row w _ n k n (by omega),
        Nat.min_eq_right (by omega : k ≤ n),ev_row,ih (by omega),dot]
    simp only [h,weights,Semiring.pow_zero]
    grind

theorem high_eval (x w : Nat → K) (n : Nat) (t : K) :
    ev (high (Direct.body x w n) n) t = dot x (h w t) n :=
  expand_high x w n n t (Nat.le_refl n)

def l (w : Nat → K) (n : Nat) (t : K) (j : Nat) :=
  t * ev (weights w n) t * t^j - t^n * w j - t^(n+1) * h w t j

private theorem combine_low (x w : Nat → K) (n k : Nat) (t : K) :
    dot x (l w n t) k =
      t * ev (weights w n) t * ev (words x k) t -
        t^n * dot x w k - t^(n+1) * dot x (h w t) k := by
  induction k with
  | zero => simp only [dot,words,ev]; grind
  | succ k ih =>
    simp only [dot,words,ev,ih,l]
    grind

/-- The full low, middle and high evaluations, including at t = 0.
    The middle value is computed directly from x, independently of the
    public claim. Both cubic pads are outside this linear operator. -/
theorem transpose (x w : Nat → K) (n : Nat) (t : K) :
    ev (low (Direct.body x w n) n) t = dot x (l w n t) n ∧
    coeff (Direct.body x w n) n = dot x w n ∧
    ev (high (Direct.body x w n) n) t = dot x (h w t) n := by
  refine ⟨?_,Direct.body_pivot x w n,high_eval x w n t⟩
  have s := split_eval (Direct.body x w n) n t
  rw [Direct.body_pivot,high_eval] at s
  rw [combine_low]
  have e : ev (Direct.body x w n) t = t*ev (words x n) t*ev (weights w n) t := by
    rw [Direct.body,ev_product,ev_shift,Semiring.pow_one]
  rw [e] at s
  grind

/-- The radix split follows the little-endian Boolean coordinates.
    It includes all bits and works when a coordinate is zero or one. -/
theorem radix (r : Nat → K) (b k i j : Nat) (hrow : i < 2^k) (hj : j < 2^b) :
    chi r (b+k) (i * 2^b + j) = chi (fun a => r (b+a)) k i * chi r b j := by
  induction k generalizing i with
  | zero =>
    have hz : i = 0 := by rw [Nat.pow_zero] at hrow; omega
    simp only [hz,Nat.zero_mul,Nat.zero_add,Nat.add_zero,chi]
    grind
  | succ k ih =>
    rw [Nat.pow_succ,Nat.mul_two] at hrow
    rw [Nat.add_succ,chi,chi]
    simp only [extend, Nat.pow_add, Nat.mul_comm (2^b) (2^k)]
    by_cases hi : i < 2^k
    · have h := Nat.mul_le_mul_right (2^b) (show i+1 ≤ 2^k by omega)
      rw [Nat.succ_mul] at h
      rw [if_pos (by omega), if_pos hi,ih i hi]
      grind
    · have h := Nat.mul_le_mul_right (2^b) (show 2^k ≤ i by omega)
      have sub : i * 2^b+j-2^k * 2^b = (i-2^k)*2^b+j := by
        rw [Nat.sub_mul]; omega
      rw [if_neg (by omega), if_neg hi,sub,ih _ (by omega)]
      grind

/-- The row boundary and a single shared prefix determine the high weight. -/
theorem split_h (w q : Nat → K) (p t : K) (s d : Nat)
    (fact : ∀ j, j < d → w (s+j) = p*q j) (l : Nat) (hl : l ≤ d) :
    h w t (s+l) = t^l * h w t s + p * h q t l := by
  induction l with
  | zero =>
    rw [Nat.add_zero,Semiring.pow_zero,start]
    grind
  | succ l ih =>
    rw [Nat.add_succ,step,ih (by omega),fact l (by omega),step q t l,Semiring.pow_succ]
    grind

/-- One point in K (u, v or τ), with arbitrary coefficients for
    evaluating X and the strict high part. -/
structure Channel (K : Type) where
  t : K
  a : K
  b : K

def lane (w : Nat → K) (z : Channel K) (j : Nat) :=
  z.a * z.t^j + z.b * h w z.t j

def value (x w : Nat → K) (n : Nat) (z : Channel K) :=
  z.a * ev (words x n) z.t + z.b * ev (high (Direct.body x w n) n) z.t

theorem lane_dot (x w : Nat → K) (n : Nat) (z : Channel K) :
    dot x (lane w z) n = value x w n z := by
  unfold value
  rw [high_eval]
  induction n with
  | zero => simp only [dot,words,ev]; grind
  | succ n ih =>
    rw [dot,ih,words,ev,dot]
    unfold lane
    grind

/-- A low coefficient times L(t) can be folded into the same two
    terms and the pivot. No extra row or column direction is needed. -/
theorem absorb (w : Nat → K) (n : Nat) (z : Channel K) (c d : K) (j : Nat) :
    c*w j + lane w z j + d*l w n z.t j =
      (c - d*z.t^n) * w j +
      lane w ⟨z.t, z.a + d*z.t*ev (weights w n) z.t, z.b - d*z.t^(n+1)⟩ j := by
  simp only [l,lane]
  grind

def kernel (w : Nat → K) (c : K) (u v t : Channel K) (j : Nat) :=
  c * w j + lane w u j + lane w v j + lane w t j

private theorem distribute (x w : Nat → K) (n : Nat) (c : K) (u v t : Channel K) :
    dot x (kernel w c u v t) n =
      c*dot x w n + dot x (lane w u) n + dot x (lane w v) n + dot x (lane w t) n := by
  induction n with
  | zero => simp only [dot]; grind
  | succ n ih =>
    simp only [dot,ih]
    unfold kernel
    grind

/-- A linear packing of the middle coefficient and all six endpoint
    values. The masks are separate affine terms on both sides. -/
theorem packing (x r : Nat → K) (k : Nat) (c : K) (u v t : Channel K) :
    let w := chi r k
    let n := 2^k
    dot x (kernel w c u v t) n =
      c * mle r k x + value x w n u + value x w n v + value x w n t := by
  dsimp only
  rw [distribute,mle_eq,lane_dot,lane_dot,lane_dot]

private theorem lane_block (w q : Nat → K) (z : Channel K) (p : K) (s d j : Nat)
    (fact : ∀ l, l < d → w (s+l) = p*q l) (hj : j < d) :
    lane w z (s+j) = lane w z s * z.t^j + p * (z.b * h q z.t j) := by
  unfold lane
  rw [split_h w q p z.t s d fact j (by omega), Semiring.pow_add]
  grind

/-- Four outer products, even when points, weights or branches vanish.
    Rows index the k high bits, columns the b low bits. -/
theorem rank_four (r : Nat → K) (b k : Nat) (c : K) (u v t : Channel K)
    (i j : Nat) (hi : i < 2^k) (hj : j < 2^b) :
    let w := chi r (b+k)
    let p := chi (fun a => r (b+a)) k
    let q := chi r b
    let s := i * 2^b
    kernel w c u v t (s+j) =
      lane w u s * u.t^j +
      lane w v s * v.t^j +
      lane w t s * t.t^j +
      p i * (c*q j + u.b*h q u.t j + v.b*h q v.t j + t.b*h q t.t j) := by
  dsimp only
  have fact := radix r b k i
  unfold kernel
  rw [lane_block _ _ u _ _ _ j (fun l hl => fact l hi hl) hj,
      lane_block _ _ v _ _ _ j (fun l hl => fact l hi hl) hj,
      lane_block _ _ t _ _ _ j (fun l hl => fact l hi hl) hj, fact j hi hj]
  grind

/-- The block boundary updates used for the two 10-bit halves. Evaluate
    this identity in K at each root of the common quartic. -/
theorem next_block (r : Nat → K) (t : K) (b k i : Nat) (hi : i < 2^k) :
    let w := chi r (b+k)
    let p := chi (fun a => r (b+a)) k
    let q := chi r b
    let d := 2^b
    h w t ((i+1)*d) = t^d*h w t (i*d) + p i*h q t d ∧
    t^((i+1)*d) = t^d*t^(i*d) := by
  dsimp only
  rw [Nat.succ_mul]
  refine ⟨split_h _ _ _ t _ (2^b) (fun l hl => radix r b k i l hi hl) _ (Nat.le_refl _),?_⟩
  rw [Semiring.pow_add]
  grind

theorem recover_low (x w : Nat → K) (n : Nat) (t : K) :
    ev (low (Direct.body x w n) n) t =
      t * ev (weights w n) t * ev (words x n) t -
        t^n * dot x w n - t^(n+1) * dot x (h w t) n := by
  rw [(transpose x w n t).1,combine_low]

end Gap.LowRank

#print axioms Gap.LowRank.step
#print axioms Gap.LowRank.transpose
#print axioms Gap.LowRank.radix
#print axioms Gap.LowRank.split_h
#print axioms Gap.LowRank.lane_dot
#print axioms Gap.LowRank.absorb
#print axioms Gap.LowRank.packing
#print axioms Gap.LowRank.rank_four
#print axioms Gap.LowRank.next_block
#print axioms Gap.LowRank.recover_low
