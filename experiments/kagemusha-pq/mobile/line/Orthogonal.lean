import Chunks

/-!
Orthogonality and interpolation in the actual leaf order. There is
no assumption that the other cosets encode the same coefficients.
Period, distinct powers, and inverse constants are field parameters.
-/
namespace RankTwo.Transpose
open Setup Lean.Grind RankTwo.Rows
variable {K : Type u} [Field K]

private theorem exchange (a : K) (m n : Nat) : (a^m)^n = (a^n)^m := by
  have aux (t s : Nat) : (a^t)^s = a^(t*s) := by
    induction s with
    | zero => simp only [Nat.mul_zero,Semiring.pow_zero]
    | succ s ih => rw [Semiring.pow_succ, ih, Nat.mul_succ, Semiring.pow_add]
  rw [aux,aux,Nat.mul_comm]

private theorem geometric_sum (q : K) (m : Nat) :
    partialSum (fun i => q^i) m * (1-q) = 1-q^m := by
  induction m with
  | zero => simp only [partialSum, Semiring.pow_zero]; grind
  | succ m ih => rw [partialSum,Semiring.pow_succ]; grind

private theorem constant (n : Nat) (a : K) :
    total n (fun _ => a) = 2^n*a := by
  induction n with
  | zero => rw [total, Semiring.pow_zero]; grind
  | succ n ih => rw [total,ih,Semiring.pow_succ]; grind

private theorem spike (n : Nat) (f : Table K n) (j : Bits n)
    (off : ∀ k, k ≠ j → f k = 0) : total n f = f j := by
  induction n with
  | zero => cases j; rfl
  | succ n ih =>
    obtain ⟨b,j⟩ := j
    have left := ih (fun k => f (false,k)) j (by
      intro k h; apply off; intro e; exact h (congrArg Prod.snd e))
    have right := ih (fun k => f (true,k)) j (by
      intro k h; apply off; intro e; exact h (congrArg Prod.snd e))
    rw [total,left,right]
    cases b
    · have z := off (true,j) (by intro e; have h := congrArg Prod.fst e; cases h)
      grind
    · have z := off (false,j) (by intro e; have h := congrArg Prod.fst e; cases h)
      grind

/-- Parameters used for a length 2^n coset and its inverse. -/
structure Coset (K : Type u) [Field K] (n : Nat) where
  start : K
  step : K
  back : K
  undo : K
  scale : K
  shift : start * back = 1
  inverse : step * undo = 1
  size : (2:K)^n * scale = 1
  period : step^(2^n) = 1
  distinct : ∀ j k : Bits n, step ^ number n j = step ^ number n k → j = k

variable {n : Nat} (c : Coset K n)

theorem undo_period : c.undo^(2^n) = 1 := by
  have h := congrArg (fun a : K => a^(2^n)) c.inverse
  simp only [CommSemiring.mul_pow,c.period,Semiring.one_pow] at h
  grind

def inner (j k : Bits n) : K :=
  total n (fun i => (roots n c.start c.step i) ^ number n k *
    (c.scale * (roots n c.back c.undo i) ^ number n j))

theorem diagonal (j : Bits n) : inner c j j = 1 := by
  have h (i : Bits n) : roots n c.start c.step i * roots n c.back c.undo i = 1 := by
    have v : c.step ^ reversed n i * c.undo ^ reversed n i = 1 := by
      rw [← CommSemiring.mul_pow,c.inverse,Semiring.one_pow]
    unfold roots
    have := c.shift
    grind
  have each (i : Bits n) :
      (roots n c.start c.step i) ^ number n j *
      (c.scale * (roots n c.back c.undo i) ^ number n j) = c.scale := by
    have v := congrArg (fun a : K => a^number n j) (h i)
    simp only [CommSemiring.mul_pow,Semiring.one_pow] at v
    grind
  unfold inner
  rw [funext each,constant,c.size]

theorem off_diagonal (j k : Bits n) (ne : k ≠ j) : inner c j k = 0 := by
  let q := c.step ^ number n k * c.undo ^ number n j
  have order : q ^ (2^n) = 1 := by
    unfold q
    rw [CommSemiring.mul_pow,exchange c.step,exchange c.undo,c.period,undo_period,
        Semiring.one_pow,Semiring.one_pow]
    grind
  have nz : 1-q ≠ 0 := by
    intro h
    have v : c.step ^ number n j * c.undo ^ number n j = 1 := by
      rw [← CommSemiring.mul_pow,c.inverse,Semiring.one_pow]
    apply ne
    apply c.distinct
    unfold q at h
    grind
  have vanish : total n (fun i => q^reversed n i) = 0 := by
    rw [total_reversed n (fun a => q^a),enumerate]
    have h := geometric_sum q (2^n)
    rw [order] at h
    have := Field.mul_inv_cancel nz
    grind
  have each (i : Bits n) : (roots n c.start c.step i) ^ number n k *
      (c.scale * (roots n c.back c.undo i) ^ number n j) =
      (c.start ^ number n k * c.scale * c.back ^ number n j) * q ^ reversed n i := by
    unfold roots q
    rw [CommSemiring.mul_pow, CommSemiring.mul_pow, CommSemiring.mul_pow,
        exchange c.step (reversed n i),exchange c.undo (reversed n i)]
    grind
  unfold inner
  rw [funext each,total_scale,vanish]
  grind

def evaluations (a : Table K n) : Table K n :=
  fun i => total n (fun k => a k * (roots n c.start c.step i) ^ number n k)

theorem interpolate (a : Table K n) (j : Bits n) :
    total n (fun i => evaluations c a i *
      (c.scale * (roots n c.back c.undo i) ^ number n j)) = a j := by
  let f := fun i k => a k * (roots n c.start c.step i) ^ number n k *
      (c.scale * (roots n c.back c.undo i) ^ number n j)
  have row (i : Bits n) : evaluations c a i *
      (c.scale * (roots n c.back c.undo i) ^ number n j) = total n (f i) := by
    unfold evaluations f
    rw [mul_total]
  have col (k : Bits n) : total n (fun i => f i k) = a k * inner c j k := by
    unfold inner f
    rw [← total_scale]
    congr 1
    funext i
    grind
  have zero (k : Bits n) (ne : k ≠ j) : a k * inner c j k = 0 := by
    rw [off_diagonal c j k ne]
    grind
  rw [funext row,total_swap n n f,funext col,spike n _ j zero,diagonal]
  grind

theorem opened (m : Nat) (z : Coset K (m+2)) (a : Table K (m+2))
    (r : Vec K m) (s : Table K 2) :
    total 2 (fun l => s l * dot (m+2) (evaluations z a)
      (dual m (roots (m+2) z.back z.undo) z.scale r l)) =
    total 2 (fun l => s l * mle m (column m a l) r) :=
  transpose m _ _ _ _ r (interpolate z a) s

/-- An arbitrary first block specifies ascending coefficients. -/
def recover (y : Table K n) : Table K n :=
  fun j => total n (fun i => y i *
    (c.scale * (roots n c.back c.undo i) ^ number n j))

private theorem range_number (m : Nat) (a : Nat) (ha : a < 2^m) :
    ∃ i : Bits m, number m i = a := by
  induction m generalizing a with
  | zero => exact ⟨(),by rw [number]; omega⟩
  | succ m ih =>
    rw [Nat.pow_succ] at ha
    obtain ⟨i,hi⟩ := ih (a/2) (by omega)
    by_cases h : a % 2 = 0
    · exact ⟨(false,i),by simp only [number,Bool.false_eq_true,if_false,hi]; omega⟩
    · exact ⟨(true,i),by simp only [number,if_true,hi]; omega⟩

private theorem range_rev (m : Nat) (i : Bits m) : reversed m i < 2^m := by
  induction m with
  | zero => rw [reversed]; decide
  | succ m ih =>
    obtain ⟨b,t⟩ := i
    have := ih t
    rw [Nat.pow_succ, reversed]
    split <;> omega

private theorem rev_unique (m : Nat) (i j : Bits m)
    (heq : reversed m i = reversed m j) : i = j := by
  induction m with
  | zero => cases i; cases j; rfl
  | succ m ih =>
    obtain ⟨b,t⟩ := i
    obtain ⟨d,s⟩ := j
    have ht := range_rev m t
    have hs := range_rev m s
    rw [reversed,reversed] at heq
    cases b <;> cases d <;> simp only [Bool.false_eq_true,if_false,if_true] at heq
    · rw [ih t s (by omega)]
    · omega
    · omega
    · rw [ih t s (by omega)]

private theorem different (i j : Bits n) (ne : j ≠ i) :
    1 - roots n c.start c.step i * roots n c.back c.undo j ≠ 0 := by
  intro h
  have v : c.step ^ reversed n j * c.undo ^ reversed n j = 1 := by
    rw [← CommSemiring.mul_pow,c.inverse,Semiring.one_pow]
  have sh := c.shift
  unfold roots at h
  have same : c.step ^ reversed n j = c.step ^ reversed n i := by grind
  obtain ⟨a,ha⟩ := range_number n _ (range_rev n i)
  obtain ⟨b,hb⟩ := range_number n _ (range_rev n j)
  have eq := c.distinct b a (by rw [ha,hb,same])
  apply ne
  apply rev_unique
  rw [← ha,← hb,eq]

def pairing (i j : Bits n) : K :=
  c.scale * total n (fun k =>
    (roots n c.start c.step i * roots n c.back c.undo j) ^ number n k)

theorem point_match (i : Bits n) : pairing c i i = 1 := by
  have h : roots n c.start c.step i * roots n c.back c.undo i = 1 := by
    have v : c.step ^ reversed n i * c.undo ^ reversed n i = 1 := by
      rw [← CommSemiring.mul_pow,c.inverse,Semiring.one_pow]
    unfold roots
    have := c.shift
    grind
  unfold pairing
  simp only [h,Semiring.one_pow,constant]
  have := c.size
  grind

theorem point_diff (i j : Bits n) (ne : j ≠ i) : pairing c i j = 0 := by
  let q := roots n c.start c.step i * roots n c.back c.undo j
  have h : q^(2^n) = 1 := by
    unfold q roots
    have sh : c.start^(2^n) * c.back^(2^n) = 1 := by
      rw [← CommSemiring.mul_pow,c.shift,Semiring.one_pow]
    simp only [CommSemiring.mul_pow]
    rw [exchange c.step,exchange c.undo,c.period,undo_period,Semiring.one_pow,Semiring.one_pow]
    grind
  have nz : 1-q ≠ 0 := different c i j ne
  have van : partialSum (fun k => q^k) (2^n) = 0 := by
    have e := geometric_sum q (2^n)
    rw [h] at e
    have := Field.mul_inv_cancel nz
    grind
  change c.scale * total n (fun k => q ^ number n k) = 0
  rw [RankTwo.Rows.enumerate n (fun a => q^a),van]
  grind

theorem reencode (y : Table K n) : evaluations c (recover c y) = y := by
  funext i
  let f := fun k j => y j * (c.scale * (roots n c.back c.undo j) ^ number n k) *
    (roots n c.start c.step i) ^ number n k
  have row (k : Bits n) : recover c y k * (roots n c.start c.step i) ^ number n k =
      total n (f k) := by
    unfold recover f
    rw [mul_total]
  have col (j : Bits n) : total n (fun k => f k j) = y j * pairing c i j := by
    unfold pairing f
    rw [← total_scale,← total_scale]
    congr 1
    funext k
    rw [CommSemiring.mul_pow]
    grind
  have z (j : Bits n) (ne : j ≠ i) : y j * pairing c i j = 0 := by
    rw [point_diff c i j ne]
    grind
  unfold evaluations
  rw [funext row,total_swap n n f,funext col,spike n _ i z,point_match]
  grind

theorem unique (y a : Table K n) (h : evaluations c a = y) : a = recover c y := by
  rw [← h]
  exact (funext (interpolate c a)).symm

/-- The four-leaf implementation computes the requested coefficient
    functional for every table of authenticated first-block values. -/
theorem authenticated_values (m : Nat) (z : Coset K (m+2)) (y : Table K (m+2))
    (r : Vec K m) (s₁ s₂ s₃ : K) :
    total 2 (fun l => lanes s₁ s₂ s₃ l * dot (m+2) y
      (fun i => chunkWeights m (roots (m+2) z.back z.undo) z.scale r i l)) =
    total 2 (fun l => lanes s₁ s₂ s₃ l * mle m (column m (recover z y) l) r) :=
  chunk_transpose m y _ _ _ _ r (undo_period z) (fun _ => rfl) s₁ s₂ s₃

#print axioms interpolate
#print axioms opened
#print axioms reencode
#print axioms unique
#print axioms authenticated_values
end RankTwo.Transpose
